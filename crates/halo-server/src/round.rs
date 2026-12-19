//! Both devices are replicas. Each sees itself at guest index 1, including
//! scores, weapon ownership and result acknowledgments. Only the server steps.
use halo_net::{
    lobby::{LoadTicket, Seat},
    play::{Body, Movement, Packet, RoundResult, BEACON_INTERVAL, COUNTDOWN_TICKS},
};
use halo_sim::multiplayer::{Duel, Frame, ShotHistory, MAX_REWIND};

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

fn view(mut body: Body, seat: usize, accepted: Option<u32>) -> Body {
    if let Body::Snapshot {
        players,
        projectiles,
        accepted: a,
        ..
    } = &mut body
    {
        *a = accepted;
        if seat == 0 {
            players.swap(0, 1);
            for p in projectiles.0.iter_mut().flatten() {
                p.owner = if p.owner == Seat::Host {
                    Seat::Guest
                } else {
                    Seat::Host
                };
            }
        }
    }
    body
}

pub struct Round<'a> {
    duel: Duel<'a>,
    pub tickets: [LoadTicket; 2],
    inputs: [Inputs; 2],
    start: [u32; 2],
    elapsed: u32,
    echoed: [u16; 2],
    fast_echoes: [u32; 2],
    rewind: [usize; 2],
    history: ShotHistory,
    last_input: [u32; 2],
    pub results: Option<[RoundResult; 2]>,
    done: [bool; 2],
    result_wait: u32,
    #[cfg(test)]
    pub crossing: bool,
    #[cfg(test)]
    pub pads: Option<crate::match_check::Pads<'a>>,
}
pub enum Step {
    Wait,
    Send([Packet; 2]),
    Complete,
    Abort,
}

impl<'a> Round<'a> {
    pub fn new(mut duel: Duel<'a>, tickets: [LoadTicket; 2], nonce: u32) -> Self {
        let rows = duel.dedicated_starts(nonce);
        let start =
            [0, 1].map(|i| halo_net::play::dedicated_start(nonce, [rows[1 - i], rows[i]]).unwrap());
        Self {
            duel,
            tickets,
            inputs: Default::default(),
            start,
            elapsed: 0,
            echoed: [0; 2],
            fast_echoes: [0; 2],
            rewind: [0; 2],
            history: ShotHistory::default(),
            last_input: [0; 2],
            results: None,
            done: [false; 2],
            result_wait: 0,
            #[cfg(test)]
            crossing: false,
            #[cfg(test)]
            pads: None,
        }
    }

    pub fn receive(&mut self, i: usize, bytes: &[u8]) -> Option<Packet> {
        let pkt = Packet::decode(self.tickets[i], bytes)?;
        if pkt.start != self.start[i] {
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
                if self.elapsed > COUNTDOWN_TICKS && self.results.is_none() =>
            {
                for (j, m) in samples.into_iter().take(count as usize).enumerate() {
                    if self.inputs[i].push(tick, pkt.tick.wrapping_sub(j as u32), m) {
                        self.last_input[i] = tick;
                    }
                }
            }
            Body::ResultAck { kills, deaths } if pkt.tick == tick => {
                if self
                    .results
                    .is_some_and(|r| r[i].kills == kills && r[i].deaths == deaths)
                {
                    if !self.done[i] {
                        println!(
                            "Result ack seat={} tick={tick} kills={kills:?} deaths={deaths:?}",
                            i + 1
                        );
                        self.done[i] = true;
                    }
                }
            }
            _ => {}
        }
        None
    }

    /// Excludes held movement and neutral frames substituted after a gap.
    pub fn inputs_applied(&self) -> [u32; 2] {
        [self.inputs[0].applied, self.inputs[1].applied]
    }

    pub fn step(&mut self) -> Step {
        if self.elapsed < COUNTDOWN_TICKS {
            let tick = self.elapsed;
            self.elapsed += 1;
            if tick % BEACON_INTERVAL != 0 {
                return Step::Wait;
            }
            return Step::Send([0, 1].map(|i| Packet {
                start: self.start[i],
                tick,
                body: Body::Countdown,
            }));
        }
        // A timing sample from earlier in the countdown cannot arm the match.
        const FINAL_SECOND: u32 = (COUNTDOWN_TICKS - 30) / BEACON_INTERVAL;
        if self.echoed.iter().any(|acks| acks >> FINAL_SECOND == 0) {
            return Step::Abort;
        }
        if self.results.is_some() {
            // Leave a readable final board on both clients. Never step the
            // simulation or repeat the winning action during the hold.
            self.result_wait += 1;
            if self.done == [true; 2] {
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
            self.rewind = [0, 1].map(|i| {
                if self.fast_echoes[i] * 2 > self.echoed[i].count_ones() {
                    3
                } else {
                    MAX_REWIND
                }
            });
            println!("Dedicated rewind ticks={:?}", self.rewind);
            self.elapsed += 1;
        } else {
            let tick = self.duel.world().tick_count;
            if self.last_input.iter().any(|t| tick.wrapping_sub(*t) >= 150) {
                return Step::Abort;
            }
            let frame = Frame {
                tick,
                host: self.inputs[0].take(tick),
                guest: self.inputs[1].take(tick),
            };
            #[cfg(test)]
            let frame = self
                .pads
                .as_mut()
                .map_or(frame, |p| p.sample(self.duel.world(), tick));
            let ages = self.rewind;
            // Test controllers observe live positions on the server.
            #[cfg(test)]
            let ages = if self.pads.is_some() { [0; 2] } else { ages };
            if self
                .duel
                .advance_with_history(frame, &mut self.history, ages)
                .is_err()
            {
                return Step::Abort;
            }
        }
        let tick = self.duel.world().tick_count;
        let b = &self.duel.world().bipeds;
        #[cfg(test)]
        if self.crossing {
            if let Some(Body::Snapshot { players, .. }) = self.duel.snapshot_body(None) {
                let [x, y, z] = players[1].position;
                let shots = players[0].shots;
                println!(
                    "Cross {tick} {x} {y} {z} {} {} {}",
                    shots.fired, shots.hits, players[1].deaths
                );
            }
        }
        let totals = |i: usize| {
            RoundResult::from_totals(
                self.tickets[i],
                tick,
                [b[1 - i].kills, b[i].kills],
                [b[1 - i].deaths, b[i].deaths],
            )
        };
        #[cfg(test)]
        if self.results.is_none() {
            if let Some(p) = &mut self.pads {
                p.observe(self.duel.world());
            }
        }
        if let (Some(a), Some(b)) = (totals(0), totals(1)) {
            self.results = Some([a, b])
        }
        if self.results.is_none() && tick % 2 != 0 {
            return Step::Wait;
        }
        let Some(body) = self.duel.snapshot_body(None) else {
            return Step::Abort;
        };
        Step::Send([0, 1].map(|i| Packet {
            start: self.start[i],
            tick,
            body: view(body, i, self.inputs[i].accepted),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dedicated_timing_echo_is_once_per_seat_and_early_probes_cannot_arm_play() {
        use halo_net::lobby::Rules;
        let Ok(packs) = std::env::var("HALO_TEST_PACKS") else {
            return;
        };
        let bsp = std::fs::read(format!("{packs}/beavercreek/bsp0.hpak")).unwrap();
        let props = std::fs::read(format!("{packs}/beavercreek/props.hpak")).unwrap();
        let rules = Rules::DUEL;
        let tickets = [1, 2].map(|session| LoadTicket {
            session,
            attempt: 1,
            revision: 1,
            round: 1,
            digest: 1,
            rules,
            seat: Seat::Host,
        });
        let mut world = halo_sim::World::new([0.; 3], 0.);
        for both_ready in [false, true] {
            let duel = Duel::from_map(&mut world, rules, Seat::Host, &bsp, &props).unwrap();
            let mut round = Round::new(duel, tickets, 123);
            let mut buf = [0; halo_net::play::MAX_BYTES];
            let mut delayed: Option<Packet> = None;
            for tick in 0..COUNTDOWN_TICKS {
                let step = round.step();
                if let Some(ack) = delayed.take() {
                    let bytes = ack.encode(tickets[1], &mut buf).unwrap();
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
                for (i, beacon) in beacons.into_iter().enumerate() {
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
                        .receive(i, future.encode(tickets[i], &mut buf).unwrap())
                        .is_none());
                    let bytes = ack.encode(tickets[i], &mut buf).unwrap();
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
                assert_eq!(round.rewind, [3, MAX_REWIND]);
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
