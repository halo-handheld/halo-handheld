//! Both devices are replicas. Each sees itself at guest index 1, including
//! scores, weapon ownership and result acknowledgments. Only the server steps.
use halo_net::{
    lobby::{LoadTicket, Seat},
    play::{Body, Movement, Packet, RoundResult, COUNTDOWN_TICKS},
};
use halo_sim::multiplayer::{Duel, Frame};

#[derive(Default)]
struct Inputs {
    queue: [Option<(u32, Movement)>; 16],
    accepted: Option<u32>,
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
    ack: [bool; 2],
    last_input: [u32; 2],
    pub results: Option<[RoundResult; 2]>,
    done: [bool; 2],
    result_wait: u32,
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
            ack: [false; 2],
            last_input: [0; 2],
            results: None,
            done: [false; 2],
            result_wait: 0,
        }
    }

    pub fn receive(&mut self, i: usize, bytes: &[u8]) {
        let Some(pkt) = Packet::decode(self.tickets[i], bytes) else {
            return;
        };
        if pkt.start != self.start[i] {
            return;
        }
        let tick = self.duel.world().tick_count;
        match pkt.body {
            Body::Ack
                if self.elapsed <= COUNTDOWN_TICKS
                    && pkt.tick < self.elapsed
                    && pkt.tick >= COUNTDOWN_TICKS - 30
                    && pkt.tick % 6 == 0 =>
            {
                self.ack[i] = true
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
                    self.done[i] = true
                }
            }
            _ => {}
        }
    }

    pub fn step(&mut self) -> Step {
        if self.elapsed < COUNTDOWN_TICKS {
            let tick = self.elapsed;
            self.elapsed += 1;
            if tick % 6 != 0 {
                return Step::Wait;
            }
            return Step::Send([0, 1].map(|i| Packet {
                start: self.start[i],
                tick,
                body: Body::Countdown,
            }));
        }
        if self.ack != [true; 2] {
            return Step::Abort;
        }
        if self.results.is_some() {
            if self.done == [true; 2] {
                return Step::Complete;
            }
            self.result_wait += 1;
            if self.result_wait >= 150 {
                return Step::Abort;
            }
            if self.result_wait % 6 != 0 {
                return Step::Wait;
            }
        } else if self.elapsed == COUNTDOWN_TICKS {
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
            if self.duel.advance(frame).is_err() {
                return Step::Abort;
            }
        }
        let tick = self.duel.world().tick_count;
        let b = &self.duel.world().bipeds;
        let totals = |i: usize| {
            RoundResult::from_totals(
                self.tickets[i],
                tick,
                [b[1 - i].kills, b[i].kills],
                [b[1 - i].deaths, b[i].deaths],
            )
        };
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
    }
}
