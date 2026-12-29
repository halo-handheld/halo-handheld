//! Remote presentation only. Keep the latest pose in the replica and two
//! earlier samples so a short burst can still render the intervening turn.
use super::{Player, HZ};

#[derive(Clone, Copy)]
struct Pose {
    tick: u32,
    position: [f32; 3],
    yaw: f32,
    pitch: f32,
    crouching: bool,
}

impl Pose {
    fn new(tick: u32, p: &Player) -> Self {
        Self {
            tick,
            position: p.position,
            yaw: p.yaw,
            pitch: p.pitch,
            crouching: p.crouching,
        }
    }
}

#[derive(Default)]
pub(super) struct Motion {
    prior: [Option<Pose>; 2],
    // Distance behind the newest snapshot in thousandths of a simulation tick.
    delay: u32,
}

impl Motion {
    fn remaining(&self, ms: u32) -> u32 {
        let elapsed = ms.min(1000) * HZ;
        // Shed extra buffering gradually when arrivals settle.
        let catch_up = (elapsed / 8).min(self.delay.saturating_sub(2000));
        self.delay.saturating_sub(elapsed + catch_up)
    }

    pub(super) fn push(
        &mut self,
        previous: (u32, Player),
        tick: u32,
        next: &Player,
        ms: u32,
        dedicated: bool,
    ) {
        let (old_tick, old) = previous;
        let gap = tick.wrapping_sub(old_tick);
        let max_step = if dedicated {
            ((gap.max(2) as f32) * 0.75).clamp(1.2, 3.5)
        } else {
            1.0
        };
        if old.respawn.is_some()
            || next.respawn.is_some()
            || old.deaths != next.deaths
            || (0..3).any(|k| (old.position[k] - next.position[k]).abs() >= max_step)
            || (dedicated && gap > 6)
        {
            *self = Self::default();
            return;
        }
        self.prior = [Some(Pose::new(old_tick, &old)), self.prior[0]];
        self.delay = if dedicated {
            (self.remaining(ms) + gap * 1000).min(3000)
        } else {
            2000
        };
    }

    pub(super) fn render(&self, tick: u32, p: &mut Player, ms: u32, dedicated: bool) {
        let mut age = self.remaining(ms);
        let mut end = Pose::new(tick, p);
        for start in self.prior.iter().flatten() {
            if age == 0 {
                return;
            }
            let span = if dedicated {
                end.tick.wrapping_sub(start.tick) * 1000
            } else {
                2000
            };
            if age <= span {
                let t = 1. - age as f32 / span as f32;
                for k in 0..3 {
                    p.position[k] = start.position[k] + (end.position[k] - start.position[k]) * t;
                }
                let mut delta = end.yaw - start.yaw;
                if dedicated {
                    p.crouching = if t < 0.5 {
                        start.crouching
                    } else {
                        end.crouching
                    };
                    use core::f32::consts::{PI, TAU};
                    delta %= TAU;
                    if delta > PI {
                        delta -= TAU;
                    }
                    if delta < -PI {
                        delta += TAU;
                    }
                }
                p.yaw = start.yaw + delta * t;
                p.pitch = start.pitch + (end.pitch - start.pitch) * t;
                return;
            }
            age -= span;
            end = *start;
        }
    }
}
