//! Bounded server history. Only ray tests see old capsules. Never restore
//! world state, re-run an action, or let a packet specify a target pose.
use super::{Biped, Duel, DuelError, Frame};

pub const MAX_REWIND: usize = 4; // 133 ms at 30 Hz, below the 150 ms limit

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
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Targets([Option<Pose>; 2]);

impl Targets {
    pub(crate) fn pose(&self, i: usize, b: &Biped) -> Pose {
        // A teleporter may also fire during movement, before a sniper sweep.
        let current = Pose::current(b);
        self.0
            .get(i)
            .copied()
            .flatten()
            .filter(|p| p.continuous(current))
            .unwrap_or(current)
    }
}

#[derive(Default)]
pub struct ShotHistory {
    // Newest first, indexed by target. A discontinuity invalidates the entire
    // older track for that seat, even if a player teleports back immediately.
    tracks: [[Option<Pose>; MAX_REWIND]; 2],
    next: Option<u32>,
}

impl ShotHistory {
    fn sample(&mut self, duel: &Duel<'_>, ages: [usize; 2]) -> (Targets, Targets) {
        let tick = duel.world().tick_count;
        let mut rays = Targets::default();
        let mut bullets = Targets::default();
        for (i, track) in self.tracks.iter_mut().enumerate() {
            let b = &duel.world().bipeds[i];
            let now = Pose::current(b);
            if !b.active
                || b.health <= 0.
                || self.next != Some(tick)
                || track[0].is_some_and(|last| !last.continuous(now))
            {
                track.fill(None);
            }
            let age = ages[1 - i].min(MAX_REWIND);
            if age > 0 {
                rays.0[i] = track[age - 1];
                // The sniper travels after this tick's player movement. Its
                // segment therefore tests the pose one tick later than a ray.
                bullets.0[i] = if age == 1 { Some(now) } else { track[age - 2] };
            }
            track.rotate_right(1);
            track[0] = (b.active && b.health > 0.).then_some(now);
        }
        self.next = Some(tick.wrapping_add(1));
        (rays, bullets)
    }
}

impl Duel<'_> {
    /// Only the dedicated server supplies a history and per-shooter ages.
    pub fn advance_with_history(
        &mut self,
        frame: Frame,
        history: &mut ShotHistory,
        ages: [usize; 2],
    ) -> Result<(), DuelError> {
        self.check_frame(&frame)?;
        let (rays, bullets) = history.sample(self, ages);
        self.advance_checked(frame, rays, bullets)
    }
}
