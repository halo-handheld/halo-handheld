//! Authentic OpenCE `first_person_weapons_update` State Machine (`#![no_std]`, zero `alloc`, Phase 10C).
//!
//! Reference: `halo-ce-gameplay-reference.md` §5.2:
//! - Runs after `effects_update` with the global simulation RNG seed strictly untouched!
//! - Drives exact retail Xbox Halo CE 30 Hz `antr` clip durations (87f AR reload, 35f Pistol ready flip,
//!   37f/38f left-hand grenade throw, 37f/45f melee bash, 11f put-away, idle/moving/posing).
//! - Supports `Unarmed` state (for `a10` Cryo Bay & Bridge prior to receiving Keyes's Pistol).

use crate::WeaponKind;
use pack_format::fp_pack::FpClipKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FpAnimState {
    Unarmed,
    Idle,
    Moving,
    Firing,
    ReloadFull,
    ReloadEmpty,
    /// Shotgun shell-by-shell reload intro (`first-person enter`, 15f).
    ReloadEnter,
    /// Shotgun single-shell insert loop (`first-person reload-empty`, 12f per shell).
    ReloadLoop,
    /// Shotgun shell-by-shell reload exit with shell chambered (`first-person exit-full`, 24f).
    ReloadExitFull,
    /// Shotgun shell-by-shell reload exit from empty with pump (`first-person exit-empty`, 42f).
    ReloadExitEmpty,
    Ready,
    PutAway,
    Melee,
    ThrowGrenade,
    Posing,
    /// Plasma Rifle / Plasma Pistol overheat vent intro (`first-person overheating`, 58f/34f).
    Overheating,
    /// Plasma Rifle / Plasma Pistol overheated idle loop (`first-person overheated`, 50f/9f).
    Overheated,
    /// Plasma Rifle / Plasma Pistol overheat vent recovery (`first-person o-h-exit`, 35f/24f).
    OverheatExit,
    /// Plasma Pistol overcharge hold loop (`first-person overcharged`, 20f).
    Overcharged,
    /// Plasma Pistol heavy EMP overcharge blast (`first-person fire-2`, 24f).
    FireCharged,
}

#[derive(Clone, Copy, Debug)]
pub struct FpWeaponController {
    pub state: FpAnimState,
    /// Weapon visually displayed right now (stays on old weapon during 11-tick `PutAway`, then swaps!).
    pub visual_weapon: WeaponKind,
    /// Pending weapon to equip once `PutAway` finishes.
    pub pending_weapon: Option<WeaponKind>,
    /// Elapsed ticks inside the current animation clip (30 Hz).
    pub state_ticks: u16,
    /// Exact retail duration of the current non-looping clip (30 Hz).
    pub state_duration: u16,
    /// Idle counter before playing `Posing` fidget (deterministic, NEVER touches global `rng_state`!).
    pub idle_ticks: u16,
    /// Walking phase counter for smooth `Moving` clip playback.
    pub move_ticks: u16,
    pub unarmed: bool,
    /// True while the local player is carrying a CTF flag (`weapons\flag\fp\fp.antr` clip timings).
    pub carrying_flag: bool,
    /// True while the local player is carrying the Oddball skull (`weapons\ball\fp\fp.antr` clip timings).
    pub carrying_ball: bool,
}

impl FpWeaponController {
    pub const fn new(start_weapon: WeaponKind) -> Self {
        Self {
            state: FpAnimState::Ready,
            visual_weapon: start_weapon,
            pending_weapon: None,
            state_ticks: 0,
            state_duration: Self::clip_duration(start_weapon, FpAnimState::Ready),
            idle_ticks: 0,
            move_ticks: 0,
            unarmed: false,
            carrying_flag: false,
            carrying_ball: false,
        }
    }

    /// Exact retail Xbox `weapons\flag\fp\fp.antr` clip durations (30 Hz).
    pub const fn flag_clip_duration(st: FpAnimState) -> u16 {
        match st {
            FpAnimState::Ready => 21,
            FpAnimState::Melee => 40,
            FpAnimState::Posing => 75,
            FpAnimState::Idle => 60,
            FpAnimState::Moving => 25,
            FpAnimState::Unarmed => 1,
            _ => 21,
        }
    }

    /// Retail Xbox `weapons\ball\fp\fp.antr` clip durations (30 Hz).
    pub const fn ball_clip_duration(st: FpAnimState) -> u16 {
        match st {
            FpAnimState::Ready => 24,
            FpAnimState::Melee => 32,
            FpAnimState::Posing => 120,
            FpAnimState::Idle => 48,
            FpAnimState::Moving => 12,
            FpAnimState::Unarmed => 1,
            _ => 24,
        }
    }

    pub const fn clip_duration(w: WeaponKind, st: FpAnimState) -> u16 {
        match (w, st) {
            (WeaponKind::AssaultRifle, FpAnimState::Firing) => 21,
            (WeaponKind::AssaultRifle, FpAnimState::ReloadFull | FpAnimState::ReloadEmpty) => 87,
            (WeaponKind::AssaultRifle, FpAnimState::Ready) => 29,
            (WeaponKind::AssaultRifle, FpAnimState::PutAway) => 11,
            (WeaponKind::AssaultRifle, FpAnimState::Melee) => 37,
            (WeaponKind::AssaultRifle, FpAnimState::ThrowGrenade) => 37,
            (WeaponKind::AssaultRifle, FpAnimState::Posing) => 118,

            (WeaponKind::Pistol, FpAnimState::Firing) => 15,
            (WeaponKind::Pistol, FpAnimState::ReloadFull) => 65,
            (WeaponKind::Pistol, FpAnimState::ReloadEmpty) => 67,
            (WeaponKind::Pistol, FpAnimState::Ready) => 35, // Iconic 35-frame Pistol flip!
            (WeaponKind::Pistol, FpAnimState::PutAway) => 11,
            (WeaponKind::Pistol, FpAnimState::Melee) => 45,
            (WeaponKind::Pistol, FpAnimState::ThrowGrenade) => 38,
            (WeaponKind::Pistol, FpAnimState::Posing) => 133,

            (WeaponKind::PlasmaRifle, FpAnimState::Firing) => 22,
            (WeaponKind::PlasmaRifle, FpAnimState::ReloadFull | FpAnimState::ReloadEmpty | FpAnimState::Overheating) => 58,
            (WeaponKind::PlasmaRifle, FpAnimState::Overheated) => 50,
            (WeaponKind::PlasmaRifle, FpAnimState::OverheatExit) => 35,
            (WeaponKind::PlasmaRifle, FpAnimState::Ready) => 29,
            (WeaponKind::PlasmaRifle, FpAnimState::PutAway) => 11,
            (WeaponKind::PlasmaRifle, FpAnimState::Melee) => 36,
            (WeaponKind::PlasmaRifle, FpAnimState::ThrowGrenade) => 37,
            (WeaponKind::PlasmaRifle, FpAnimState::Posing) => 105,

            (WeaponKind::PlasmaPistol, FpAnimState::Firing) => 13,
            (WeaponKind::PlasmaPistol, FpAnimState::FireCharged) => 24,
            (WeaponKind::PlasmaPistol, FpAnimState::Overcharged) => 20,
            (WeaponKind::PlasmaPistol, FpAnimState::ReloadFull | FpAnimState::ReloadEmpty | FpAnimState::Overheating) => 34,
            (WeaponKind::PlasmaPistol, FpAnimState::Overheated) => 9,
            (WeaponKind::PlasmaPistol, FpAnimState::OverheatExit) => 24,
            (WeaponKind::PlasmaPistol, FpAnimState::Ready) => 14,
            (WeaponKind::PlasmaPistol, FpAnimState::PutAway) => 11,
            (WeaponKind::PlasmaPistol, FpAnimState::Melee) => 33,
            (WeaponKind::PlasmaPistol, FpAnimState::ThrowGrenade) => 37,
            (WeaponKind::PlasmaPistol, FpAnimState::Posing) => 119,

            // Exact retail Xbox `weapons\sniper rifle\fp\fp.antr` clip lengths
            (WeaponKind::SniperRifle, FpAnimState::Firing) => 19,
            (WeaponKind::SniperRifle, FpAnimState::ReloadFull) => 83,
            (WeaponKind::SniperRifle, FpAnimState::ReloadEmpty) => 94,
            (WeaponKind::SniperRifle, FpAnimState::Ready) => 29,
            (WeaponKind::SniperRifle, FpAnimState::PutAway) => 11,
            (WeaponKind::SniperRifle, FpAnimState::Melee) => 36,
            (WeaponKind::SniperRifle, FpAnimState::ThrowGrenade) => 37,
            (WeaponKind::SniperRifle, FpAnimState::Posing) => 166,

            // Exact retail Xbox `weapons\needler\fp\fp.antr` clip lengths (Melee = 48f, Reload = 70f!)
            (WeaponKind::Needler, FpAnimState::Firing) => 8,
            (WeaponKind::Needler, FpAnimState::ReloadFull | FpAnimState::ReloadEmpty) => 70,
            (WeaponKind::Needler, FpAnimState::Ready) => 23,
            (WeaponKind::Needler, FpAnimState::PutAway) => 11,
            (WeaponKind::Needler, FpAnimState::Melee) => 48,
            (WeaponKind::Needler, FpAnimState::ThrowGrenade) => 37,
            (WeaponKind::Needler, FpAnimState::Posing) => 88,

            // Exact retail Xbox `weapons\rocket launcher\fp\fp.antr` clip lengths
            (WeaponKind::RocketLauncher, FpAnimState::Firing) => 28,
            (WeaponKind::RocketLauncher, FpAnimState::ReloadFull) => 111,
            (WeaponKind::RocketLauncher, FpAnimState::ReloadEmpty) => 125,
            (WeaponKind::RocketLauncher, FpAnimState::Ready) => 22,
            (WeaponKind::RocketLauncher, FpAnimState::PutAway) => 11,
            (WeaponKind::RocketLauncher, FpAnimState::Melee) => 52,
            (WeaponKind::RocketLauncher, FpAnimState::ThrowGrenade) => 43,
            (WeaponKind::RocketLauncher, FpAnimState::Posing) => 118,

            // Exact retail Xbox `weapons\shotgun\fp\fp.antr` clip lengths
            (WeaponKind::Shotgun, FpAnimState::Firing) => 26,
            (WeaponKind::Shotgun, FpAnimState::ReloadEnter) => 15,
            (WeaponKind::Shotgun, FpAnimState::ReloadLoop) => 12,
            (WeaponKind::Shotgun, FpAnimState::ReloadExitFull) => 24,
            (WeaponKind::Shotgun, FpAnimState::ReloadExitEmpty) => 42,
            (WeaponKind::Shotgun, FpAnimState::ReloadFull) => 15,
            (WeaponKind::Shotgun, FpAnimState::ReloadEmpty) => 12,
            (WeaponKind::Shotgun, FpAnimState::Ready) => 23,
            (WeaponKind::Shotgun, FpAnimState::PutAway) => 11,
            (WeaponKind::Shotgun, FpAnimState::Melee) => 36,
            (WeaponKind::Shotgun, FpAnimState::ThrowGrenade) => 37,
            (WeaponKind::Shotgun, FpAnimState::Posing) => 66,

            (_, FpAnimState::ReloadEnter) => 15,
            (_, FpAnimState::ReloadLoop) => 12,
            (_, FpAnimState::ReloadExitFull) => 24,
            (_, FpAnimState::ReloadExitEmpty) => 42,
            (_, FpAnimState::Overheating) => 34,
            (_, FpAnimState::Overheated) => 20,
            (_, FpAnimState::OverheatExit) => 24,
            (_, FpAnimState::Overcharged) => 20,
            (_, FpAnimState::FireCharged) => 24,
            (_, FpAnimState::Idle) => 80,
            (_, FpAnimState::Moving) => 26,
            (_, FpAnimState::Unarmed) => 1,
        }
    }

    pub fn active_clip_kind(&self) -> FpClipKind {
        match self.state {
            FpAnimState::Unarmed | FpAnimState::Idle => FpClipKind::Idle,
            FpAnimState::Moving => FpClipKind::Moving,
            FpAnimState::Firing => FpClipKind::Firing,
            FpAnimState::ReloadFull | FpAnimState::Overheating => FpClipKind::ReloadFull,
            FpAnimState::ReloadEmpty => FpClipKind::ReloadEmpty,
            FpAnimState::ReloadEnter => FpClipKind::ReloadEnter,
            FpAnimState::ReloadLoop => FpClipKind::ReloadEmpty,
            FpAnimState::ReloadExitFull => FpClipKind::ReloadExitFull,
            FpAnimState::ReloadExitEmpty => FpClipKind::ReloadExitEmpty,
            FpAnimState::Overheated => FpClipKind::Overheated,
            FpAnimState::OverheatExit => FpClipKind::OverheatExit,
            FpAnimState::Overcharged => FpClipKind::Overcharged,
            FpAnimState::FireCharged => FpClipKind::FireCharged,
            FpAnimState::Ready => FpClipKind::Ready,
            FpAnimState::PutAway => FpClipKind::PutAway,
            FpAnimState::Melee => FpClipKind::Melee,
            FpAnimState::ThrowGrenade => FpClipKind::ThrowGrenade,
            FpAnimState::Posing => FpClipKind::Posing,
        }
    }

    pub fn set_unarmed(&mut self, unarmed: bool, current_weapon: WeaponKind) {
        if self.unarmed == unarmed {
            return;
        }
        self.unarmed = unarmed;
        self.carrying_flag = false;
        self.carrying_ball = false;
        if unarmed {
            self.state = FpAnimState::Unarmed;
            self.state_ticks = 0;
            self.state_duration = 1;
            self.pending_weapon = None;
        } else {
            self.visual_weapon = current_weapon;
            self.enter(FpAnimState::Ready);
        }
    }

    fn enter(&mut self, next: FpAnimState) {
        self.state = next;
        self.state_ticks = 0;
        self.state_duration = if self.carrying_flag {
            Self::flag_clip_duration(next)
        } else if self.carrying_ball {
            Self::ball_clip_duration(next)
        } else {
            Self::clip_duration(self.visual_weapon, next)
        };
        if next != FpAnimState::Idle {
            self.idle_ticks = 0;
        }
    }

    /// Authentic Halo CE CTF Flag pickup (`weapons\flag\fp\fp.antr` `first-person ready` = 21f).
    pub fn on_flag_pickup(&mut self) {
        if self.unarmed {
            return;
        }
        self.carrying_flag = true;
        self.carrying_ball = false;
        self.pending_weapon = None;
        self.enter(FpAnimState::Ready);
    }

    /// Authentic Halo CE CTF Flag melee (`weapons\flag\fp\fp.antr` `first-person melee` = 40f).
    pub fn on_flag_melee(&mut self) {
        if self.unarmed {
            return;
        }
        self.carrying_flag = true;
        self.carrying_ball = false;
        self.pending_weapon = None;
        self.enter(FpAnimState::Melee);
    }

    /// Restore the carried gun smoothly with its `first-person ready` clip when dropping/capturing the flag.
    pub fn on_flag_drop(&mut self, current_weapon: WeaponKind) {
        self.carrying_flag = false;
        self.carrying_ball = false;
        if self.unarmed {
            return;
        }
        self.visual_weapon = current_weapon;
        self.pending_weapon = None;
        self.enter(FpAnimState::Ready);
    }

    /// Authentic Halo CE Oddball skull pickup (`weapons\ball\fp\fp.antr`).
    pub fn on_ball_pickup(&mut self) {
        if self.unarmed {
            return;
        }
        self.carrying_flag = false;
        self.carrying_ball = true;
        self.pending_weapon = None;
        self.enter(FpAnimState::Ready);
    }

    /// Authentic Halo CE Oddball skull melee (`weapons\ball\fp\fp.antr`).
    pub fn on_ball_melee(&mut self) {
        if self.unarmed {
            return;
        }
        self.carrying_flag = false;
        self.carrying_ball = true;
        self.pending_weapon = None;
        self.enter(FpAnimState::Melee);
    }

    /// Restore the carried gun smoothly when dropping the Oddball skull.
    pub fn on_ball_drop(&mut self, current_weapon: WeaponKind) {
        self.carrying_ball = false;
        self.carrying_flag = false;
        if self.unarmed {
            return;
        }
        self.visual_weapon = current_weapon;
        self.pending_weapon = None;
        self.enter(FpAnimState::Ready);
    }

    pub fn on_fire(&mut self, weapon: WeaponKind) {
        if self.unarmed {
            return;
        }
        self.visual_weapon = weapon;
        self.pending_weapon = None;
        self.enter(FpAnimState::Firing);
    }

    /// Plasma Pistol heavy EMP overcharge release (`first-person fire-2`, 24f),
    /// which transitions directly into `Overheating` upon completion.
    pub fn on_fire_charged(&mut self, weapon: WeaponKind) {
        if self.unarmed {
            return;
        }
        self.visual_weapon = weapon;
        self.pending_weapon = None;
        self.enter(FpAnimState::FireCharged);
    }

    /// Plasma Rifle / Plasma Pistol overheat vent animation (`first-person overheating`).
    pub fn on_overheat(&mut self, weapon: WeaponKind) {
        if self.unarmed {
            return;
        }
        self.visual_weapon = weapon;
        self.pending_weapon = None;
        self.enter(FpAnimState::Overheating);
    }

    /// Plasma Rifle / Plasma Pistol overheat recovery (`first-person o-h-exit`).
    pub fn on_overheat_exit(&mut self, weapon: WeaponKind) {
        if self.unarmed {
            return;
        }
        if matches!(
            self.state,
            FpAnimState::Overheating | FpAnimState::Overheated | FpAnimState::FireCharged
        ) {
            self.visual_weapon = weapon;
            self.enter(FpAnimState::OverheatExit);
        }
    }

    /// Plasma Pistol overcharge hold (`first-person overcharged`, 20f loop).
    pub fn on_overcharge_state(&mut self, weapon: WeaponKind, charging: bool) {
        if self.unarmed || self.carrying_flag || self.carrying_ball {
            return;
        }
        if charging {
            if matches!(
                self.state,
                FpAnimState::Idle | FpAnimState::Moving | FpAnimState::Firing | FpAnimState::Posing
            ) {
                self.visual_weapon = weapon;
                self.enter(FpAnimState::Overcharged);
            }
        } else if self.state == FpAnimState::Overcharged {
            self.visual_weapon = weapon;
            self.enter(FpAnimState::Idle);
        }
    }

    pub fn on_reload(&mut self, weapon: WeaponKind, was_empty: bool) {
        if self.unarmed {
            return;
        }
        self.visual_weapon = weapon;
        self.pending_weapon = None;
        if weapon == WeaponKind::Shotgun {
            self.enter(FpAnimState::ReloadEnter);
        } else {
            self.enter(if was_empty {
                FpAnimState::ReloadEmpty
            } else {
                FpAnimState::ReloadFull
            });
        }
    }

    pub fn on_shotgun_shell(&mut self) {
        if self.unarmed {
            return;
        }
        self.visual_weapon = WeaponKind::Shotgun;
        self.pending_weapon = None;
        self.enter(FpAnimState::ReloadLoop);
    }

    pub fn on_shotgun_exit(&mut self, was_empty: bool) {
        if self.unarmed {
            return;
        }
        self.visual_weapon = WeaponKind::Shotgun;
        self.pending_weapon = None;
        self.enter(if was_empty {
            FpAnimState::ReloadExitEmpty
        } else {
            FpAnimState::ReloadExitFull
        });
    }

    /// Authentic Halo CE melee (`bloodgulch.map` `fp.antr` `first-person melee`, 30 Hz):
    /// plays the full `fp.antr` clip (`33f..=52f`), while `bipeds.c:4378` unlocks the next
    /// melee/fire at 75% (`melee_cooldown = frames - (frames >> 2)`), cleanly interrupting
    /// the remaining 25% recovery tail via `on_melee`/`on_fire` if the player acts early.
    pub fn on_melee(&mut self, weapon: WeaponKind) {
        if self.unarmed {
            return;
        }
        self.carrying_flag = false;
        self.carrying_ball = false;
        self.visual_weapon = weapon;
        self.pending_weapon = None;
        self.enter(FpAnimState::Melee);
    }

    pub fn on_throw_grenade(&mut self, weapon: WeaponKind) {
        if self.unarmed {
            return;
        }
        self.visual_weapon = weapon;
        self.enter(FpAnimState::ThrowGrenade);
    }

    pub fn on_weapon_swap(&mut self, old_weapon: WeaponKind, new_weapon: WeaponKind) {
        if self.unarmed {
            self.visual_weapon = new_weapon;
            return;
        }
        if old_weapon == new_weapon {
            self.visual_weapon = new_weapon;
            self.enter(FpAnimState::Ready);
            return;
        }
        self.visual_weapon = old_weapon;
        self.pending_weapon = Some(new_weapon);
        self.enter(FpAnimState::PutAway);
    }

    /// Step OpenCE `first_person_weapons_update` by 1 tick (30 Hz). NEVER touches global RNG!
    pub fn step(&mut self, current_weapon: WeaponKind, is_moving: bool) {
        if self.unarmed {
            self.state = FpAnimState::Unarmed;
            return;
        }

        // Handle non-looping action states first
        match self.state {
            FpAnimState::PutAway => {
                self.state_ticks += 1;
                if self.state_ticks >= self.state_duration {
                    self.visual_weapon = self.pending_weapon.take().unwrap_or(current_weapon);
                    self.enter(FpAnimState::Ready);
                }
                return;
            }
            FpAnimState::FireCharged => {
                self.state_ticks += 1;
                if self.state_ticks >= self.state_duration {
                    self.visual_weapon = current_weapon;
                    self.enter(FpAnimState::Overheating);
                }
                return;
            }
            FpAnimState::Overheating => {
                self.state_ticks += 1;
                if self.state_ticks >= self.state_duration {
                    self.visual_weapon = current_weapon;
                    self.enter(FpAnimState::Overheated);
                }
                return;
            }
            FpAnimState::Overheated | FpAnimState::Overcharged => {
                self.visual_weapon = current_weapon;
                self.state_ticks = self.state_ticks.wrapping_add(1);
                return;
            }
            FpAnimState::Ready
            | FpAnimState::Firing
            | FpAnimState::ReloadFull
            | FpAnimState::ReloadEmpty
            | FpAnimState::ReloadEnter
            | FpAnimState::ReloadLoop
            | FpAnimState::ReloadExitFull
            | FpAnimState::ReloadExitEmpty
            | FpAnimState::OverheatExit
            | FpAnimState::Melee
            | FpAnimState::ThrowGrenade => {
                self.state_ticks += 1;
                if self.state_ticks >= self.state_duration {
                    self.visual_weapon = current_weapon;
                    self.enter(if is_moving {
                        FpAnimState::Moving
                    } else {
                        FpAnimState::Idle
                    });
                }
                return;
            }
            FpAnimState::Posing => {
                if is_moving {
                    self.enter(FpAnimState::Moving);
                    return;
                }
                self.state_ticks += 1;
                if self.state_ticks >= self.state_duration {
                    self.enter(FpAnimState::Idle);
                }
                return;
            }
            FpAnimState::Idle | FpAnimState::Moving | FpAnimState::Unarmed => {}
        }

        self.visual_weapon = current_weapon;
        if is_moving {
            if self.state != FpAnimState::Moving {
                self.state = FpAnimState::Moving;
                self.state_ticks = 0;
            }
            self.move_ticks = self.move_ticks.wrapping_add(1);
            self.state_ticks = self.move_ticks;
            self.idle_ticks = 0;
        } else {
            if self.state != FpAnimState::Idle {
                self.state = FpAnimState::Idle;
                self.state_ticks = 0;
            }
            self.state_ticks = self.state_ticks.wrapping_add(1);
            self.idle_ticks = self.idle_ticks.saturating_add(1);
            // Play Bungie's `posing` idle fidget after ~7 seconds of standing completely still
            if self.idle_ticks >= 210 {
                self.enter(FpAnimState::Posing);
            }
        }
    }

    /// Normalized clip progress `0.0..=1.0` for non-looping clips, or looping tick counter.
    pub fn clip_tick_f32(&self) -> f32 {
        self.state_ticks as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plasma_rifle_overheat_vent_lifecycle() {
        let mut fp = FpWeaponController::new(WeaponKind::PlasmaRifle);
        fp.on_overheat(WeaponKind::PlasmaRifle);
        assert_eq!(fp.state, FpAnimState::Overheating);
        assert_eq!(fp.active_clip_kind(), FpClipKind::ReloadFull);
        for _ in 0..58 {
            fp.step(WeaponKind::PlasmaRifle, false);
        }
        assert_eq!(fp.state, FpAnimState::Overheated);
        assert_eq!(fp.active_clip_kind(), FpClipKind::Overheated);
        fp.on_overheat_exit(WeaponKind::PlasmaRifle);
        assert_eq!(fp.state, FpAnimState::OverheatExit);
        assert_eq!(fp.active_clip_kind(), FpClipKind::OverheatExit);
        for _ in 0..35 {
            fp.step(WeaponKind::PlasmaRifle, false);
        }
        assert_eq!(fp.state, FpAnimState::Idle);
    }

    #[test]
    fn plasma_pistol_overcharge_and_emp_fire2_lifecycle() {
        let mut fp = FpWeaponController::new(WeaponKind::PlasmaPistol);
        for _ in 0..14 {
            fp.step(WeaponKind::PlasmaPistol, false);
        }
        assert_eq!(fp.state, FpAnimState::Idle);
        fp.on_overcharge_state(WeaponKind::PlasmaPistol, true);
        assert_eq!(fp.state, FpAnimState::Overcharged);
        assert_eq!(fp.active_clip_kind(), FpClipKind::Overcharged);
        fp.on_fire_charged(WeaponKind::PlasmaPistol);
        assert_eq!(fp.state, FpAnimState::FireCharged);
        assert_eq!(fp.active_clip_kind(), FpClipKind::FireCharged);
        for _ in 0..24 {
            fp.step(WeaponKind::PlasmaPistol, false);
        }
        assert_eq!(fp.state, FpAnimState::Overheating);
        fp.on_overheat_exit(WeaponKind::PlasmaPistol);
        assert_eq!(fp.state, FpAnimState::OverheatExit);
    }

    #[test]
    fn melee_and_unarmed_clear_carrying_ball_and_flag() {
        let mut fp = FpWeaponController::new(WeaponKind::AssaultRifle);
        fp.on_ball_pickup();
        assert!(fp.carrying_ball);
        fp.on_melee(WeaponKind::AssaultRifle);
        assert!(!fp.carrying_ball);
        assert!(!fp.carrying_flag);
        fp.on_ball_pickup();
        fp.set_unarmed(true, WeaponKind::AssaultRifle);
        assert!(!fp.carrying_ball);
        assert!(!fp.carrying_flag);
    }
}
