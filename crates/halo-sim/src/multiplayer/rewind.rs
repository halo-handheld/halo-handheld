//! Bounded server history. Only ray tests see old capsules. Never restore
//! world state, re-run an action, or let a packet specify a target pose.
use super::{Biped, Duel, DuelError, Frame, Movement};
use halo_net::play::MAX_PLAYERS;

pub const MAX_REWIND: usize = 6; // 200 ms at 30 Hz for US <-> EU cross-region play

#[derive(Clone, Copy)]
pub(crate) struct Pose {
    pub pos: [f32; 3],
    pub crouching: bool,
    deaths: u16,
}

impl Pose {
    fn current(b: &Biped) -> Self {
        Self {
            pos: b.pos,
            crouching: b.crouching,
            deaths: b.deaths,
        }
    }

    fn continuous(self, next: Self) -> bool {
        self.deaths == next.deaths && (0..3).all(|k| (self.pos[k] - next.pos[k]).abs() < 1.)
    }

    fn continuous_span(self, current: Self) -> bool {
        self.deaths == current.deaths && (0..3).all(|k| (self.pos[k] - current.pos[k]).abs() < 2.5)
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Targets([Option<Pose>; MAX_PLAYERS]);

impl Targets {
    pub(crate) fn pose(&self, i: usize, b: &Biped) -> Pose {
        // A teleporter may also fire during movement, before a sniper sweep.
        let current = Pose::current(b);
        self.0
            .get(i)
            .copied()
            .flatten()
            .filter(|p| p.continuous_span(current))
            .unwrap_or(current)
    }
}

/// Per-shooter rewound target poses for sniper bullets flying during `integrate_world`.
#[derive(Default, Clone, Copy)]
pub(crate) struct BulletTargets([Targets; MAX_PLAYERS]);

impl BulletTargets {
    pub(crate) fn pose(&self, owner: usize, target: usize, b: &Biped) -> Pose {
        self.0
            .get(owner)
            .map_or_else(|| Pose::current(b), |t| t.pose(target, b))
    }
}

#[derive(Default)]
pub struct ShotHistory {
    // Newest first, indexed by target seat. A discontinuity invalidates the entire
    // older track for that seat, even if a player teleports back immediately.
    tracks: [[Option<Pose>; MAX_REWIND]; MAX_PLAYERS],
    next: Option<u32>,
}

impl ShotHistory {
    /// Drop every recorded pose (Warmup -> Live reset: tick numbering restarts at 0).
    pub fn clear(&mut self) {
        self.tracks = Default::default();
        self.next = None;
    }

    /// Seat reuse can look like ordinary movement when both lives have zero deaths.
    pub fn forget_seat(&mut self, seat: usize) {
        if let Some(track) = self.tracks.get_mut(seat) {
            track.fill(None);
        }
    }

    fn sample_arena(
        &mut self,
        duel: &Duel<'_>,
        ages: [usize; MAX_PLAYERS],
    ) -> ([Targets; MAX_PLAYERS], BulletTargets) {
        let tick = duel.world().tick_count;
        let count = duel.player_count.min(MAX_PLAYERS);
        let mut rays = [Targets::default(); MAX_PLAYERS];
        let mut bullets = BulletTargets::default();
        for t in 0..count {
            let track = &mut self.tracks[t];
            let b = &duel.world().bipeds[t];
            let now = Pose::current(b);
            if !b.active
                || b.health <= 0.
                || self.next != Some(tick)
                || track[0].is_some_and(|last| !last.continuous(now))
            {
                track.fill(None);
            }
            for shooter in 0..count {
                if shooter == t {
                    continue;
                }
                let age = ages[shooter].min(MAX_REWIND);
                if age > 0 {
                    rays[shooter].0[t] = track[age - 1];
                    // The sniper travels after this tick's player movement. Its
                    // segment therefore tests the pose one tick later than a ray.
                    bullets.0[shooter].0[t] = if age == 1 { Some(now) } else { track[age - 2] };
                }
            }
            track.rotate_right(1);
            track[0] = (b.active && b.health > 0.).then_some(now);
        }
        self.next = Some(tick.wrapping_add(1));
        (rays, bullets)
    }
}

impl Duel<'_> {
    /// Only the dedicated server supplies a history and per-shooter ages (2-player wrapper).
    pub fn advance_with_history(
        &mut self,
        frame: Frame,
        history: &mut ShotHistory,
        ages: [usize; 2],
    ) -> Result<(), DuelError> {
        let mut inputs = [Movement::default(); MAX_PLAYERS];
        inputs[0] = frame.host;
        inputs[1] = frame.guest;
        let mut full_ages = [0usize; MAX_PLAYERS];
        full_ages[0] = ages[0];
        full_ages[1] = ages[1];
        self.advance_arena_with_history(frame.tick, &inputs, self.active_mask, history, full_ages)
    }

    /// Authoritative 2..=6 player dedicated arena tick with per-shooter lag rewind.
    pub fn advance_arena_with_history(
        &mut self,
        tick: u32,
        inputs: &[Movement; MAX_PLAYERS],
        active_mask: u8,
        history: &mut ShotHistory,
        ages: [usize; MAX_PLAYERS],
    ) -> Result<(), DuelError> {
        self.check_tick(tick)?;
        self.active_mask = active_mask;
        let (rays, bullets) = history.sample_arena(self, ages);
        self.advance_arena_checked(inputs, rays, bullets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_player_cannot_be_hit_at_the_previous_occupants_pose() {
        let mut history = ShotHistory::default();
        let old = Pose { pos: [0.; 3], crouching: true, deaths: 0 };
        history.tracks[0].fill(Some(old));
        history.tracks[1].fill(Some(old));
        history.forget_seat(1);
        assert!(history.tracks[1].iter().all(Option::is_none));
        assert!(history.tracks[0].iter().all(Option::is_some));
    }
}
