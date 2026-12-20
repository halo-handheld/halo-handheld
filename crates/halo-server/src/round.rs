//! Dedicated authoritative arena round for 2..=6 players.
//! Every client is a replica receiving a bit-exact `Player` for its own seat
//! plus compact `RemotePlayer` snapshots for all other active seats.
use halo_net::{
    lobby::LoadTicket,
    play::{
        ArenaRoundResult, Body, Movement, Packet, BEACON_INTERVAL, COUNTDOWN_TICKS, MAX_PLAYERS,
    },
};
use halo_sim::multiplayer::{Duel, ShotHistory, MAX_REWIND};

#[derive(Default)]
struct Inputs {
    queue: [Option<(u32, Movement)>; 16],
    accepted: Option<u32>,
    applied: u32,
    held: Movement,
}

impl Inputs {
    fn push(&mut self, current: u32, tick: u32, m: Movement) -> bool {
        if tick.wrapping_sub(current) >= 16 {
            return false;
        }
        let slot = &mut self.queue[tick as usize % 16];
        if slot.is_some() {
            return false;
        }
        *slot = Some((tick, m));
        true
    }
    fn take(&mut self, tick: u32) -> Movement {
        if let Some((_, m)) = self.queue[tick as usize % 16].take() {
            self.accepted = Some(tick);
            self.applied += 1;
            self.held = m.held();
            m
        } else if self.accepted.is_some_and(|t| tick.wrapping_sub(t) <= 2) {
            self.held
        } else {
            Movement::default()
        }
    }
}

pub struct Round<'a> {
    duel: Duel<'a>,
    player_count: usize,
    active_mask: u8,
    team_mask: u8,
    pub tickets: [Option<LoadTicket>; MAX_PLAYERS],
    inputs: [Inputs; MAX_PLAYERS],
    start: u32,
    starts: [u8; MAX_PLAYERS],
    elapsed: u32,
    echoed: [u16; MAX_PLAYERS],
    fast_echoes: [u32; MAX_PLAYERS],
    rewind: [usize; MAX_PLAYERS],
    history: ShotHistory,
    last_input: [u32; MAX_PLAYERS],
    pub result: Option<ArenaRoundResult>,
    done: [bool; MAX_PLAYERS],
    result_wait: u32,
    #[cfg(test)]
    pub crossing: bool,
    #[cfg(test)]
    pub pads: Option<crate::match_check::Pads<'a>>,
}

pub enum Step {
    Wait,
    Send([Option<Packet>; MAX_PLAYERS]),
    Complete,
    Abort,
}

impl<'a> Round<'a> {
    pub fn new(
        mut duel: Duel<'a>,
        player_count: usize,
        team_mask: u8,
        tickets: [Option<LoadTicket>; MAX_PLAYERS],
        nonce: u32,
    ) -> Self {
        let starts = duel.dedicated_arena_starts(nonce);
        let active_mask = ((1u16 << player_count) - 1) as u8;
        Self {
            duel,
            player_count,
            active_mask,
            team_mask,
            tickets,
            inputs: Default::default(),
            start: nonce.max(1),
            starts,
            elapsed: 0,
            echoed: [0; MAX_PLAYERS],
            fast_echoes: [0; MAX_PLAYERS],
            rewind: [0; MAX_PLAYERS],
            history: ShotHistory::default(),
            last_input: [0; MAX_PLAYERS],
            result: None,
            done: [false; MAX_PLAYERS],
            result_wait: 0,
            #[cfg(test)]
            crossing: false,
            #[cfg(test)]
            pads: None,
        }
    }

    pub fn player_count(&self) -> usize {
        self.player_count
    }

    #[cfg(test)]
    pub fn active_mask(&self) -> u8 {
        self.active_mask
    }

    pub fn active_count(&self) -> usize {
        self.active_mask.count_ones() as usize
    }

    /// Vacate a disconnected seat during an active match. Returns `true` if >= 2
    /// players remain and the match should continue; `false` if it must abort.
    pub fn drop_seat(&mut self, seat: usize) -> bool {
        if seat < self.player_count && (self.active_mask & (1 << seat)) != 0 {
            self.active_mask &= !(1 << seat);
            self.done[seat] = true;
            self.duel.deactivate_seat(seat);
        }
        self.active_count() >= 2
    }

    pub fn receive(&mut self, i: usize, bytes: &[u8]) -> Option<Packet> {
        if i >= self.player_count || (self.active_mask & (1 << i)) == 0 {
            return None;
        }
        let ticket = self.tickets[i]?;
        let pkt = Packet::decode(ticket, bytes)?;
        if pkt.start != self.start {
            return None;
        }
        let tick = self.duel.world().tick_count;
        match pkt.body {
            Body::Ack
                if self.elapsed <= COUNTDOWN_TICKS
                    && pkt.tick < self.elapsed
                    && pkt.tick % BEACON_INTERVAL == 0 =>
            {
                // One reply per issued beacon and seat, even on repeated ACKs.
                let bit = 1 << (pkt.tick / BEACON_INTERVAL);
                if self.echoed[i] & bit == 0 {
                    self.echoed[i] |= bit;
                    if self.elapsed - pkt.tick == 1 {
                        self.fast_echoes[i] += 1;
                    }
                    return Some(Packet {
                        body: Body::Pong,
                        ..pkt
                    });
                }
            }
            Body::Input { count, samples }
                if self.elapsed > COUNTDOWN_TICKS && self.result.is_none() =>
            {
                for (j, m) in samples.into_iter().take(count as usize).enumerate() {
                    if self.inputs[i].push(tick, pkt.tick.wrapping_sub(j as u32), m) {
                        self.last_input[i] = tick;
                    }
                }
            }
            Body::ArenaResultAck {
                player_count,
                winner,
                kills,
                deaths,
            } if pkt.tick == tick => {
                if self.result.is_some_and(|r| {
                    r.player_count == player_count
                        && r.winner == winner
                        && r.kills == kills
                        && r.deaths == deaths
                }) && !self.done[i]
                {
                    println!(
                        "Result ack seat={} tick={tick} kills={:?} deaths={:?}",
                        i + 1,
                        &kills[..self.player_count],
                        &deaths[..self.player_count],
                    );
                    self.done[i] = true;
                }
            }
            _ => {}
        }
        None
    }

    /// Excludes held movement and neutral frames substituted after a gap.
    pub fn inputs_applied(&self) -> [u32; MAX_PLAYERS] {
        core::array::from_fn(|i| self.inputs[i].applied)
    }

    pub fn fired_counts(&self) -> [u16; MAX_PLAYERS] {
        let mut out = [0u16; MAX_PLAYERS];
        for i in 0..self.player_count {
            if let Some(Body::ArenaSnapshot { local, .. }) = self.duel.arena_snapshot_body(i, None) {
                out[i] = local.shots.fired;
            }
        }
        out
    }

    pub fn step(&mut self) -> Step {
        if self.elapsed < COUNTDOWN_TICKS {
            let tick = self.elapsed;
            self.elapsed += 1;
            if tick % BEACON_INTERVAL != 0 {
                return Step::Wait;
            }
            let mut out = [None; MAX_PLAYERS];
            for i in 0..self.player_count {
                if (self.active_mask & (1 << i)) == 0 {
                    continue;
                }
                out[i] = Some(Packet {
                    start: self.start,
                    tick,
                    body: Body::ArenaCountdown {
                        local_seat: i as u8,
                        player_count: self.player_count as u8,
                        active_mask: self.active_mask,
                        team_mask: self.team_mask,
                        starts: self.starts,
                    },
                });
            }
            return Step::Send(out);
        }
        // A timing sample from earlier in the countdown cannot arm the match.
        const FINAL_SECOND: u32 = (COUNTDOWN_TICKS - 30) / BEACON_INTERVAL;
        for i in 0..self.player_count {
            if (self.active_mask & (1 << i)) != 0 && (self.echoed[i] >> FINAL_SECOND) == 0 {
                if !self.drop_seat(i) {
                    return Step::Abort;
                }
            }
        }
        if self.result.is_some() {
            // Leave a readable final board on all clients. Never step the
            // simulation or repeat the winning action during the hold.
            self.result_wait += 1;
            let all_done = (0..self.player_count)
                .all(|i| (self.active_mask & (1 << i)) == 0 || self.done[i]);
            if all_done {
                return if self.result_wait >= 90 {
                    Step::Complete
                } else {
                    Step::Wait
                };
            }
            if self.result_wait >= 150 {
                return Step::Abort;
            }
            if self.result_wait % 6 != 0 {
                return Step::Wait;
            }
        } else if self.elapsed == COUNTDOWN_TICKS {
            // Two presentation ticks plus the median observed return trip,
            // capped at four ticks. Only one-tick returns fit below the cap.
            // Never use a client-selected input tick as a rewind timestamp.
            for i in 0..self.player_count {
                if (self.active_mask & (1 << i)) == 0 {
                    self.rewind[i] = 0;
                    continue;
                }
                self.rewind[i] = if self.fast_echoes[i] * 2 > self.echoed[i].count_ones() {
                    3
                } else {
                    MAX_REWIND
                };
            }
            println!(
                "Dedicated rewind ticks={:?}",
                &self.rewind[..self.player_count]
            );
            self.elapsed += 1;
        } else {
            let tick = self.duel.world().tick_count;
            for i in 0..self.player_count {
                if (self.active_mask & (1 << i)) != 0
                    && tick.wrapping_sub(self.last_input[i]) >= 150
                {
                    println!("Seat {} timed out mid-match.", i + 1);
                    if !self.drop_seat(i) {
                        return Step::Abort;
                    }
                }
            }
            let mut inputs = [Movement::default(); MAX_PLAYERS];
            for i in 0..self.player_count {
                if (self.active_mask & (1 << i)) != 0 {
                    inputs[i] = self.inputs[i].take(tick);
                }
            }
            #[cfg(test)]
            if let Some(p) = self.pads.as_mut() {
                let f = p.sample(self.duel.world(), tick);
                inputs[0] = f.host;
                inputs[1] = f.guest;
            }
            let ages = self.rewind;
            #[cfg(test)]
            let ages = if self.pads.is_some() {
                [0; MAX_PLAYERS]
            } else {
                ages
            };
            if self
                .duel
                .advance_arena_with_history(tick, &inputs, self.active_mask, &mut self.history, ages)
                .is_err()
            {
                return Step::Abort;
            }
        }
        let tick = self.duel.world().tick_count;
        let b = &self.duel.world().bipeds;
        #[cfg(test)]
        if self.crossing {
            if let Some(Body::ArenaSnapshot { local, remotes, .. }) =
                self.duel.arena_snapshot_body(0, None)
            {
                if let Some(target) = remotes[1] {
                    let [x, y, z] = target.position;
                    let shots = local.shots;
                    println!(
                        "Cross {tick} {x} {y} {z} {} {} {}",
                        shots.fired, shots.hits, target.deaths
                    );
                }
            }
        }
        #[cfg(test)]
        if self.result.is_none() {
            if let Some(p) = &mut self.pads {
                p.observe(self.duel.world());
            }
        }
        if self.result.is_none() {
            let mut kills = [0u16; MAX_PLAYERS];
            let mut deaths = [0u16; MAX_PLAYERS];
            for i in 0..self.player_count {
                kills[i] = b[i].kills;
                deaths[i] = b[i].deaths;
            }
            if let Some(ref_ticket) = self.tickets[..self.player_count]
                .iter()
                .copied()
                .flatten()
                .next()
            {
                if let Some(res) = ArenaRoundResult::from_totals(
                    ref_ticket,
                    tick,
                    self.player_count as u8,
                    self.team_mask,
                    kills,
                    deaths,
                ) {
                    self.result = Some(res);
                }
            }
        }
        if self.result.is_none() && tick % 2 != 0 {
            return Step::Wait;
        }
        let mut out = [None; MAX_PLAYERS];
        for i in 0..self.player_count {
            if (self.active_mask & (1 << i)) == 0 {
                continue;
            }
            let Some(body) = self.duel.arena_snapshot_body(i, self.inputs[i].accepted) else {
                return Step::Abort;
            };
            out[i] = Some(Packet {
                start: self.start,
                tick,
                body,
            });
        }
        Step::Send(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halo_net::lobby::Seat;
    #[test]
    fn dedicated_timing_echo_is_once_per_seat_and_early_probes_cannot_arm_play() {
        use halo_net::lobby::Rules;
        let Ok(packs) = std::env::var("HALO_TEST_PACKS") else {
            return;
        };
        let bsp = std::fs::read(format!("{packs}/beavercreek/bsp0.hpak")).unwrap();
        let props = std::fs::read(format!("{packs}/beavercreek/props.hpak")).unwrap();
        let rules = Rules::DUEL;
        let mut tickets = [None; MAX_PLAYERS];
        for i in 0..2 {
            tickets[i] = Some(LoadTicket {
                session: (i + 1) as u32,
                attempt: 1,
                revision: 1,
                round: 1,
                digest: 1,
                rules,
                seat: Seat::Host,
            });
        }
        let mut world = halo_sim::World::new([0.; 3], 0.);
        for both_ready in [false, true] {
            let duel = Duel::from_map_arena(&mut world, rules, 2, 0, 0, &bsp, &props).unwrap();
            let mut round = Round::new(duel, 2, 0, tickets, 123);
            let mut buf = [0; halo_net::play::MAX_BYTES];
            let mut delayed: Option<Packet> = None;
            for tick in 0..COUNTDOWN_TICKS {
                let step = round.step();
                if let Some(ack) = delayed.take() {
                    let bytes = ack.encode(tickets[1].unwrap(), &mut buf).unwrap();
                    assert_eq!(
                        round.receive(1, bytes),
                        Some(Packet {
                            body: Body::Pong,
                            ..ack
                        })
                    );
                    assert!(round.receive(1, bytes).is_none());
                }
                let Step::Send(beacons) = step else {
                    continue;
                };
                for i in 0..2 {
                    let Some(beacon) = beacons[i] else { continue };
                    if !both_ready && i == 1 && tick >= COUNTDOWN_TICKS - 30 {
                        continue;
                    }
                    let ack = Packet {
                        body: Body::Ack,
                        ..beacon
                    };
                    let future = Packet {
                        tick: tick + BEACON_INTERVAL,
                        ..ack
                    };
                    assert!(round
                        .receive(i, future.encode(tickets[i].unwrap(), &mut buf).unwrap())
                        .is_none());
                    let bytes = ack.encode(tickets[i].unwrap(), &mut buf).unwrap();
                    assert!(round.receive(1 - i, bytes).is_none());
                    // The second seat has one fast sample and a slower median.
                    if i == 1 && tick > 0 {
                        delayed = Some(ack);
                        continue;
                    }
                    assert_eq!(
                        round.receive(i, bytes),
                        Some(Packet {
                            body: Body::Pong,
                            ..ack
                        })
                    );
                    assert!(round.receive(i, bytes).is_none());
                }
            }
            if both_ready {
                assert!(matches!(round.step(), Step::Send(_)));
                assert_eq!(&round.rewind[..2], &[3, MAX_REWIND]);
            } else {
                assert!(matches!(round.step(), Step::Abort));
            }
        }
    }

    #[test]
    fn input_is_bounded_deduplicated_and_does_not_repeat_fire() {
        let mut q = Inputs::default();
        let m = Movement {
            fire: true,
            forward: 87,
            ..Default::default()
        };
        assert!(!q.push(8, 7, m));
        assert!(!q.push(8, 24, m));
        assert!(q.push(8, 9, m));
        assert!(!q.push(8, 9, Movement::default()));
        assert_eq!(q.take(8), Movement::default());
        assert_eq!(q.take(9), m);
        assert_eq!(q.take(10), m.held());
        assert_eq!(q.take(12), Movement::default());
        assert_eq!(q.applied, 1);
    }
}
