//! `no_std` Halo CE simulation crate (ZERO `alloc` crate — fixed-size pools only!).
//! Builds identically for both PC (host tests & parity runs) and `mipsel-sony-psp`.
#![no_std]

pub mod ai;
pub mod audio;
pub mod checkpoint;
pub mod collision;
pub mod controls;
pub mod firefight;
pub mod fp_weapon;
pub mod groups;
pub mod hs_vm;
mod impacts;
pub mod motion;
use halo_net::play::effects::{Effects, Kind as ImpactKind};
pub mod multiplayer;
pub mod objective;
pub mod props;
pub mod script;
pub mod vehicle;

use ai::{AiState, SoundEvent, MAX_SOUND_EVENTS, TEAM_COVENANT, TEAM_HUMAN};
use collision::{check_wall_segment, raycast_obb, raycast_world, resolve_capsule_vs_obb, sweep_and_resolve_biped_world, CollisionWorld, RayHit};
#[cfg(test)]
use collision::resolve_biped_collision_world;
use controls::{BindingTable, ControlValues};
use script::ScriptVm;
use vehicle::{Vehicle, MAX_VEHICLES};
use pack_format::{InputTick, PackCollisionTri};
use psp_math::sqrtf_approx;

pub const TICK_HZ: f32 = 30.0;
pub const DT: f32 = 1.0 / TICK_HZ;

/// Exact Bungie Blam! LCG constants from ChupathingyCE `source/math/random_math.c:68-69`.
pub const BLAM_RANDOM_A: u32 = 1664525;
pub const BLAM_RANDOM_C: u32 = 1013904223;

#[inline]
pub fn blam_seed_random(seed: &mut u32) -> u16 {
    *seed = seed.wrapping_mul(BLAM_RANDOM_A).wrapping_add(BLAM_RANDOM_C);
    (*seed >> 16) as u16
}

#[inline]
pub fn blam_real_seed_random(seed: &mut u32) -> f32 {
    (blam_seed_random(seed) as f32) / 65535.0
}

// Fixed object pool capacities (total World size stays well under 4 MB budget — Step 2.2)
pub const MAX_BIPEDS: usize = 64;
pub const MAX_PROJECTILES: usize = 128;
pub const MAX_PARTICLES: usize = 256; // PLAN.md particle budget
pub const MAX_VISUAL_BOLTS: usize = 24;
pub const MAX_DECALS: usize = 32;     // PLAN.md bullet-hole decal budget (Step 3.11)

#[derive(Clone, Copy, Debug)]
pub struct VisualBolt {
    pub active: bool,
    /// `0` = Plasma Rifle electric cyan, `1` = Plasma Pistol emerald green, `2` = Overcharged EMP orb.
    pub kind: u8,
    pub ttl_ticks: u8,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
}

impl VisualBolt {
    pub const EMPTY: Self = Self {
        active: false,
        kind: 0,
        ttl_ticks: 0,
        pos: [0.0; 3],
        vel: [0.0; 3],
    };
}
pub const MAX_BLOOD_DECALS: usize = 48; // Ground blood & scorch stains (fade out cleanly over time)
/// Blood stain decal total lifetime at 30 Hz (20.0s) before disappearing cleanly.
pub const BLOOD_DECAL_LIFETIME_TICKS: u32 = 600;
/// Final smooth alpha fade-out window for blood & scorch decals at 30 Hz (5.0s, matching `decals.c` decay).
pub const BLOOD_DECAL_FADE_TICKS: u32 = 150;
/// Explosion scorch crater lifetime at 30 Hz (30.0s) before fading out cleanly.
pub const SCORCH_DECAL_LIFETIME_TICKS: u32 = 900;
pub const DECAL_BULLET: u8 = 0;
pub const DECAL_BLOOD_RED: u8 = 1;
pub const DECAL_BLOOD_ALIEN: u8 = 2;
pub const DECAL_SCORCH: u8 = 3;
pub const DECAL_PLASMA_BURN: u8 = 4;
pub const DECAL_BLOOD_FLOOD: u8 = 5;

// Halo CE biped dimensions in Halo world units (1 wu = 3.048 m)
pub const PLAYER_RADIUS: f32 = 0.24;
pub const PLAYER_HEIGHT_STAND: f32 = 0.70;
pub const PLAYER_HEIGHT_CROUCH: f32 = 0.48;
pub const PLAYER_EYE_STAND: f32 = 0.62;
pub const PLAYER_EYE_CROUCH: f32 = 0.38;
pub const PLAYER_WALK_SPEED: f32 = 2.25;
pub const PLAYER_CROUCH_SPEED: f32 = 1.15;
pub const PLAYER_JUMP_VEL: f32 = 3.65;
pub const GRAVITY: f32 = -8.8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolFull;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeaponKind {
    AssaultRifle = 0,
    Pistol = 1,
    PlasmaRifle = 2,
    PlasmaPistol = 3,
    SniperRifle = 4,
    Needler = 5,
    RocketLauncher = 6,
    Shotgun = 7,
}

impl WeaponKind {
    pub const fn fp_id(self) -> u8 {
        self as u8
    }
}

#[derive(Clone, Copy, Debug)]
pub struct WeaponSpec {
    pub kind: WeaponKind,
    pub mag_size: u16,
    pub fire_cooldown_ticks: u8,
    pub reload_ticks: u8,
    pub damage: f32,
    /// Hard maximum firing / projectile reach in Halo world units (retail `.proj` `maximum_range`).
    pub range_wu: f32,
    /// Unscoped retail Halo CE `.weap` `autoaim_distance` (`0x3E8`).
    /// Per Bungie `game/aim_assist.c:142-193` & `interface/hud_weapon.c:779`:
    /// - Red Reticle Range (RRR, `autoaim_level == 1.0`) = `0.5 * autoaim_range_wu * zoom_mag`
    /// - Outer magnetism attenuation cutoff (`autoaim_level -> 0.0`) = `autoaim_range_wu * zoom_mag`
    pub autoaim_range_wu: f32,
    /// Original Halo weapon tag aim-assist cone half-angle (radians).
    pub tag_aim_assist_rad: f32,
    /// Raised PSP single-stick aim-assist cone half-angle (radians, Step 2.9).
    pub psp_aim_assist_rad: f32,
    /// Whether aim-assist bends shot trajectory toward target (false for Rockets per retail `autoaim_angle = 0`).
    pub bend_magnetism: bool,
    /// Distance damage falloff start/end (wu) and minimum multiplier (retail `.proj` `air_damage_range`).
    pub falloff_start_wu: f32,
    pub falloff_end_wu: f32,
    pub falloff_min_scale: f32,
    /// Retail Halo CE `.weap.triggers[0]` projectile error cone (min..max radians) & bloom ramp/decay.
    pub spread_min_rad: f32,
    pub spread_max_rad: f32,
    pub bloom_per_shot: f32,
    pub bloom_decay_per_tick: f32,
    /// True when optical zoom eliminates spread (retail `_weapon_trigger_use_error_when_unzoomed_bit`).
    pub zero_spread_when_scoped: bool,
}

impl WeaponSpec {
    /// Optical zoom magnification for Halo CE Red Reticle & Auto-Aim scaling (`aim_assist.c:187`).
    #[inline]
    pub fn zoom_magnification(&self, zoom_level: u8) -> f32 {
        match self.kind {
            WeaponKind::SniperRifle => match zoom_level {
                2 => 10.0,
                1 => 2.0,
                _ => 1.0,
            },
            WeaponKind::Pistol | WeaponKind::RocketLauncher => {
                if zoom_level >= 1 { 2.0 } else { 1.0 }
            }
            _ => 1.0,
        }
    }

    /// Exact Halo CE Red Reticle Range (RRR): max distance where `autoaim_level == 1.0`
    /// (`hud_weapon.c:779`: `0.5 * autoaim_range_wu * zoom_mag`, clamped to `range_wu`).
    #[inline]
    pub fn red_reticle_range_wu(&self, zoom_level: u8) -> f32 {
        let mag = self.zoom_magnification(zoom_level);
        (self.autoaim_range_wu * 0.5 * mag).min(self.range_wu)
    }

    /// Outer auto-aim / magnetism cutoff (`autoaim_range_wu * zoom_mag`, clamped to `range_wu`).
    /// Between `red_reticle_range_wu` and `effective_autoaim_range_wu`, magnetism attenuates
    /// linearly `1.0 -> 0.0` while the reticle remains BLUE (Bungie `aim_assist.c:142-193`).
    #[inline]
    pub fn effective_autoaim_range_wu(&self, zoom_level: u8) -> f32 {
        let mag = self.zoom_magnification(zoom_level);
        (self.autoaim_range_wu * mag).min(self.range_wu)
    }

    /// Distance damage multiplier (`1.0` inside `falloff_start_wu`, linearly tapering to
    /// `falloff_min_scale` at `falloff_end_wu`).
    #[inline]
    pub fn distance_damage_scale(&self, dist_wu: f32) -> f32 {
        if self.falloff_end_wu <= self.falloff_start_wu || self.falloff_min_scale >= 1.0 {
            return 1.0;
        }
        if dist_wu <= self.falloff_start_wu {
            return 1.0;
        }
        if dist_wu >= self.falloff_end_wu {
            return self.falloff_min_scale;
        }
        let t = (dist_wu - self.falloff_start_wu) / (self.falloff_end_wu - self.falloff_start_wu);
        1.0 + t * (self.falloff_min_scale - 1.0)
    }
}

/// Retail Halo CE MA5B Assault Rifle (`bloodgulch.map`):
/// `autoaim_range = 25.0 wu` -> RRR `12.5 wu`, magnetism ends `25.0 wu`, `.proj maximum_range = 40.0 wu`,
/// sustained bloom `2.0°..6.5°`, falloff past `15.0 wu` down to `45%` at `40.0 wu`.
pub const WEAPON_AR: WeaponSpec = WeaponSpec {
    kind: WeaponKind::AssaultRifle,
    mag_size: 60,
    fire_cooldown_ticks: 2, // 15 rounds/sec at 30 Hz
    reload_ticks: 87,
    damage: 10.0,           // Exact retail `bloodgulch.map` `assault rifle\bullet.jpt!` = 10.0 (1.0x shield / 1.0x armor)
    range_wu: 22.0,            // Close-to-mid CQC rifle cutoff (~67 m; cannot snipe across canyons!)
    autoaim_range_wu: 15.0,    // RRR = 7.5 wu (~23 m close-quarters), fades to 0 by 15.0 wu
    tag_aim_assist_rad: 0.044, // ~2.5 deg
    psp_aim_assist_rad: 0.068, // ~3.9 deg PSP assist (tightened from 5.4 deg)
    bend_magnetism: true,
    falloff_start_wu: 7.5,
    falloff_end_wu: 22.0,
    falloff_min_scale: 0.25,   // Steep distance dropoff past close-mid range
    spread_min_rad: 0.0419,    // 2.4 deg minimum spray cone
    spread_max_rad: 0.1309,    // 7.5 deg full-auto spray cone
    bloom_per_shot: 0.26,      // Rapid ramp to wide Halo CE spray
    bloom_decay_per_tick: 0.10,
    zero_spread_when_scoped: false,
};

/// Exact retail Xbox Halo CE M6D Pistol (`bloodgulch.map` `pistol.weap` + `bullet.proj` + OpenCE `projectiles.c:1544`):
/// - `.proj maximum_range` (`+0x1c8`) = `40.0 wu` (~122 m — full Battle Creek end-to-end & Blood Gulch base-to-mid-canyon!)
/// - `.weap autoaim_range` (`+0x3e8`) = `30.0 wu` -> RRR `15.0 wu` hip / `30.0 wu` @ 2x scope; outer magnetism `30.0 wu` hip / `40.0 wu` @ 2x!
/// - `.proj initial_velocity == final_velocity == 10.0 wu/tick` -> `damage_scale = 1.0` (NO distance damage falloff inside `40.0 wu`!)
/// - `.weap trigger0` error: pinpoint `0.20°` (`0.0035 rad`) tap-fire blooming to `2.00°` (`0.0349 rad`) full-auto.
pub const WEAPON_PISTOL: WeaponSpec = WeaponSpec {
    kind: WeaponKind::Pistol,
    mag_size: 12,
    fire_cooldown_ticks: 8, // ~3.5-3.75 rounds/sec (retail 3.5/s)
    reload_ticks: 65,
    damage: 25.0,
    range_wu: 40.0,            // Exact retail `weapons\pistol\bullet.proj +0x1c8 = 40.0 wu` (~122 m)
    autoaim_range_wu: 30.0,    // Exact retail `weapons\pistol\pistol.weap +0x3e8 = 30.0 wu` -> RRR 15.0 wu hip / 30.0 wu @ 2x
    tag_aim_assist_rad: 0.026, // ~1.5 deg hip (~0.75 deg @ 2x)
    psp_aim_assist_rad: 0.048, // ~2.75 deg hip (~1.38 deg @ 2x)
    bend_magnetism: true,
    falloff_start_wu: 40.0,
    falloff_end_wu: 40.0,
    falloff_min_scale: 1.0,    // Exact retail `OpenCE projectiles.c:1544`: 100% full 3-shot damage out to 40.0 wu!
    spread_min_rad: 0.0035,    // Exact retail `0.20 deg` pinpoint tap accuracy
    spread_max_rad: 0.0349,    // Exact retail `2.00 deg` full-auto bloom
    bloom_per_shot: 0.50,
    bloom_decay_per_tick: 0.08,
    zero_spread_when_scoped: false,
};

/// Retail Halo CE Plasma Rifle (`bloodgulch.map`):
/// `autoaim_range = 25.0 wu` -> RRR `12.5 wu`, `.proj air_damage_range = 20.0..50.0 wu`,
/// spread `0.5°..5.0°`.
pub const WEAPON_PLASMA_RIFLE: WeaponSpec = WeaponSpec {
    kind: WeaponKind::PlasmaRifle,
    mag_size: 100,
    fire_cooldown_ticks: 4,
    reload_ticks: 58,
    damage: 13.0, // Exact retail `bloodgulch.map` `plasma rifle\bolt.jpt!` = 12..14 (2.0x shield = 26.0, 0.5x armor + 0.15s stun!)
    range_wu: 50.0,
    autoaim_range_wu: 25.0,
    tag_aim_assist_rad: 0.044, // ~2.5 deg (0.5 * 5.0 deg retail)
    psp_aim_assist_rad: 0.085,
    bend_magnetism: true,
    falloff_start_wu: 20.0,
    falloff_end_wu: 50.0,
    falloff_min_scale: 0.45,
    spread_min_rad: 0.0087,    // 0.50 deg
    spread_max_rad: 0.0873,    // 5.00 deg
    bloom_per_shot: 0.25,
    bloom_decay_per_tick: 0.07,
    zero_spread_when_scoped: false,
};

/// Retail Halo CE Plasma Pistol (`bloodgulch.map`):
/// `autoaim_range = 20.0 wu` -> RRR `10.0 wu`, `.proj maximum_range = 50.0 wu` (charged `40.0 wu`),
/// `.proj air_damage_range = 20.0..50.0 wu`.
pub const WEAPON_PLASMA_PISTOL: WeaponSpec = WeaponSpec {
    kind: WeaponKind::PlasmaPistol,
    mag_size: 100,
    fire_cooldown_ticks: 6,
    reload_ticks: 34,
    damage: 18.0, // Exact retail `bloodgulch.map` `plasma pistol\bolt.jpt!` = 16..20 (0.6x shield/armor = 10.8 + 0.15s stun!)
    range_wu: 50.0,
    autoaim_range_wu: 20.0,
    tag_aim_assist_rad: 0.044, // ~2.5 deg (0.5 * 5.0 deg retail)
    psp_aim_assist_rad: 0.085,
    bend_magnetism: true,
    falloff_start_wu: 20.0,
    falloff_end_wu: 50.0,
    falloff_min_scale: 0.45,
    spread_min_rad: 0.0087,    // 0.50 deg
    spread_max_rad: 0.0349,    // 2.00 deg
    bloom_per_shot: 0.30,
    bloom_decay_per_tick: 0.08,
    zero_spread_when_scoped: false,
};

/// Retail Halo CE SRS99C-S2 AM Sniper Rifle (`bloodgulch.map`):
/// `autoaim_range = 35.0 wu` -> RRR `17.5 wu` hip / `35.0 wu` @ 2x / `175.0 wu` @ 10x,
/// full cross-map `220.0 wu` reach, zero damage falloff, `0.50°` hip spread / `0.00°` scoped!
pub const WEAPON_SNIPER: WeaponSpec = WeaponSpec {
    kind: WeaponKind::SniperRifle,
    mag_size: 4,
    fire_cooldown_ticks: 16, // ~0.53s semi-auto cadence at 30 Hz
    reload_ticks: 72,
    damage: 101.0,           // Exact retail `bloodgulch.map` `sniper bullet.jpt!` = 101.0 (strips 75 shield + 26 HP bleed; headshot = instant kill!)
    range_wu: 220.0,         // Cross-canyon Blood Gulch hitscan reach
    autoaim_range_wu: 35.0,
    tag_aim_assist_rad: 0.010,
    psp_aim_assist_rad: 0.015, // Tight RRR indicator only (~0.86 deg hip, ~0.26 deg @ 2x, ~0.13 deg @ 10x)
    bend_magnetism: false,     // ZERO auto-aim bullet bending! Must actually aim on body/helmet!
    falloff_start_wu: 0.0,
    falloff_end_wu: 0.0,
    falloff_min_scale: 1.0,
    spread_min_rad: 0.0055,    // ~0.31 deg hip-fire error (0.0 deg when scoped!)
    spread_max_rad: 0.0055,
    bloom_per_shot: 0.0,
    bloom_decay_per_tick: 0.15,
    zero_spread_when_scoped: true,
};

/// Authentic Halo CE Covenant Needler (`weapons\needler\needler`):
/// 20-crystal magazine, accelerating fire rate (5->4->3 ticks), homing pink crystal projectiles,
/// retail `autoaim_range = 25.0 wu` (RRR `12.5 wu`) capped by `.proj maximum_range = 20.0 wu`!
pub const WEAPON_NEEDLER: WeaponSpec = WeaponSpec {
    kind: WeaponKind::Needler,
    mag_size: 20,
    fire_cooldown_ticks: 4,
    reload_ticks: 54,
    damage: 5.0,
    range_wu: 20.0,
    autoaim_range_wu: 25.0,
    tag_aim_assist_rad: 0.052, // ~3.0 deg (0.5 * 6.0 deg retail)
    psp_aim_assist_rad: 0.105,
    bend_magnetism: true,
    falloff_start_wu: 0.0,
    falloff_end_wu: 0.0,
    falloff_min_scale: 1.0,
    spread_min_rad: 0.0349,    // 2.00 deg
    spread_max_rad: 0.0698,    // 4.00 deg
    bloom_per_shot: 0.22,
    bloom_decay_per_tick: 0.08,
    zero_spread_when_scoped: false,
};

/// Authentic Halo CE M41 SSR MAV/AW SPNKr Rocket Launcher (`weapons\rocket launcher\rocket launcher`):
/// 2-rocket twin-tube magazine (8 reserve max), 2x optical scope zoom, 12.0 wu/s rocket projectile,
/// retail `autoaim_range = 35.0 wu` (RRR `17.5 wu` hip / `35.0 wu` @ 2x), `.proj maximum_range = 128.0 wu`,
/// and zero trajectory bending (`bend_magnetism: false`, retail `autoaim_angle = 0.0°`).
pub const WEAPON_ROCKET: WeaponSpec = WeaponSpec {
    kind: WeaponKind::RocketLauncher,
    mag_size: 2,
    fire_cooldown_ticks: 28,
    reload_ticks: 111,
    damage: 250.0,
    range_wu: 128.0,
    autoaim_range_wu: 35.0,
    tag_aim_assist_rad: 0.035,
    psp_aim_assist_rad: 0.062,
    bend_magnetism: false,
    falloff_start_wu: 0.0,
    falloff_end_wu: 0.0,
    falloff_min_scale: 1.0,
    spread_min_rad: 0.0,
    spread_max_rad: 0.0,
    bloom_per_shot: 0.0,
    bloom_decay_per_tick: 0.10,
    zero_spread_when_scoped: true,
};

/// Authentic Halo CE M90 Close Assault Weapon System (Shotgun):
/// 12-shell internal tube (60 reserve max), 1.0s pump cooldown, 15-pellet `10°` spread cone (`0.1745 rad`),
/// 1-shot kill within `~4–5 m` (`14.0 * 15 = 210`), 2–3 shots at `5–10 m`, 3–7+ shots at `15–25 m`.
pub const WEAPON_SHOTGUN: WeaponSpec = WeaponSpec {
    kind: WeaponKind::Shotgun,
    mag_size: 12,
    fire_cooldown_ticks: 30,
    reload_ticks: 45,
    damage: 14.0,
    range_wu: 10.5,
    autoaim_range_wu: 7.0,
    tag_aim_assist_rad: 0.055,
    psp_aim_assist_rad: 0.095,
    bend_magnetism: true,
    falloff_start_wu: 1.35,
    falloff_end_wu: 5.5,
    falloff_min_scale: 0.32,
    spread_min_rad: 0.1745,
    spread_max_rad: 0.195,
    bloom_per_shot: 0.25,
    bloom_decay_per_tick: 0.05,
    zero_spread_when_scoped: false,
};

#[derive(Clone, Copy, Debug)]
pub struct WeaponSlot {
    pub kind: WeaponKind,
    pub mag_ammo: u16,
    pub reserve_ammo: u16,
}

/// Retail Halo CE (`weapons\flag\fp\fp.antr` `first-person melee` = 40f, `bipeds.c:4378`
/// `player_melee_ticks = frame_count - (frame_count >> 2) = 30` ticks = 1.00s).
pub const FLAG_MELEE_COOLDOWN_TICKS: u8 = 30;
/// Retail Halo CE (`weapons\flag\fp\fp.antr` `anim[1]` `key_frame_index = 6`, 0.20s into swing):
/// `bipeds.c:4386` fires `unit_cause_player_melee_damage` at frame 6 as the flagpole whips across screen.
pub const FLAG_MELEE_HIT_DELAY_TICKS: u8 = 6;
/// Retail Halo CE (`weapons\flag\melee.jpt!`: `min = lo = hi = 80.0`, `cyborg = 1.0`, `cyborg_shield = 1.0`):
/// 1st front hit breaks full 75 shield + 5 HP (70 HP left), 2nd front hit kills; backsmack is 1-hit lethal.
pub const FLAG_MELEE_DAMAGE: f32 = 80.0;

/// Retail Xbox Halo CE (`bloodgulch.map` `fp.antr` `first-person melee`, `bipeds.c:4365-4380`):
/// `player_melee_ticks = frame_count - (frame_count >> 2)` ticks at 30 Hz.
pub const fn weapon_melee_cooldown_ticks(w: WeaponKind) -> u8 {
    match w {
        WeaponKind::PlasmaPistol => 25,   // 33f - 8 = 25 ticks (0.83s)
        WeaponKind::PlasmaRifle => 27,    // 36f - 9 = 27 ticks (0.90s)
        WeaponKind::SniperRifle => 27,    // 36f - 9 = 27 ticks (0.90s)
        WeaponKind::Shotgun => 27,        // 36f - 9 = 27 ticks (0.90s)
        WeaponKind::AssaultRifle => 28,   // 37f - 9 = 28 ticks (0.93s)
        WeaponKind::Pistol => 34,         // 45f - 11 = 34 ticks (1.13s)
        WeaponKind::Needler => 36,        // 48f - 12 = 36 ticks (1.20s)
        WeaponKind::RocketLauncher => 39, // 52f - 13 = 39 ticks (1.30s)
    }
}

/// Retail Xbox Halo CE (`bloodgulch.map` `fp.antr` `first-person melee` `key_frame_index`,
/// `bipeds.c:4370-4387`): ticks after swing start until `unit_cause_player_melee_damage` fires.
pub const fn weapon_melee_hit_delay_ticks(w: WeaponKind) -> u8 {
    match w {
        WeaponKind::AssaultRifle => 3,
        WeaponKind::PlasmaPistol
        | WeaponKind::Shotgun
        | WeaponKind::Pistol
        | WeaponKind::RocketLauncher => 4,
        WeaponKind::PlasmaRifle | WeaponKind::SniperRifle | WeaponKind::Needler => 6,
    }
}

/// True when `melee_cooldown` lies in the active melee strike/snapshot-delivery window
/// (from swing start through 7 ticks after the weapon's retail hit keyframe).
pub const fn is_in_melee_hit_window(w: WeaponKind, carrying_flag: bool, melee_cooldown: u8) -> bool {
    let total = if carrying_flag {
        FLAG_MELEE_COOLDOWN_TICKS
    } else {
        weapon_melee_cooldown_ticks(w)
    };
    let delay = if carrying_flag {
        FLAG_MELEE_HIT_DELAY_TICKS
    } else {
        weapon_melee_hit_delay_ticks(w)
    };
    let hit_cd = total.saturating_sub(delay);
    melee_cooldown >= hit_cd.saturating_sub(7)
}

#[derive(Clone, Copy, Debug)]
pub struct Biped {
    pub active: bool,
    pub sleeping: bool,
    pub is_player: bool,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    pub crouching: bool,
    pub team: u8,
    pub health: f32,
    pub max_health: f32,
    pub shield: f32,
    pub max_shield: f32,
    pub shield_delay_ticks: u16,
    pub hit_flash_ticks: u8,
    /// OpenCE `damage.c`: ticks remaining of crackling shield-pop electric arcs (`_object_shield_depleted_bit`).
    pub shield_depleted_ticks: u8,
    /// Jackal / biped shield-break or flank stagger timer (`> 0` exposes Jackal body behind gauntlet shield!).
    pub flinch_ticks: u8,
    /// Embedded Needler crystals (`>= 7` triggers Halo CE Pink Supercombine explosion!).
    pub stuck_needles: u8,
    pub needle_fuse_ticks: u8,
    pub needle_owner: u16,
    /// Sustained Needler fire counter for authentic Halo CE 5 -> 4 -> 3 tick fire-rate ramp.
    pub needler_ramp: u8,
    /// Authentic Halo CE weapon trigger error bloom (`0.0..=1.0`, `weapons.c:3507`), interpolated
    /// between `spread_min_rad` and `spread_max_rad` on sustained fire and decaying on release.
    pub weapon_bloom: f32,
    pub grenades: u8,
    pub active_weapon: u8, // 0 or 1
    pub weapons: [WeaponSlot; 2],
    pub fire_cooldown: u8,
    pub reload_timer: u8,
    /// Shotgun shell-by-shell reload phase: `0=None`, `1=Enter(15f)`, `2=Loop(12f/shell)`,
    /// `3=ExitFull(24f)`, `4=ExitEmpty(42f)`.
    pub shotgun_reload_stage: u8,
    pub shotgun_reload_was_empty: bool,
    pub melee_cooldown: u8,
    /// Pending melee hit countdown (ticks until retail `fp.antr` `key_frame_index` damage evaluation).
    pub melee_hit_delay: u8,
    /// Whether the pending `melee_hit_delay` swing was initiated while carrying a CTF flag.
    pub melee_hit_is_flag: bool,
    pub scoped: bool,
    /// Multi-stage Halo CE scope zoom: `0 = 1x`, `1 = 2x` (Pistol/Sniper), `2 = 10x` (Sniper Rifle).
    pub zoom_level: u8,
    pub flashlight: bool,
    /// ModelId for rendering (`3 = Elite`, `4 = Grunt`, `5 = Marine`).
    pub model_id: u8,
    /// Animation cycle timer (radians) for idle/walk/fire blending (Steps 3.5-3.6).
    pub anim_phase: f32,
    pub anim_clip: u8,
    pub fire_anim_ticks: u8,
    pub swap_anim_ticks: u8,
    pub throw_anim_ticks: u8,
    pub death_ticks: u16,
    /// Fixed waypoint patrol path (Step 3.7): walks between `patrol_a` and `patrol_b` when `has_patrol`.
    pub has_patrol: bool,
    pub patrol_to_b: bool,
    pub patrol_a: [f32; 3],
    pub patrol_b: [f32; 3],
    pub encounter_idx: i16,
    pub squad_idx: i16,
    pub invulnerable: bool,
    pub braindead: bool,
    pub berserk: bool,
    pub retreating: bool,
    pub playfight: bool,
    pub follow_player: bool,
    pub cmd_list_idx: i16,
    pub cmd_step: u16,
    pub cmd_wait_ticks: u16,
    /// OpenCE `ai_command_list_status`: `0=none, 1=finished, 2=waiting_for_stimulus, 3=running`
    pub cmd_status: u8,
    pub cmd_told_to_advance: bool,
    pub cmd_radius: f32,
    pub on_ladder: bool,
    pub plasma_heat: f32,
    pub plasma_overheated: bool,
    pub plasma_charge: f32,
    pub was_firing_plasma: bool,
    /// Sub-unit battery fraction for Plasma Pistol uncharged shots (0..5 -> 1 battery per 5 shots = 500 shots).
    pub plasma_pistol_frac: u8,
    pub recent_damage_ticks: u16,
    /// Named scripted vehicle (e.g. `lz_cship`) or Firefight Spirit bay (`0x7000..=0x7005`) this AI biped is currently riding inside (`-1` if on foot).
    pub riding_obj_name_idx: i16,
    /// Brief fall-damage grace timer (ticks) after leaping out of a hovering Covenant Spirit troop bay.
    pub dropship_safe_fall_ticks: u8,
    /// Plasma grenade inventory (`0..=4`) and active grenade type (`0 = Frag`, `1 = Plasma`).
    pub plasma_grenades: u8,
    pub selected_grenade: u8,
    pub grenade_cd: u8,
    /// Multiplayer scoreboard counters & bot name index (`pack_format::campaign::MP_BOT_NAMES`).
    pub kills: u16,
    pub deaths: u16,
    pub name_id: u8,
    /// Per-biped armor color index (`0..8`, used for MP team/FFA colors).
    pub armor_color: u8,
    /// Per-biped Spartan helmet index (`0` = Stock Halo CE Mark V, `1..=7` = custom).
    pub helmet: u8,
    /// Per-biped Spartan visor tint (`0` = Gold, `1..=5` = Silver/Cyan/Crimson/Emerald/Cobalt).
    pub visor_color: u8,
    pub armor_parts: pack_format::campaign::Armor,
    /// Flags describing the most recent incoming hit on this biped (`halo_net::play::KILL_FLAG_*`).
    pub last_hit_flags: u8,
    /// Flags describing the most recent kill scored by this biped (`halo_net::play::KILL_FLAG_*`).
    pub last_kill_flags: u8,
    /// Per-match combat telemetry for Career Stats and post-match MVP Accolades.
    pub current_spree: u16,
    pub best_spree: u16,
    pub headshot_kills: u16,
    pub grenade_kills: u16,
    pub melee_kills: u16,
    pub splatter_kills: u16,
    pub weapon_kills: [u16; 8],
    /// Authentic Halo CE 1.5s (`45`-tick) Overshield charge-up shimmer & bar-sweep timer.
    pub overshield_charge_ticks: u8,
    /// Authentic Halo CE 45s (`1350`-tick) Active Camouflage invisibility timer (clears on death, suppresses enemy aim assist).
    pub active_camo_ticks: u16,
    /// True while launched airborne by a grenade/rocket/explosive kill (`stand airborne-dead` arms-flailing flight).
    pub death_flying: bool,
    /// True after the single Halo CE ground-slam skip bounce so landed corpses settle permanently static.
    pub death_bounced: bool,
    /// OpenCE `player->teleporter_index`: `0` = unlocked, `1..=4` = locked on `teleporters[val - 1]` until stepping > 1.35 wu away.
    pub teleporter_lock: u8,
    /// Retail Halo CE Plasma Rifle / Plasma Pistol hit stun timer (`body_stun_ticks`, ~5 ticks = 0.16s).
    /// Slows movement speed to 62% while under sustained plasma fire (`units.c:5586` & `bipeds.c` `movement_penalty`).
    pub stun_ticks: u8,
    /// True once the player has tucked their legs upward (`+0.22 wu`) during the current jump (authentic Halo CE crouch-jump,
    /// cleared on ground touchdown so mid-air crouch spamming can never double-jump!).
    pub air_crouch_tucked: bool,
}

impl Biped {
    pub const EMPTY: Self = Self {
        active: false,
        sleeping: true,
        is_player: false,
        pos: [0.0; 3],
        vel: [0.0; 3],
        yaw: 0.0,
        pitch: 0.0,
        on_ground: false,
        crouching: false,
        team: TEAM_COVENANT,
        health: 75.0,
        max_health: 75.0,
        shield: 75.0,
        max_shield: 75.0,
        shield_delay_ticks: 0,
        hit_flash_ticks: 0,
        shield_depleted_ticks: 0,
        flinch_ticks: 0,
        stuck_needles: 0,
        needle_fuse_ticks: 0,
        needle_owner: 0,
        needler_ramp: 0,
        weapon_bloom: 0.0,
        grenades: 4,
        active_weapon: 0,
        weapons: [
            WeaponSlot { kind: WeaponKind::AssaultRifle, mag_ammo: 60, reserve_ammo: 600 },
            WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 120 },
        ],
        fire_cooldown: 0,
        reload_timer: 0,
        shotgun_reload_stage: 0,
        shotgun_reload_was_empty: false,
        melee_cooldown: 0,
        melee_hit_delay: 0,
        melee_hit_is_flag: false,
        scoped: false,
        zoom_level: 0,
        flashlight: false,
        model_id: 3,
        anim_phase: 0.0,
        anim_clip: 0,
        fire_anim_ticks: 0,
        swap_anim_ticks: 0,
        throw_anim_ticks: 0,
        death_ticks: 0,
        has_patrol: false,
        patrol_to_b: true,
        patrol_a: [0.0; 3],
        patrol_b: [0.0; 3],
        encounter_idx: -1,
        squad_idx: -1,
        invulnerable: false,
        braindead: false,
        berserk: false,
        retreating: false,
        playfight: false,
        follow_player: false,
        cmd_list_idx: -1,
        cmd_step: 0,
        cmd_wait_ticks: 0,
        cmd_status: 0,
        cmd_told_to_advance: false,
        cmd_radius: 0.65,
        on_ladder: false,
        plasma_heat: 0.0,
        plasma_overheated: false,
        plasma_charge: 0.0,
        was_firing_plasma: false,
        plasma_pistol_frac: 0,
        recent_damage_ticks: 0,
        riding_obj_name_idx: -1,
        dropship_safe_fall_ticks: 0,
        plasma_grenades: 0,
        selected_grenade: 0,
        grenade_cd: 0,
        kills: 0,
        deaths: 0,
        name_id: 0,
        armor_color: 0,
        helmet: 0,
        visor_color: 0,
        armor_parts: pack_format::campaign::Armor::STOCK,
        last_hit_flags: 0,
        last_kill_flags: 0,
        current_spree: 0,
        best_spree: 0,
        headshot_kills: 0,
        grenade_kills: 0,
        melee_kills: 0,
        splatter_kills: 0,
        weapon_kills: [0; 8],
        overshield_charge_ticks: 0,
        active_camo_ticks: 0,
        death_flying: false,
        death_bounced: false,
        teleporter_lock: 0,
        stun_ticks: 0,
        air_crouch_tucked: false,
    };

    fn human(spawn_pos: [f32; 3], spawn_facing: f32) -> Self {
        let mut player = Biped::EMPTY;
        player.active = true;
        player.sleeping = false;
        player.is_player = true;
        player.model_id = 14; // Spartan (human red blood & Spartan armor!)
        player.team = TEAM_HUMAN;
        player.pos = spawn_pos;
        player.yaw = spawn_facing;
        player
    }

    fn change_slot(&mut self) -> (WeaponKind, WeaponKind) {
        let old = self.weapons[self.active_weapon as usize].kind;
        self.active_weapon ^= 1;
        self.reload_timer = 0;
        self.shotgun_reload_stage = 0;
        self.shotgun_reload_was_empty = false;
        self.melee_hit_delay = 0;
        self.melee_hit_is_flag = false;
        self.weapon_bloom = 0.0;
        self.scoped = false;
        self.zoom_level = 0;
        (old, self.weapons[self.active_weapon as usize].kind)
    }

    #[inline(never)]
    fn apply_look(&mut self, cv: ControlValues, invert_pitch: bool) -> (f32, f32) {
        self.wake();

        let look_scale = match self.zoom_level { 2 => 0.011, 1 => 0.030, _ => 0.068 };
        let dyaw = cv.look_yaw * look_scale;
        let dpitch = cv.look_pitch * look_scale * 0.85 * if invert_pitch { -1.0 } else { 1.0 };
        self.yaw += dyaw;
        self.pitch = (self.pitch + dpitch).clamp(-1.38, 1.38);
        // Authentic Halo CE mid-air crouch-jump (`bipeds.c:668`): crouching while airborne tucks
        // feet upward by `PLAYER_HEIGHT_STAND - PLAYER_HEIGHT_CROUCH` (0.22 wu) ONCE per jump so
        // players can clear classic Halo CE crouch-jump ledges cleanly without double-jump exploits!
        let was_crouching = self.crouching;
        self.crouching = cv.crouch;
        if self.on_ground {
            self.air_crouch_tucked = false;
        } else if cv.crouch && !was_crouching && !self.air_crouch_tucked {
            self.pos[2] += PLAYER_HEIGHT_STAND - PLAYER_HEIGHT_CROUCH;
            self.air_crouch_tucked = true;
        }
        (dyaw, dpitch)
    }

    #[inline(never)]
    fn apply_movement(
        &mut self,
        cv: ControlValues,
        gameplay: &pack_format::prop_pack::PackGameplayGlobals,
        walk_allowed: bool,
        coyote: &mut u8,
        jump_buffer: &mut u8,
    ) -> (f32, f32) {
        let (sy, cy) = sim_sin_cos(self.yaw);
        let fwd = [cy, sy];
        let right = [sy, -cy];
        let mut max_speed = if self.crouching { gameplay.crouch_speed } else { gameplay.run_forward };
        if self.stun_ticks > 0 {
            // Retail Halo CE Plasma Rifle / Plasma Pistol stun (`units.c:5586`, `movement_penalty`)
            max_speed *= 0.62;
        }

        let mf = if walk_allowed { cv.move_forward } else { 0.0 };
        let mr = if walk_allowed { cv.move_right } else { 0.0 };
        let mut wish_x = fwd[0] * mf + right[0] * mr;
        let mut wish_y = fwd[1] * mf + right[1] * mr;
        let wish_len = sqrtf_approx(wish_x * wish_x + wish_y * wish_y);
        if wish_len > 1.0 {
            wish_x /= wish_len;
            wish_y /= wish_len;
        }

        // Crisp Halo CE ground strafe response (`0.42` ground / `0.09` air) for snappy Pistol duels
        let accel = if self.on_ground { 0.42 } else { 0.09 };
        let target_vx = wish_x * max_speed;
        let target_vy = wish_y * max_speed;
        self.vel[0] += (target_vx - self.vel[0]) * accel;
        self.vel[1] += (target_vy - self.vel[1]) * accel;

        if walk_allowed && self.on_ladder {
            // OpenCE climbable surface: push forward to ascend/descend based on look pitch, jump to detach!
            if cv.jump {
                self.vel[2] = PLAYER_JUMP_VEL * 0.85;
                self.vel[0] = -fwd[0] * 1.4;
                self.vel[1] = -fwd[1] * 1.4;
                self.on_ladder = false;
                self.on_ground = false;
            } else {
                let climb_dir = if self.pitch < -0.35 { -1.0 } else { 1.0 };
                self.vel[2] = mf * climb_dir * 2.15;
                self.vel[0] *= 0.65;
                self.vel[1] *= 0.65;
            }
        } else {
            if self.on_ground {
                *coyote = 4;
            } else {
                *coyote = coyote.saturating_sub(1);
            }
            if cv.jump {
                *jump_buffer = 4;
            } else {
                *jump_buffer = jump_buffer.saturating_sub(1);
            }
            if walk_allowed && *jump_buffer > 0 && (self.on_ground || *coyote > 0) {
                self.vel[2] = PLAYER_JUMP_VEL;
                self.on_ground = false;
                *coyote = 0;
                *jump_buffer = 0;
            }
        }
        (sy, cy)
    }

    pub fn wake(&mut self) {
        self.sleeping = false;
    }

    pub fn weapon_spec_for(kind: WeaponKind) -> &'static WeaponSpec {
        match kind {
            WeaponKind::AssaultRifle => &WEAPON_AR,
            WeaponKind::Pistol => &WEAPON_PISTOL,
            WeaponKind::PlasmaRifle => &WEAPON_PLASMA_RIFLE,
            WeaponKind::PlasmaPistol => &WEAPON_PLASMA_PISTOL,
            WeaponKind::SniperRifle => &WEAPON_SNIPER,
            WeaponKind::Needler => &WEAPON_NEEDLER,
            WeaponKind::RocketLauncher => &WEAPON_ROCKET,
            WeaponKind::Shotgun => &WEAPON_SHOTGUN,
        }
    }

    pub fn current_weapon_spec(&self) -> &'static WeaponSpec {
        Self::weapon_spec_for(self.weapons[self.active_weapon as usize].kind)
    }

    /// True for Covenant aliens (Elites, Grunts, Jackals, Hunters) who bleed iconic Halo CE blueish-purple blood.
    /// Humans & Spartans (Master Chief, Marines, Crewmen, Captain, MP Spartans) bleed red blood.
    #[inline]
    pub fn has_alien_blood(&self) -> bool {
        !self.is_player && matches!(self.model_id, 3 | 4 | 11 | 15)
    }

    /// True for Halo CE Flood forms (Combat Human/Elite, Carrier, Infection) who burst toxic green-yellow ichor/spores.
    #[inline]
    pub fn has_flood_blood(&self) -> bool {
        !self.is_player && matches!(self.model_id, 20 | 21 | 22 | 23)
    }

    /// Solid horizontal collision cylinder radius (world units, matching Halo CE `bipd` tags).
    #[inline]
    pub fn collision_radius(&self) -> f32 {
        match self.model_id {
            4 => 0.21,  // Grunt
            15 => 0.36, // Hunter
            22 => 0.30, // Flood Carrier
            23 => 0.14, // Flood Infection Form
            _ => PLAYER_RADIUS, // 0.24 wu: Spartan, Elite, Marine, Jackal, Flood Combat, etc.
        }
    }

    /// Solid vertical collision cylinder height (world units).
    #[inline]
    pub fn collision_height(&self) -> f32 {
        if self.crouching {
            match self.model_id {
                4 => 0.38,
                15 => 0.80,
                23 => 0.22,
                _ => PLAYER_HEIGHT_CROUCH,
            }
        } else {
            match self.model_id {
                4 => 0.48,  // Grunt
                15 => 0.96, // Hunter
                23 => 0.24, // Flood Infection Form
                _ => PLAYER_HEIGHT_STAND,
            }
        }
    }

    /// Per-species hitscan capsule `(z_low, z_high, radius, head_z, aim_chest_z, aim_head_z)`
    /// matching Halo CE `bipd` proportions so short Grunts, Flood Infection Forms, and tall Hunters register shots & headshots accurately!
    #[inline]
    pub fn hit_capsule(&self) -> (f32, f32, f32, f32, f32, f32) {
        self.hit_capsule_at(self.crouching)
    }

    fn hit_capsule_at(&self, crouching: bool) -> (f32, f32, f32, f32, f32, f32) {
        if crouching {
            match self.model_id {
                4 => (0.12, 0.36, 0.30, 0.26, 0.22, 0.31),  // Crouched Grunt
                15 => (0.22, 0.72, 0.42, 0.60, 0.44, 0.66), // Crouched Hunter
                22 => (0.14, 0.64, 0.40, 0.50, 0.38, 0.54), // Flood Carrier
                23 => (0.00, 0.32, 0.28, 0.26, 0.14, 0.22), // Flood Infection Form
                _ => (0.15, 0.40, 0.33, 0.31, 0.26, 0.36),  // Crouched Spartan/Elite/Marine/Jackal
            }
        } else {
            match self.model_id {
                4 => (0.14, 0.46, 0.30, 0.33, 0.26, 0.40),       // Standing Grunt (head ~0.33..0.48!)
                15 => (0.24, 0.88, 0.42, 0.72, 0.52, 0.78),      // Standing Hunter
                20 | 21 => (0.16, 0.66, 0.36, 0.49, 0.42, 0.57), // Standing Flood Combat Human / Elite
                22 => (0.14, 0.68, 0.40, 0.52, 0.40, 0.56),      // Standing Flood Carrier
                23 => (0.00, 0.32, 0.28, 0.26, 0.14, 0.22),      // Flood Infection Form (generous CQB pop hitbox!)
                _ => (0.18, 0.64, 0.34, 0.49, 0.42, 0.57),       // Standing Spartan/Elite/Marine/Jackal
            }
        }
    }

    #[inline]
    pub fn is_shield_recharging(&self) -> bool {
        self.active
            && self.health > 0.0
            && self.max_shield > 0.0
            && self.shield_delay_ticks == 0
            && self.shield < self.max_shield - 0.5
    }

    pub fn eye_pos(&self) -> [f32; 3] {
        let h = if self.model_id == 23 {
            0.18
        } else if self.crouching {
            PLAYER_EYE_CROUCH
        } else {
            PLAYER_EYE_STAND
        };
        [self.pos[0], self.pos[1], self.pos[2] + h]
    }

    /// Apply lethal damage (player attacks, splatters, scripts). Always bypasses `ai_playfight` floor
    /// just like retail Halo CE (where `ai_playfight` only keeps AI-vs-AI skirmishes non-lethal).
    pub fn apply_damage(&mut self, amount: f32) {
        self.apply_damage_ext(amount, true);
    }

    /// Apply damage with explicit `allow_kill_playfight` flag (`true` for player attacks, `false` for AI-vs-AI).
    pub fn apply_damage_ext(&mut self, amount: f32, allow_kill_playfight: bool) {
        if self.invulnerable || amount <= 0.0 {
            return;
        }
        self.wake();
        // OpenCE `objects/damage.c`: ANY chip damage resets shield stun delay to 180 ticks (6.0s at 30 Hz)
        self.shield_delay_ticks = 180;
        self.recent_damage_ticks = 90;
        let had_shield = self.shield > 0.0;
        self.hit_flash_ticks = if had_shield { 16 } else { 8 };
        let mut rem = amount;
        if self.shield > 0.0 {
            let absorbed = rem.min(self.shield);
            self.shield -= absorbed;
            rem -= absorbed;
            if self.shield <= 0.0 {
                self.shield_depleted_ticks = 52;
                self.hit_flash_ticks = 22;
            }
        }
        if rem > 0.0 {
            let floor_hp = if self.playfight && !self.is_player && !allow_kill_playfight {
                self.max_health * 0.40
            } else {
                0.0
            };
            self.health = (self.health - rem).max(floor_hp);
        }
    }

    /// Apply split shield/health multipliers without bleed-through inflation across shield break.
    /// Returns the effective damage applied (for AI stimulus).
    pub fn apply_split_damage(&mut self, base: f32, shield_mult: f32, health_mult: f32) -> f32 {
        if self.invulnerable || base <= 0.0 {
            return 0.0;
        }
        self.wake();
        self.shield_delay_ticks = 180;
        self.recent_damage_ticks = 90;
        let had_shield = self.shield > 0.0;
        self.hit_flash_ticks = if had_shield { 16 } else { 8 };
        let mut applied = 0.0;
        let mut rem_frac = 1.0;
        if self.shield > 0.0 && shield_mult > 0.0 {
            let sh_dmg = base * shield_mult;
            if sh_dmg <= self.shield {
                self.shield -= sh_dmg;
                return sh_dmg;
            }
            applied += self.shield;
            rem_frac = (1.0 - self.shield / sh_dmg).clamp(0.0, 1.0);
            self.shield = 0.0;
            self.shield_depleted_ticks = 52;
            self.hit_flash_ticks = 22;
        }
        if rem_frac > 0.0 && health_mult > 0.0 {
            let hp_dmg = base * rem_frac * health_mult;
            self.health = (self.health - hp_dmg).max(0.0);
            applied += hp_dmg;
        }
        applied
    }

    /// Direct health damage bypassing hand-held shields (e.g., flanking/headshotting a Jackal behind its gauntlet!).
    pub fn apply_health_damage(&mut self, amount: f32) {
        self.apply_health_damage_ext(amount, true);
    }

    pub fn apply_health_damage_ext(&mut self, amount: f32, allow_kill_playfight: bool) {
        if self.invulnerable || amount <= 0.0 {
            return;
        }
        self.wake();
        self.recent_damage_ticks = 90;
        self.hit_flash_ticks = 10;
        let floor_hp = if self.playfight && !self.is_player && !allow_kill_playfight {
            self.max_health * 0.40
        } else {
            0.0
        };
        self.health = (self.health - amount).max(floor_hp);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectileKind {
    FragGrenade = 0,
    Bullet = 1,
    PlasmaBolt = 2,
    PlasmaGrenade = 3,
    Needle = 4,
    /// Halo CE Jackal/Player Overcharged Plasma Pistol green EMP bolt (gentle homing + strips shields).
    OverchargedPlasma = 5,
    /// Halo CE Hunter Fuel Rod Cannon explosive radioactive-green plasma mortar.
    FuelRod = 6,
    /// Halo CE M41 SPNKr Rocket Launcher warhead (14.5 wu/s, 4.2 wu splash, flips vehicles).
    Rocket = 7,
    /// Authentic Halo CE SRS99C-S2 AM Sniper Rifle ballistic bullet (`bloodgulch.map` `sniper bullet.proj`:
    /// `initial_velocity = 33.3333 wu/tick = 1000.0 wu/s`, true tick-by-tick swept air travel + live vapor contrail!).
    SniperBullet = 8,
}

#[derive(Clone, Copy, Debug)]
pub struct Projectile {
    pub active: bool,
    pub sleeping: bool,
    pub kind: ProjectileKind,
    pub owner_biped: u16,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub fuse_ticks: u16,
    pub bounced: bool,
    /// True on the exact tick a ballistic round leaves the barrel (OpenCE `objects_update` first sweep runs on tick `T+1`).
    pub just_spawned: bool,
    /// For sticky Plasma Grenades: stuck biped index (`-1` = unstuck, `-2` = stuck to static world geometry).
    pub stuck_biped: i16,
    pub stuck_offset: [f32; 3],
}

impl Projectile {
    pub const EMPTY: Self = Self {
        active: false,
        sleeping: true,
        kind: ProjectileKind::FragGrenade,
        owner_biped: 0,
        pos: [0.0; 3],
        vel: [0.0; 3],
        fuse_ticks: 0,
        bounced: false,
        just_spawned: false,
        stuck_biped: -1,
        stuck_offset: [0.0; 3],
    };
}

/// Retail Halo CE Multiplayer Teleporter pair (`scnr.netgame_flags` `teleport_from` -> `teleport_to`).
pub const MAX_TELEPORTERS: usize = 4;

#[derive(Clone, Copy, Debug)]
pub struct Teleporter {
    pub active: bool,
    pub from_pos: [f32; 3],
    pub from_yaw: f32,
    pub to_pos: [f32; 3],
    pub to_yaw: f32,
}

impl Teleporter {
    pub const EMPTY: Self = Self {
        active: false,
        from_pos: [0.0; 3],
        from_yaw: 0.0,
        to_pos: [0.0; 3],
        to_yaw: 0.0,
    };
}

/// Fast `no_std` sin/cos for simulation yaw/pitch.

/// Fast `no_std` atan2 approximation for patrol facing.
pub(crate) fn lib_atan2(y: f32, x: f32) -> f32 {
    if x == 0.0 {
        return if y > 0.0 { core::f32::consts::FRAC_PI_2 } else if y < 0.0 { -core::f32::consts::FRAC_PI_2 } else { 0.0 };
    }
    let abs_y = y.abs() + 1e-10;
    let angle = if x >= 0.0 {
        let r = (x - abs_y) / (x + abs_y);
        0.7853982 - 0.7853982 * r
    } else {
        let r = (x + abs_y) / (abs_y - x);
        2.3561945 - 0.7853982 * r
    };
    if y < 0.0 { -angle } else { angle }
}

/// Perturb unit direction `dir` inside a circular cone of half-angle `max_rad` (radians),
/// matching Bungie `weapons.c:2583` (`random_vector_in_cone3d`).
fn apply_spread_cone(dir: [f32; 3], max_rad: f32, u_rad: f32, u_ang: f32) -> [f32; 3] {
    if max_rad <= 1e-5 {
        return dir;
    }
    let up = if dir[2].abs() < 0.92 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let rx = dir[1] * up[2] - dir[2] * up[1];
    let ry = dir[2] * up[0] - dir[0] * up[2];
    let rz = dir[0] * up[1] - dir[1] * up[0];
    let rlen = sqrtf_approx(rx * rx + ry * ry + rz * rz).max(1e-5);
    let right = [rx / rlen, ry / rlen, rz / rlen];
    let ux = right[1] * dir[2] - right[2] * dir[1];
    let uy = right[2] * dir[0] - right[0] * dir[2];
    let uz = right[0] * dir[1] - right[1] * dir[0];

    let r = sqrtf_approx(u_rad.clamp(0.0, 1.0)) * max_rad;
    let theta = u_ang * core::f32::consts::TAU;
    let (st, ct) = sim_sin_cos(theta);
    let (sr, cr) = sim_sin_cos(r);
    let sx = dir[0] * cr + (right[0] * ct + ux * st) * sr;
    let sy = dir[1] * cr + (right[1] * ct + uy * st) * sr;
    let sz = dir[2] * cr + (right[2] * ct + uz * st) * sr;
    let slen = sqrtf_approx(sx * sx + sy * sy + sz * sz).max(1e-5);
    [sx / slen, sy / slen, sz / slen]
}

#[inline]
pub fn sim_sin_cos(mut x: f32) -> (f32, f32) {
    const PI: f32 = core::f32::consts::PI;
    const TWO_PI: f32 = core::f32::consts::TAU;
    const INV_TWO_PI: f32 = 1.0 / TWO_PI;
    let k = (x * INV_TWO_PI + if x >= 0.0 { 0.5 } else { -0.5 }) as i32;
    x -= (k as f32) * TWO_PI;
    if x > PI {
        x -= TWO_PI;
    } else if x < -PI {
        x += TWO_PI;
    }
    let b = 4.0 / PI;
    let c = -4.0 / (PI * PI);
    let y = b * x + c * x * x.abs();
    let s = 0.225 * (y * y.abs() - y) + y;
    let mut cx = x + core::f32::consts::FRAC_PI_2;
    if cx > PI {
        cx -= TWO_PI;
    }
    let yc = b * cx + c * cx * cx.abs();
    let co = 0.225 * (yc * yc.abs() - yc) + yc;
    (s, co)
}


#[derive(Clone, Copy, Debug)]
pub struct Particle {
    pub active: bool,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub color_abgr: u32,
    pub size: f32,
    pub ttl_ticks: u8,
}

impl Particle {
    pub const EMPTY: Self = Self {
        active: false,
        pos: [0.0; 3],
        vel: [0.0; 3],
        color_abgr: 0xFFFF_FFFF,
        size: 0.12,
        ttl_ticks: 0,
    };
}


#[derive(Clone, Copy, Debug)]
pub struct Decal {
    pub active: bool,
    pub id: u32,
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub kind: u8,
    pub radius: f32,
    pub angle: f32,
    pub spawn_tick: u32,
}

impl Decal {
    pub const EMPTY: Self = Self {
        active: false,
        id: 0,
        pos: [0.0; 3],
        normal: [0.0, 0.0, 1.0],
        kind: DECAL_BULLET,
        radius: 0.09,
        angle: 0.0,
        spawn_tick: 0,
    };
}

pub const MAX_KILL_FEED: usize = 4;
pub const MAX_MP_MEDALS: usize = 4;
/// Authentic Halo CE 4.0-second multi-kill window (120 ticks at 30 Hz).
pub const MP_MULTIKILL_WINDOW_TICKS: u16 = 120;

pub const MEDAL_DOUBLE_KILL: u8 = 1;
pub const MEDAL_TRIPLE_KILL: u8 = 2;
pub const MEDAL_KILLTACULAR: u8 = 3;
pub const MEDAL_KILLING_SPREE: u8 = 4;
pub const MEDAL_RUNNING_RIOT: u8 = 5;
pub const MEDAL_FIRST_STRIKE: u8 = 6;
pub const MEDAL_HEADSHOT: u8 = 7;
pub const MEDAL_STICKY: u8 = 8;
pub const MEDAL_BACKSMACK: u8 = 9;
pub const MEDAL_SPLATTER: u8 = 10;

pub const HITMARKER_NONE: u8 = 0;
pub const HITMARKER_HIT: u8 = 1;
pub const HITMARKER_SHIELD_BREAK: u8 = 2;
pub const HITMARKER_KILL: u8 = 3;

pub const KILL_CAUSE_AR: u8 = 0;
pub const KILL_CAUSE_PISTOL: u8 = 1;
pub const KILL_CAUSE_PLASMA_RIFLE: u8 = 2;
pub const KILL_CAUSE_PLASMA_PISTOL: u8 = 3;
pub const KILL_CAUSE_SNIPER: u8 = 4;
pub const KILL_CAUSE_NEEDLER: u8 = 5;
pub const KILL_CAUSE_ROCKET: u8 = 6;
pub const KILL_CAUSE_SHOTGUN: u8 = 7;
pub const KILL_CAUSE_MELEE: u8 = 8;
pub const KILL_CAUSE_GRENADE: u8 = 9;
pub const KILL_CAUSE_SPLATTER: u8 = 10;
pub const KILL_CAUSE_TURRET: u8 = 11;
pub const KILL_CAUSE_UNKNOWN: u8 = 255;

/// One scrolling Halo CE multiplayer kill-feed row (`"<Killer> [<Cause>] <Victim>"`).
#[derive(Clone, Copy, Debug)]
pub struct KillFeedEntry {
    pub active: bool,
    pub killer_name_id: u8,
    pub victim_name_id: u8,
    pub killer_is_player: bool,
    pub victim_is_player: bool,
    pub killer_color: u8,
    pub victim_color: u8,
    pub is_suicide: bool,
    pub cause: u8,
    pub ttl_ticks: u16,
}

impl KillFeedEntry {
    pub const EMPTY: Self = Self {
        active: false,
        killer_name_id: 0,
        victim_name_id: 0,
        killer_is_player: false,
        victim_is_player: false,
        killer_color: 0,
        victim_color: 0,
        is_suicide: false,
        cause: KILL_CAUSE_UNKNOWN,
        ttl_ticks: 0,
    };
}

/// Active multiplayer kill-streak / multi-kill medal badge shown on HUD.
#[derive(Clone, Copy, Debug)]
pub struct MpMedalEvent {
    pub kind: u8,
    pub ttl_ticks: u16,
}

impl MpMedalEvent {
    pub const EMPTY: Self = Self {
        kind: 0,
        ttl_ticks: 0,
    };
}

pub struct World {
    pub tick_count: u32,
    pub difficulty: pack_format::campaign::Difficulty,
    pub sleeping_enabled: bool,
    pub psp_aim_assist_override: bool,
    pub aim_assist_mode: controls::AimAssistMode,
    pub look_sensitivity: f32,
    pub invert_look_y: bool,
    pub controls: BindingTable,
    pub player_index: usize,
    pub bipeds: [Biped; MAX_BIPEDS],
    pub projectiles: [Projectile; MAX_PROJECTILES],
    pub particles: [Particle; MAX_PARTICLES],
    pub particle_cursor: usize,
    pub visual_bolts: [VisualBolt; MAX_VISUAL_BOLTS],
    pub visual_bolt_cursor: usize,
    pub decals: [Decal; MAX_DECALS],
    pub decal_cursor: usize,
    pub next_decal_id: u32,
    pub last_shot_hit: bool,
    pub hitmarker_ticks: u8,
    pub hitmarker_strong: bool,
    /// `HITMARKER_HIT (1)` / `HITMARKER_SHIELD_BREAK (2)` / `HITMARKER_KILL (3)`.
    pub hitmarker_kind: u8,
    /// Pending hitmarker audio tier drained by the PSP audio driver each frame (`0..=3`).
    pub hitmarker_audio_pending: u8,
    pub last_damage_dir: [f32; 2],
    pub last_damage_ticks: u8,
    pub player_coyote_ticks: u8,
    pub player_jump_buf_ticks: u8,
    pub aim_assist_active: bool,
    pub ai: [AiState; MAX_BIPEDS],
    pub sounds: [SoundEvent; MAX_SOUND_EVENTS],
    pub sound_cursor: usize,
    pub rng_state: u32,
    /// Count of any biped (player or NPC) caught crossing a solid BSP wall (target = 0!).
    pub wall_crossings: u32,
    /// Count of ticks where swept wall guard prevented a wall clip.
    pub wall_blocks: u32,
    pub script_vm: ScriptVm,
    pub spawn_pos: [f32; 3],
    pub spawn_facing: f32,
    pub respawn_timer: u16,
    pub vehicles: [Vehicle; MAX_VEHICLES],
    pub audio_queue: audio::AudioQueue,
    pub fp_weapon: fp_weapon::FpWeaponController,
    pub gameplay: pack_format::prop_pack::PackGameplayGlobals,
    pub starting_profile: pack_format::prop_pack::PackStartingProfile,
    pub machines: [props::SimMachine; props::MAX_MACHINES],
    pub pickups: [props::SimPickup; props::MAX_PICKUPS],
    pub pickup_hud: props::PickupHudState,
    pub pickup_model_idx: [u16; 9],
    pub sniper_model_idx: u16,
    pub needler_model_idx: u16,
    pub rocket_model_idx: u16,
    pub shotgun_model_idx: u16,
    pub overshield_model_idx: u16,
    pub active_camo_model_idx: u16,
    pub plasma_grenade_model_idx: u16,
    pub enemy_kills_count: u16,
    pub hs_vm: hs_vm::HsVm,
    /// OpenCE `camera/dead_camera.c`: exact 92-tick (~3.07s) orbiting 3rd-person death camera.
    pub death_cam_ticks: u16,
    pub death_cam_yaw: f32,
    /// Client-local spectate target biped index during MP respawn countdown (never sent over the wire).
    pub spectate_target: Option<usize>,
    pub pending_death_revert: bool,
    /// Indices of shattered `COL_FLAG_BREAKABLE` glass collision triangles.
    pub broken_glass: [u32; 48],
    pub broken_glass_count: u8,
    /// Persistent ground blood & scorch stains (red for humans/Spartans, blueish-purple for aliens).
    pub blood_decals: [Decal; MAX_BLOOD_DECALS],
    pub blood_decal_cursor: usize,
    /// Multiplayer Slayer setup, team scores, winner state & bot respawn timers.
    pub mp_config: pack_format::campaign::MpMatchConfig,
    pub mp_objective: objective::MpObjectiveState,
    pub firefight: firefight::FirefightState,
    pub mp_scores: [u16; 2],
    pub mp_winner: i8,
    pub mp_pings: [u16; halo_net::play::MAX_PLAYERS],
    pub mp_bot_mask: u8,
    pub mp_notice_kind: u8,
    pub mp_notice_seat: u8,
    pub mp_notice_ticks: u16,
    pub mp_kills: u16,
    pub mp_deaths: u16,
    pub mp_bot_respawn: [u16; MAX_BIPEDS],
    /// Post-game leaderboard countdown ticks before automatically starting the next MP round (240 ticks = 8.0s).
    pub mp_round_end_ticks: u16,
    /// Current multiplayer round counter (1-based; increments on automatic new round).
    pub mp_round_number: u16,
    /// One-tick flag raised when `restart_mp_round` starts a fresh round so the renderer reloads map pickups from RAM.
    pub mp_round_restarted: bool,
    /// Scrolling multiplayer kill feed (`"<Victim> was killed by <Killer>"`).
    pub mp_kill_feed: [KillFeedEntry; MAX_KILL_FEED],
    /// Active HUD kill-streak / multi-kill medal icons.
    pub mp_medals: [MpMedalEvent; MAX_MP_MEDALS],
    /// Player rapid multi-kill counter & 4.0s decay window (`120` ticks).
    pub mp_multikill_count: u8,
    pub mp_multikill_timer: u16,
    /// Player consecutive kills in current life (`5` = Killing Spree, `10` = Running Riot).
    pub mp_life_streak: u16,
    /// True once the first non-suicide kill of the current match has awarded `MEDAL_FIRST_STRIKE`.
    pub mp_first_strike_awarded: bool,
    /// Prominent personal kill callout (`"You killed <Victim>"`).
    pub mp_you_killed_name_id: u8,
    pub mp_you_killed_ticks: u16,
    /// Personal death callout (`"You were killed by <Killer>"`).
    pub mp_killed_by_name_id: u8,
    pub mp_killed_by_ticks: u16,
    /// Zero-alloc sequential Jeff Steitzer announcer voice queue (prevents overlapping lines).
    pub announcer_queue: [u16; 4],
    pub announcer_q_len: u8,
    pub announcer_cd_ticks: u8,
    /// Retail Blood Gulch & Battle Creek teleporter pairs (`scnr.netgame_flags`).
    pub teleporters: [Teleporter; MAX_TELEPORTERS],
    pub teleporter_count: u8,
    /// OpenCE `game_engine.c:4030`: 1.0s emerald-green teleporter arrival screen flash countdown (`0..=26`).
    pub teleport_flash_ticks: u8,
    /// Halo 2-style reticle player-name hover readout (projected above the target's head in 3D, fades out on look-away).
    pub reticle_hover_name_id: u8,
    pub reticle_hover_biped_idx: u8,
    pub reticle_hover_friendly: bool,
    pub reticle_hover_alpha: f32,
    pub reticle_hover_hold_ticks: u8,
    /// Ephemeral per-tick bitmasks so `raycast_all` / `raycast_all_blocked` / `resolve_door_collisions`
    /// skip scanning all 256 `machines` (20 KB > 16 KB PSP L1 D-cache!) on every projectile & AI raycast!
    pub blocking_door_mask: [u64; 4],
    pub active_veh_mask: u16,
    pub blocking_door_bsp: u16,
    pub blocking_door_tick: u32,
    /// Warmup Arena flag (client/server state): no score-limit win, no career stats / medal persistence,
    /// fast 1 s (`WARMUP_RESPAWN_TICKS`) respawns. Cleared by `reset_mp_for_live`.
    pub is_warmup: bool,
    /// Client-local Warmup chat toast ring (oldest first, capped at `MAX_CHAT_TOASTS`; never on the wire).
    pub chat_toast_ring: [ChatToast; MAX_CHAT_TOASTS],
    pub chat_toast_count: u8,
}

/// Warmup chat toast ring capacity (last 3 lines).
pub const MAX_CHAT_TOASTS: usize = 3;
/// 5.0 s (150 ticks at 30 Hz) lifetime of a Warmup chat toast.
pub const CHAT_TOAST_TICKS: u16 = 150;
/// Final 1.0 s (30 ticks) of a toast fades out.
pub const CHAT_TOAST_FADE_TICKS: u16 = 30;
pub const CHAT_TOAST_SENDER_LEN: usize = 12;
pub const CHAT_TOAST_TEXT_LEN: usize = 36;
/// Warmup respawn delay: 1.0 s (30 ticks).
pub const WARMUP_RESPAWN_TICKS: u16 = 30;

/// One client-local Warmup chat line (printable ASCII only, fixed-size, zero heap).
#[derive(Clone, Copy)]
pub struct ChatToast {
    sender: [u8; CHAT_TOAST_SENDER_LEN],
    sender_len: u8,
    text: [u8; CHAT_TOAST_TEXT_LEN],
    text_len: u8,
    /// Remaining lifetime in ticks (`CHAT_TOAST_TICKS` -> 0).
    pub ttl_ticks: u16,
}

impl ChatToast {
    pub const EMPTY: Self = Self {
        sender: [0; CHAT_TOAST_SENDER_LEN],
        sender_len: 0,
        text: [0; CHAT_TOAST_TEXT_LEN],
        text_len: 0,
        ttl_ticks: 0,
    };

    fn fill(dst: &mut [u8], src: &str) -> u8 {
        let mut n = 0usize;
        for ch in src.chars() {
            if n == dst.len() {
                break;
            }
            dst[n] = if (' '..='~').contains(&ch) { ch as u8 } else { b'?' };
            n += 1;
        }
        n as u8
    }

    pub fn new(sender: &str, text: &str) -> Self {
        let mut t = Self::EMPTY;
        t.sender_len = Self::fill(&mut t.sender, sender);
        t.text_len = Self::fill(&mut t.text, text);
        t.ttl_ticks = CHAT_TOAST_TICKS;
        t
    }

    pub fn sender(&self) -> &str {
        core::str::from_utf8(&self.sender[..self.sender_len as usize]).unwrap_or("")
    }

    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.text[..self.text_len as usize]).unwrap_or("")
    }

    /// `255` while fresh, linearly fading to `0` across the last `CHAT_TOAST_FADE_TICKS`.
    pub fn alpha(&self) -> u8 {
        if self.ttl_ticks >= CHAT_TOAST_FADE_TICKS {
            255
        } else {
            (self.ttl_ticks as u32 * 255 / CHAT_TOAST_FADE_TICKS as u32) as u8
        }
    }
}

/// 8.0 seconds (240 ticks at 30 Hz) on the post-game leaderboard before automatically launching the next MP round.
pub const MP_ROUND_END_HOLD_TICKS: u16 = 240;

#[derive(Default)]
struct RangedStep {
    aim_dir: [f32; 3],
    assisted: bool,
    fired: bool,
    hit: bool,
    veh_hit: bool,
}

impl World {
    /// Zero-stack in-place initializer for real PSP-3000 (avoids allocating an 83 KB `World` temporary on the 256 KB MIPS stack!).
    pub unsafe fn init_in_place(dst: *mut Self, spawn_pos: [f32; 3], spawn_facing: f32) {
        core::ptr::write_bytes(dst as *mut u8, 0, core::mem::size_of::<Self>());
        let w = &mut *dst;
        w.difficulty = pack_format::campaign::Difficulty::Normal;
        w.sleeping_enabled = true;
        w.psp_aim_assist_override = true;
        w.aim_assist_mode = controls::AimAssistMode::Psp;
        w.look_sensitivity = 1.0;
        w.controls = BindingTable::stick_aims_preset();
        for b in &mut w.bipeds {
            *b = Biped::EMPTY;
        }
        for p in &mut w.projectiles {
            *p = Projectile::EMPTY;
        }
        for pt in &mut w.particles {
            *pt = Particle::EMPTY;
        }
        for d in &mut w.decals {
            *d = Decal::EMPTY;
        }
        w.next_decal_id = 1;
        for a in &mut w.ai {
            *a = AiState::EMPTY;
        }
        for se in &mut w.sounds {
            *se = SoundEvent::EMPTY;
        }
        w.rng_state = 0x1357_9BDF;
        w.wall_crossings = 0;
        w.wall_blocks = 0;
        w.script_vm = ScriptVm::EMPTY;
        w.spawn_pos = spawn_pos;
        w.spawn_facing = spawn_facing;
        for v in &mut w.vehicles {
            *v = Vehicle::EMPTY;
        }
        w.audio_queue = audio::AudioQueue::new();
        w.fp_weapon = fp_weapon::FpWeaponController::new(WeaponKind::AssaultRifle);
        w.gameplay = pack_format::prop_pack::PackGameplayGlobals::default();
        w.starting_profile = pack_format::prop_pack::PackStartingProfile::default();
        for m in &mut w.machines {
            *m = props::SimMachine::EMPTY;
        }
        for pk in &mut w.pickups {
            *pk = props::SimPickup::EMPTY;
        }
        w.pickup_hud = props::PickupHudState::EMPTY;
        w.pickup_model_idx = [u16::MAX; 9];
        w.sniper_model_idx = u16::MAX;
        w.needler_model_idx = u16::MAX;
        w.rocket_model_idx = u16::MAX;
        w.shotgun_model_idx = u16::MAX;
        w.overshield_model_idx = u16::MAX;
        w.active_camo_model_idx = u16::MAX;
        w.plasma_grenade_model_idx = u16::MAX;
        w.hs_vm = hs_vm::HsVm::EMPTY;
        w.broken_glass = [u32::MAX; 48];
        for bd in &mut w.blood_decals {
            *bd = Decal::EMPTY;
        }
        w.mp_config = pack_format::campaign::MpMatchConfig::DEFAULT;
        w.mp_objective = objective::MpObjectiveState::EMPTY;
        w.mp_scores = [0; 2];
        w.mp_winner = -1;
        w.mp_pings = [u16::MAX; halo_net::play::MAX_PLAYERS];
        w.mp_bot_mask = 0;
        w.mp_notice_kind = 0;
        w.mp_notice_seat = 0;
        w.mp_notice_ticks = 0;
        w.reticle_hover_biped_idx = u8::MAX;
        w.mp_round_end_ticks = 0;
        w.mp_round_number = 1;
        w.mp_round_restarted = false;
        w.mp_kill_feed = [KillFeedEntry::EMPTY; MAX_KILL_FEED];
        w.mp_medals = [MpMedalEvent::EMPTY; MAX_MP_MEDALS];
        w.mp_multikill_count = 0;
        w.mp_multikill_timer = 0;
        w.mp_life_streak = 0;
        w.mp_you_killed_name_id = 0;
        w.mp_you_killed_ticks = 0;
        w.mp_killed_by_name_id = 0;
        w.mp_killed_by_ticks = 0;
        w.announcer_queue = [0; 4];
        w.announcer_q_len = 0;
        w.announcer_cd_ticks = 0;
        w.blocking_door_tick = u32::MAX;
        w.is_warmup = false;
        w.chat_toast_ring = [ChatToast::EMPTY; MAX_CHAT_TOASTS];
        w.chat_toast_count = 0;
        w.firefight = firefight::FirefightState::EMPTY;
        w.bipeds[0] = Biped::human(spawn_pos, spawn_facing);
    }

    pub fn reset_in_place(&mut self, spawn_pos: [f32; 3], spawn_facing: f32) {
        unsafe { Self::init_in_place(self as *mut Self, spawn_pos, spawn_facing) }
    }

    pub fn new(spawn_pos: [f32; 3], spawn_facing: f32) -> Self {
        let mut w = Self {
            tick_count: 0,
            difficulty: pack_format::campaign::Difficulty::Normal,
            sleeping_enabled: true,
            psp_aim_assist_override: true,
            aim_assist_mode: controls::AimAssistMode::Psp,
            look_sensitivity: 1.0,
            invert_look_y: false,
            controls: BindingTable::stick_aims_preset(),
            player_index: 0,
            bipeds: [Biped::EMPTY; MAX_BIPEDS],
            projectiles: [Projectile::EMPTY; MAX_PROJECTILES],
            particles: [Particle::EMPTY; MAX_PARTICLES],
            particle_cursor: 0,
            visual_bolts: [VisualBolt::EMPTY; MAX_VISUAL_BOLTS],
            visual_bolt_cursor: 0,
            decals: [Decal::EMPTY; MAX_DECALS],
            decal_cursor: 0,
            next_decal_id: 1,
            last_shot_hit: false,
            hitmarker_ticks: 0,
            hitmarker_strong: false,
            hitmarker_kind: HITMARKER_NONE,
            hitmarker_audio_pending: HITMARKER_NONE,
            last_damage_dir: [0.0, 0.0],
            last_damage_ticks: 0,
            player_coyote_ticks: 0,
            player_jump_buf_ticks: 0,
            aim_assist_active: false,
            ai: [AiState::EMPTY; MAX_BIPEDS],
            sounds: [SoundEvent::EMPTY; MAX_SOUND_EVENTS],
            sound_cursor: 0,
            rng_state: 0x1357_9BDF,
            wall_crossings: 0,
            wall_blocks: 0,
            script_vm: ScriptVm::EMPTY,
            spawn_pos,
            spawn_facing,
            respawn_timer: 0,
            vehicles: [Vehicle::EMPTY; MAX_VEHICLES],
            audio_queue: audio::AudioQueue::new(),
            fp_weapon: fp_weapon::FpWeaponController::new(WeaponKind::AssaultRifle),
            gameplay: pack_format::prop_pack::PackGameplayGlobals::default(),
            starting_profile: pack_format::prop_pack::PackStartingProfile::default(),
            machines: [props::SimMachine::EMPTY; props::MAX_MACHINES],
            pickups: [props::SimPickup::EMPTY; props::MAX_PICKUPS],
            pickup_hud: props::PickupHudState::EMPTY,
            pickup_model_idx: [u16::MAX; 9],
            sniper_model_idx: u16::MAX,
            needler_model_idx: u16::MAX,
            rocket_model_idx: u16::MAX,
            shotgun_model_idx: u16::MAX,
            overshield_model_idx: u16::MAX,
            active_camo_model_idx: u16::MAX,
            plasma_grenade_model_idx: u16::MAX,
            enemy_kills_count: 0,
            hs_vm: hs_vm::HsVm::EMPTY,
            death_cam_ticks: 0,
            death_cam_yaw: 0.0,
            spectate_target: None,
            pending_death_revert: false,
            broken_glass: [u32::MAX; 48],
            broken_glass_count: 0,
            blood_decals: [Decal::EMPTY; MAX_BLOOD_DECALS],
            blood_decal_cursor: 0,
            mp_config: pack_format::campaign::MpMatchConfig::DEFAULT,
            mp_objective: objective::MpObjectiveState::EMPTY,
            firefight: firefight::FirefightState::EMPTY,
            mp_scores: [0; 2],
            mp_winner: -1,
            mp_pings: [u16::MAX; halo_net::play::MAX_PLAYERS],
            mp_bot_mask: 0,
            mp_notice_kind: 0,
            mp_notice_seat: 0,
            mp_notice_ticks: 0,
            mp_kills: 0,
            mp_deaths: 0,
            mp_bot_respawn: [0; MAX_BIPEDS],
            mp_round_end_ticks: 0,
            mp_round_number: 1,
            mp_round_restarted: false,
            mp_kill_feed: [KillFeedEntry::EMPTY; MAX_KILL_FEED],
            mp_medals: [MpMedalEvent::EMPTY; MAX_MP_MEDALS],
            mp_multikill_count: 0,
            mp_multikill_timer: 0,
            mp_life_streak: 0,
            mp_first_strike_awarded: false,
            mp_you_killed_name_id: 0,
            mp_you_killed_ticks: 0,
            mp_killed_by_name_id: 0,
            mp_killed_by_ticks: 0,
            announcer_queue: [0; 4],
            announcer_q_len: 0,
            announcer_cd_ticks: 0,
            teleporters: [Teleporter::EMPTY; MAX_TELEPORTERS],
            teleporter_count: 0,
            teleport_flash_ticks: 0,
            reticle_hover_name_id: 0,
            reticle_hover_biped_idx: u8::MAX,
            reticle_hover_friendly: false,
            reticle_hover_alpha: 0.0,
            reticle_hover_hold_ticks: 0,
            blocking_door_mask: [0; 4],
            active_veh_mask: 0,
            blocking_door_bsp: 0,
            blocking_door_tick: u32::MAX,
            is_warmup: false,
            chat_toast_ring: [ChatToast::EMPTY; MAX_CHAT_TOASTS],
            chat_toast_count: 0,
        };
        w.bipeds[0] = Biped::human(spawn_pos, spawn_facing);
        w
    }

    pub(crate) fn enemy_damage_multiplier(&self) -> f32 {
        if pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id) {
            self.difficulty.enemy_damage_scale()
        } else {
            self.gameplay.diff_enemy_damage[self.difficulty as usize]
        }
    }

    pub fn spawn_biped(&mut self, pos: [f32; 3], facing: f32) -> Result<usize, PoolFull> {
        let (start, end) = if self.firefight.coop_online {
            let s = halo_net::play::firefight::FF_MAX_PLAYERS;
            (s, (s + halo_net::play::firefight::FF_MAX_WIRE_ENEMIES).min(MAX_BIPEDS))
        } else {
            (0, MAX_BIPEDS)
        };
        for i in start..end {
            if !self.bipeds[i].active {
                let mut nb = Biped::EMPTY;
                nb.active = true;
                nb.sleeping = false;
                nb.pos = pos;
                nb.yaw = facing;
                self.bipeds[i] = nb;
                return Ok(i);
            }
        }
        Err(PoolFull)
    }

    pub fn spawn_projectile(
        &mut self,
        kind: ProjectileKind,
        owner_biped: u16,
        pos: [f32; 3],
        vel: [f32; 3],
        fuse_ticks: u16,
    ) -> Result<usize, PoolFull> {
        for (i, p) in self.projectiles.iter_mut().enumerate() {
            if !p.active {
                *p = Projectile {
                    active: true,
                    sleeping: false,
                    kind,
                    owner_biped,
                    pos,
                    vel,
                    fuse_ticks,
                    bounced: false,
                    just_spawned: kind == ProjectileKind::SniperBullet,
                    stuck_biped: -1,
                    stuck_offset: [0.0; 3],
                };
                return Ok(i);
            }
        }
        Err(PoolFull)
    }



    /// Add a wall/floor impact decal (`DECAL_BULLET` or `DECAL_PLASMA_BURN`) into the 32-slot ring buffer.
    pub fn add_decal_kind(&mut self, pos: [f32; 3], normal: [f32; 3], kind: u8, radius: f32) -> u32 {
        let idx = self.decal_cursor % MAX_DECALS;
        self.decal_cursor = self.decal_cursor.wrapping_add(1);
        let id = self.next_decal_id;
        self.next_decal_id = self.next_decal_id.wrapping_add(1);
        // Deterministic rotation angle (no RNG mutation so multiplayer replicas stay bit-exact!).
        let angle = ((id.wrapping_mul(2654435761) >> 16) as f32) * (core::f32::consts::TAU / 65536.0);
        self.decals[idx] = Decal {
            active: true,
            id,
            pos,
            normal,
            kind,
            radius,
            angle,
            spawn_tick: self.tick_count,
        };
        id
    }

    /// Add a bullet-hole decal into the 32-slot ring buffer (Step 3.11: evicts oldest when full).
    pub fn add_decal(&mut self, pos: [f32; 3], normal: [f32; 3]) -> u32 {
        self.add_decal_kind(pos, normal, DECAL_BULLET, 0.075)
    }

    /// Upgrade the most recently placed surface decal to a molten glowing-to-charred plasma burn.
    pub fn mark_last_decal_plasma(&mut self) {
        if self.decal_cursor > 0 {
            let idx = (self.decal_cursor - 1) % MAX_DECALS;
            if self.decals[idx].active {
                self.decals[idx].kind = DECAL_PLASMA_BURN;
                self.decals[idx].radius = 0.115;
            }
        }
    }

    /// Add a persistent ground blood stain or explosion scorch mark (`MAX_BLOOD_DECALS = 48`).
    pub fn add_blood_or_scorch_decal(&mut self, pos: [f32; 3], normal: [f32; 3], kind: u8, radius: f32) {
        let idx = self.blood_decal_cursor % MAX_BLOOD_DECALS;
        self.blood_decal_cursor = self.blood_decal_cursor.wrapping_add(1);
        let id = self.next_decal_id;
        self.next_decal_id = self.next_decal_id.wrapping_add(1);
        let ang = self.next_rand_f32() * core::f32::consts::TAU;
        self.blood_decals[idx] = Decal {
            active: true,
            id,
            pos,
            normal,
            kind,
            radius,
            angle: ang,
            spawn_tick: self.tick_count,
        };
    }

    /// Expire ground blood stains (`BLOOD_DECAL_LIFETIME_TICKS` = 20s) and blast scorches
    /// (`SCORCH_DECAL_LIFETIME_TICKS` = 30s) once their lifetime elapses (called in both offline
    /// `World::step` and online client snapshot restore so decals clean up identically everywhere).
    pub fn step_blood_decals(&mut self) {
        let now = self.tick_count;
        for d in &mut self.blood_decals {
            if !d.active {
                continue;
            }
            let life = if d.kind == DECAL_SCORCH {
                SCORCH_DECAL_LIFETIME_TICKS
            } else {
                BLOOD_DECAL_LIFETIME_TICKS
            };
            if now.wrapping_sub(d.spawn_tick) >= life {
                d.active = false;
            }
        }
    }

    /// Spawn authentic Halo CE blood/ichor particles + ground stains for biped `biped_idx`
    /// (red for Humans/Spartans, blue-purple for Covenant, toxic olive-green for Flood!).
    pub fn spawn_blood_splatter_for(&mut self, biped_idx: usize, hit_pos: [f32; 3], lethal: bool, col: CollisionWorld<'_>) {
        if biped_idx < MAX_BIPEDS && self.bipeds[biped_idx].has_flood_blood() {
            let p_cnt = if lethal { 8 } else { 4 };
            for k in 0..p_cnt {
                let a = (k as f32) * (core::f32::consts::TAU / p_cnt as f32) + self.next_rand_f32() * 0.5;
                let (sa, ca) = sim_sin_cos(a);
                let spd = if lethal { 1.65 } else { 1.05 };
                // Authentic Halo CE Flood ichor droplets: translucent murky olive-ochre-brown (never neon lime!)
                let p_col = if (k & 1) == 0 { 0xB828_5E52u32 } else { 0xA030_6C64u32 };
                self.spawn_particle(
                    hit_pos,
                    [ca * spd, sa * spd, if lethal { 1.30 } else { 0.65 }],
                    p_col,
                    if lethal { 0.095 } else { 0.060 },
                    if lethal { 15 } else { 10 },
                );
            }
            let probe = [hit_pos[0], hit_pos[1], hit_pos[2] + 0.35];
            let (base_p, base_n) = if let Some(fh) = self.raycast_all(probe, [0.0, 0.0, -1.0], 3.0, col) {
                (fh.point, fh.normal)
            } else {
                ([hit_pos[0], hit_pos[1], hit_pos[2] - 0.35], [0.0, 0.0, 1.0])
            };
            let stains = if lethal { 3 } else { 1 };
            for s in 0..stains {
                let off_r = if s == 0 { 0.0 } else { 0.20 + self.next_rand_f32() * 0.34 };
                let ang = self.next_rand_f32() * core::f32::consts::TAU;
                let (sa, ca) = sim_sin_cos(ang);
                let sp = [base_p[0] + ca * off_r, base_p[1] + sa * off_r, base_p[2]];
                let rad = if lethal {
                    if s == 0 { 0.54 } else { 0.28 + self.next_rand_f32() * 0.22 }
                } else {
                    0.22 + self.next_rand_f32() * 0.14
                };
                self.add_blood_or_scorch_decal(sp, base_n, DECAL_BLOOD_FLOOD, rad);
            }
            return;
        }
        let is_alien = biped_idx < MAX_BIPEDS && self.bipeds[biped_idx].has_alien_blood();
        self.spawn_blood_splatter(hit_pos, is_alien, lethal, col);
    }

    /// Spawn authentic Halo CE blood mist particles + ground blood stain decals
    /// (red for Humans/Spartans, glowing blueish-purple for Covenant aliens).
    pub fn spawn_blood_splatter(&mut self, hit_pos: [f32; 3], is_alien: bool, lethal: bool, col: CollisionWorld<'_>) {
        let (decal_kind, p_col) = if is_alien {
            (DECAL_BLOOD_ALIEN, 0xFFE8_4496u32) // Blueish-purple Covenant blood (ABGR)
        } else {
            (DECAL_BLOOD_RED, 0xFF14_18B8u32)   // Rich crimson Human/Spartan blood (ABGR)
        };
        let p_cnt = if lethal { 7 } else { 3 };
        for k in 0..p_cnt {
            let a = (k as f32) * (core::f32::consts::TAU / p_cnt as f32) + self.next_rand_f32() * 0.5;
            let (sa, ca) = sim_sin_cos(a);
            let spd = if lethal { 1.45 } else { 0.95 };
            self.spawn_particle(
                hit_pos,
                [ca * spd, sa * spd, if lethal { 1.15 } else { 0.55 }],
                p_col,
                if lethal { 0.085 } else { 0.055 },
                if lethal { 14 } else { 9 },
            );
        }
        // Project blood droplets onto floor below victim for persistent Halo CE ground stains!
        let probe = [hit_pos[0], hit_pos[1], hit_pos[2] + 0.35];
        let (base_p, base_n) = if let Some(fh) = self.raycast_all(probe, [0.0, 0.0, -1.0], 3.0, col) {
            (fh.point, fh.normal)
        } else {
            ([hit_pos[0], hit_pos[1], hit_pos[2] - 0.42], [0.0, 0.0, 1.0])
        };
        let stains = if lethal { 3 } else { 1 };
        for s in 0..stains {
            let off_r = if s == 0 { 0.0 } else { 0.20 + self.next_rand_f32() * 0.32 };
            let ang = self.next_rand_f32() * core::f32::consts::TAU;
            let (sa, ca) = sim_sin_cos(ang);
            let sp = [base_p[0] + ca * off_r, base_p[1] + sa * off_r, base_p[2]];
            let rad = if lethal {
                if s == 0 { 0.52 } else { 0.28 + self.next_rand_f32() * 0.22 }
            } else {
                0.22 + self.next_rand_f32() * 0.14
            };
            self.add_blood_or_scorch_decal(sp, base_n, decal_kind, rad);
        }
    }

    /// OpenCE `actor_stimulus.c` + `ai_communication.c`: immediately alert damaged AI actor, spike
    /// `perceived_danger`, trigger reactive evade/flinch, and notify nearby unalerted campaign squadmates!
    pub fn notify_ai_damaged(&mut self, victim_idx: usize, attacker_idx: usize, dmg: f32, prev_shield: f32) {
        if victim_idx >= MAX_BIPEDS || victim_idx == self.player_index || attacker_idx >= MAX_BIPEDS {
            return;
        }
        if !self.ai[victim_idx].enabled || self.bipeds[victim_idx].health <= 0.0 {
            return;
        }
        let vteam = self.bipeds[victim_idx].team;
        if self.bipeds[attacker_idx].team == vteam {
            return;
        }
        let atk_pos = self.bipeds[attacker_idx].pos;
        let vpos = self.bipeds[victim_idx].pos;
        let adx = atk_pos[0] - vpos[0];
        let ady = atk_pos[1] - vpos[1];
        let adz = atk_pos[2] - vpos[2];
        let atk_d2 = adx * adx + ady * ady + adz * adz;
        let is_sniper_ambush = (attacker_idx == self.player_index && (adz > 1.2 || atk_d2 > 14.0 * 14.0)) || adz > 2.2;
        self.ai[victim_idx].alert_ticks = self.ai[victim_idx].alert_ticks.max(300);
        self.ai[victim_idx].last_known_pos = atk_pos;
        self.ai[victim_idx].lost_sight_ticks = 0;
        if self.ai[victim_idx].target_idx < 0
            || !self.ai[victim_idx].seen_target
            || is_sniper_ambush
            || attacker_idx == self.player_index
        {
            self.ai[victim_idx].target_idx = attacker_idx as i16;
        }
        if is_sniper_ambush || attacker_idx == self.player_index {
            self.ai[victim_idx].revenge_idx = attacker_idx as i16;
            self.ai[victim_idx].revenge_ticks = 240;
        }
        self.ai[victim_idx].react_ticks = self.ai[victim_idx].react_ticks.min(3);
        self.ai[victim_idx].perceived_danger = (self.ai[victim_idx].perceived_danger + 1.15).min(2.0);
        self.bipeds[victim_idx].wake();
        let ak = self.ai[victim_idx].actor_kind;
        if (ak == ai::ACTOR_ELITE || ak == ai::ACTOR_SPARTAN_BOT)
            && self.ai[victim_idx].evade_ticks == 0
            && self.ai[victim_idx].evade_cd == 0
            && ((prev_shield > 0.0 && self.bipeds[victim_idx].shield <= 0.0) || dmg >= 15.0)
        {
            self.ai[victim_idx].evade_ticks = 16;
            self.ai[victim_idx].evade_cd = if ak == ai::ACTOR_ELITE { 88 } else { 55 };
            self.ai[victim_idx].strafe_dir = -self.ai[victim_idx].strafe_dir;
            self.ai[victim_idx].strafe_ticks = 24;
            if ak == ai::ACTOR_SPARTAN_BOT && is_sniper_ambush && self.bipeds[victim_idx].on_ground && self.ai[victim_idx].jump_cd == 0 {
                self.bipeds[victim_idx].vel[2] = 2.85;
                self.bipeds[victim_idx].on_ground = false;
                self.ai[victim_idx].jump_cd = 85;
            }
        }
        // Squad alert propagation (`ai_communication.c`): nearby teammates notice ally under fire / sniped!
        let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id);
        let do_prop = !is_mp || is_sniper_ambush;
        let r2 = if is_mp { 16.0f32 * 16.0f32 } else { 14.0f32 * 14.0f32 };
        let mut mp_alerted = 0usize;
        for oi in 0..MAX_BIPEDS {
            if !do_prop {
                break;
            }
            if oi == victim_idx || oi == self.player_index || !self.bipeds[oi].active || self.bipeds[oi].health <= 0.0 {
                continue;
            }
            if self.bipeds[oi].team == vteam && self.ai[oi].enabled && !self.ai[oi].seen_target {
                let dx = self.bipeds[oi].pos[0] - vpos[0];
                let dy = self.bipeds[oi].pos[1] - vpos[1];
                let dz = self.bipeds[oi].pos[2] - vpos[2];
                if dx * dx + dy * dy + dz * dz <= r2 {
                    self.ai[oi].last_known_pos = atk_pos;
                    self.ai[oi].lost_sight_ticks = 0;
                    if self.ai[oi].alert_ticks < 210 {
                        self.ai[oi].alert_ticks = 210;
                    }
                    if self.ai[oi].target_idx < 0 || (is_mp && atk_pos[2] - vpos[2] > 1.2) {
                        self.ai[oi].target_idx = attacker_idx as i16;
                        if is_mp {
                            self.ai[oi].revenge_idx = attacker_idx as i16;
                            self.ai[oi].revenge_ticks = self.ai[oi].revenge_ticks.max(150);
                        }
                    }
                    self.bipeds[oi].wake();
                    if is_mp {
                        mp_alerted += 1;
                        if mp_alerted >= 2 {
                            break;
                        }
                    }
                }
            }
        }
    }

    pub fn push_kill_feed(&mut self, entry: KillFeedEntry) {
        let mut i = MAX_KILL_FEED - 1;
        while i > 0 {
            self.mp_kill_feed[i] = self.mp_kill_feed[i - 1];
            i -= 1;
        }
        self.mp_kill_feed[0] = entry;
    }

    pub fn push_mp_medal(&mut self, kind: u8) {
        let mut i = MAX_MP_MEDALS - 1;
        while i > 0 {
            self.mp_medals[i] = self.mp_medals[i - 1];
            i -= 1;
        }
        self.mp_medals[0] = MpMedalEvent { kind, ttl_ticks: 115 };
    }

    pub fn queue_announcer(&mut self, sid: pack_format::SoundId) {
        let raw = sid as u16;
        let len = self.announcer_q_len as usize;
        if len < self.announcer_queue.len() {
            self.announcer_queue[len] = raw;
            self.announcer_q_len = (len + 1) as u8;
        } else {
            self.announcer_queue[self.announcer_queue.len() - 1] = raw;
        }
    }

    fn reset_mp_hud_and_announce(&mut self) {
        if matches!(
            self.mp_config.mode,
            pack_format::campaign::MpMode::CaptureTheFlag
                | pack_format::campaign::MpMode::TeamOddball
        ) {
            // Retail Halo CE team objective modes are always Red Team (`0`) vs Blue Team (`1`)
            self.mp_config.team1_color = 0;
            self.mp_config.team2_color = 1;
        }
        self.mp_kill_feed = [KillFeedEntry::EMPTY; MAX_KILL_FEED];
        self.mp_medals = [MpMedalEvent::EMPTY; MAX_MP_MEDALS];
        self.mp_multikill_count = 0;
        self.mp_multikill_timer = 0;
        self.mp_life_streak = 0;
        self.mp_first_strike_awarded = false;
        self.mp_you_killed_name_id = 0;
        self.mp_you_killed_ticks = 0;
        self.mp_killed_by_name_id = 0;
        self.mp_killed_by_ticks = 0;
        self.reticle_hover_name_id = 0;
        self.reticle_hover_biped_idx = u8::MAX;
        self.reticle_hover_friendly = false;
        self.reticle_hover_alpha = 0.0;
        self.reticle_hover_hold_ticks = 0;
        self.announcer_queue = [0; 4];
        self.announcer_q_len = 0;
        self.announcer_cd_ticks = 16;
        let start_voice = match self.mp_config.mode {
            pack_format::campaign::MpMode::TeamSlayer => pack_format::SoundId::AnnTeamSlayer,
            pack_format::campaign::MpMode::CaptureTheFlag => pack_format::SoundId::AnnCtf,
            pack_format::campaign::MpMode::KingOfTheHill
            | pack_format::campaign::MpMode::CrazyKing => pack_format::SoundId::AnnKoth,
            pack_format::campaign::MpMode::Oddball => pack_format::SoundId::AnnOddball,
            pack_format::campaign::MpMode::TeamOddball => pack_format::SoundId::AnnTeamOddball,
            pack_format::campaign::MpMode::SlayerFfa => pack_format::SoundId::AnnSlayer,
            pack_format::campaign::MpMode::Firefight => pack_format::SoundId::TeleporterActivate,
        };
        self.queue_announcer(start_voice);
    }

    /// Queue Halo CE's opening match voiceover ("Slayer" / "Team Slayer" / "CTF" / "King of the Hill" / "Oddball") for online MP rounds.
    pub fn announce_mp_match_start(&mut self) {
        self.mp_multikill_count = 0;
        self.mp_multikill_timer = 0;
        self.mp_life_streak = 0;
        self.mp_first_strike_awarded = false;
        self.announcer_queue = [0; 4];
        self.announcer_q_len = 0;
        self.announcer_cd_ticks = 12;
        let start_voice = match self.mp_config.mode {
            pack_format::campaign::MpMode::TeamSlayer => pack_format::SoundId::AnnTeamSlayer,
            pack_format::campaign::MpMode::CaptureTheFlag => pack_format::SoundId::AnnCtf,
            pack_format::campaign::MpMode::KingOfTheHill
            | pack_format::campaign::MpMode::CrazyKing => pack_format::SoundId::AnnKoth,
            pack_format::campaign::MpMode::Oddball => pack_format::SoundId::AnnOddball,
            pack_format::campaign::MpMode::TeamOddball => pack_format::SoundId::AnnTeamOddball,
            pack_format::campaign::MpMode::SlayerFfa => pack_format::SoundId::AnnSlayer,
            pack_format::campaign::MpMode::Firefight => pack_format::SoundId::TeleporterActivate,
        };
        self.queue_announcer(start_voice);
    }

    pub fn trigger_hitmarker(&mut self, strong: bool) {
        self.trigger_hitmarker_kind(if strong { HITMARKER_SHIELD_BREAK } else { HITMARKER_HIT });
    }

    pub fn trigger_hitmarker_kind(&mut self, kind: u8) {
        let dur = match kind {
            HITMARKER_KILL => 12,
            HITMARKER_SHIELD_BREAK => 10,
            _ => 7,
        };
        self.hitmarker_ticks = self.hitmarker_ticks.max(dur);
        if kind >= HITMARKER_SHIELD_BREAK {
            self.hitmarker_strong = true;
        }
        self.hitmarker_kind = self.hitmarker_kind.max(kind);
        self.hitmarker_audio_pending = self.hitmarker_audio_pending.max(kind);
    }

    /// Push a skill medal (and authentic Halo CE chime for medals without a voice line).
    pub fn award_skill_medal(&mut self, kind: u8) {
        self.push_mp_medal(kind);
        self.audio_queue.push_2d(pack_format::SoundId::MedalChime, 0.85);
    }

    pub fn step_announcer_and_mp_hud(&mut self) {
        self.step_chat_toasts();
        if self.hitmarker_ticks > 0 {
            self.hitmarker_ticks -= 1;
            if self.hitmarker_ticks == 0 {
                self.hitmarker_strong = false;
                self.hitmarker_kind = HITMARKER_NONE;
            }
        }
        if self.mp_multikill_timer > 0 {
            self.mp_multikill_timer -= 1;
            if self.mp_multikill_timer == 0 {
                self.mp_multikill_count = 0;
            }
        }
        if self.mp_you_killed_ticks > 0 {
            self.mp_you_killed_ticks -= 1;
        }
        if self.mp_notice_ticks > 0 {
            self.mp_notice_ticks -= 1;
        }
        if self.mp_killed_by_ticks > 0 {
            self.mp_killed_by_ticks -= 1;
        }
        for e in &mut self.mp_kill_feed {
            if e.active {
                if e.ttl_ticks > 1 {
                    e.ttl_ticks -= 1;
                } else {
                    *e = KillFeedEntry::EMPTY;
                }
            }
        }
        for m in &mut self.mp_medals {
            if m.kind != 0 {
                if m.ttl_ticks > 1 {
                    m.ttl_ticks -= 1;
                } else {
                    *m = MpMedalEvent::EMPTY;
                }
            }
        }
        if self.announcer_cd_ticks > 0 {
            self.announcer_cd_ticks -= 1;
        } else if self.announcer_q_len > 0 {
            let raw = self.announcer_queue[0];
            let len = self.announcer_q_len as usize;
            for i in 1..len {
                self.announcer_queue[i - 1] = self.announcer_queue[i];
            }
            self.announcer_q_len -= 1;
            if let Some(sid) = pack_format::SoundId::from_u16(raw) {
                self.audio_queue.push_2d(sid, 1.0);
                self.announcer_cd_ticks = 38;
            }
        }
    }

    /// True when `attacker_idx` and `victim_idx` are different bipeds on the same team in a team
    /// multiplayer match with Friendly Fire OFF (`!self.mp_config.friendly_fire`).
    /// Self-damage (`attacker_idx == victim_idx`) and FFA / Campaign modes are never blocked here.
    #[inline]
    pub fn is_blocked_friendly_fire(&self, attacker_idx: usize, victim_idx: usize) -> bool {
        if attacker_idx == victim_idx || attacker_idx >= MAX_BIPEDS || victim_idx >= MAX_BIPEDS {
            return false;
        }
        if self.firefight.active || self.mp_config.mode.is_firefight() {
            return self.bipeds[attacker_idx].team == self.bipeds[victim_idx].team;
        }
        if !pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id) {
            return false;
        }
        if self.is_warmup || !self.mp_config.mode.is_team() || self.mp_config.friendly_fire {
            return false;
        }
        self.bipeds[attacker_idx].team == self.bipeds[victim_idx].team
    }

    /// True when team multiplayer Friendly Fire is explicitly enabled (`mp_config.friendly_fire`)
    /// or during Warmup (Warmup is always FFA).
    #[inline]
    pub fn allows_mp_friendly_fire(&self) -> bool {
        pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id)
            && (self.is_warmup || (self.mp_config.mode.is_team() && self.mp_config.friendly_fire))
    }

    /// Authentic Halo CE corpse mutilation ("double-tap" counterplay): shooting, shotgunning,
    /// meleeing, or exploding a downed Flood Combat Form that is feigning death (`flood_feign_ticks > 0`)
    /// shreds its biomass permanently, cancels its resurrection, bursts ichor, and credits the kill!
    pub fn mutilate_feigning_flood_corpse(
        &mut self,
        killer_idx: usize,
        corpse_idx: usize,
        hit_pos: [f32; 3],
        col: CollisionWorld<'_>,
    ) -> bool {
        if corpse_idx >= MAX_BIPEDS
            || !self.bipeds[corpse_idx].active
            || self.bipeds[corpse_idx].health > 0.0
            || self.ai[corpse_idx].flood_feign_ticks == 0
        {
            return false;
        }
        self.ai[corpse_idx].flood_feign_ticks = 0;
        self.ai[corpse_idx].flood_perma_kill = true;
        self.bipeds[corpse_idx].death_ticks = self.bipeds[corpse_idx].death_ticks.max(150);
        for k in 0..8usize {
            let ang = (k as f32) * (core::f32::consts::TAU / 8.0);
            let (sa, ca) = sim_sin_cos(ang);
            let col_abgr = if (k & 1) == 0 { 0xB82A_6054u32 } else { 0xA034_6E66u32 };
            self.spawn_particle(
                [hit_pos[0], hit_pos[1], hit_pos[2] + 0.16],
                [ca * 1.9, sa * 1.9, 1.35],
                col_abgr,
                0.085,
                14,
            );
        }
        self.audio_queue.push_3d(pack_format::SoundId::FloodCombatDeath, hit_pos, 0.92);
        self.record_kill_and_blood(killer_idx, corpse_idx, col);
        true
    }

    /// Authentic Halo CE weapon-arm dismemberment: heavy non-lethal flesh damage below `38%` HP
    /// blows off a Flood Combat Form's weapon arm, drops its gun onto the ground for scavenging,
    /// and forces it into a relentless pure melee rush!
    fn try_disarm_flood_combat(
        &mut self,
        target_idx: usize,
        hit_pos: [f32; 3],
        dmg: f32,
        col: CollisionWorld<'_>,
    ) {
        if target_idx >= MAX_BIPEDS
            || !self.bipeds[target_idx].active
            || self.bipeds[target_idx].health <= 0.0
            || self.bipeds[target_idx].shield > 0.0
            || dmg < 10.0
        {
            return;
        }
        let ak = self.ai[target_idx].actor_kind;
        let wk = self.ai[target_idx].weapon_kind;
        if !ai::is_flood_combat_actor(ak) || wk > 7 || self.ai[target_idx].flood_disarmed {
            return;
        }
        if self.bipeds[target_idx].health <= self.bipeds[target_idx].max_health * 0.38 {
            self.ai[target_idx].flood_disarmed = true;
            self.ai[target_idx].weapon_kind = 255;
            self.ai[target_idx].burst_rem = 0;
            self.bipeds[target_idx].flinch_ticks = self.bipeds[target_idx].flinch_ticks.max(14);
            let drop_pos = self.bipeds[target_idx].pos;
            if !pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id) {
                self.spawn_enemy_weapon_drop(drop_pos, ak, wk);
            }
            self.spawn_blood_splatter_for(target_idx, hit_pos, false, col);
            for k in 0..6usize {
                let ang = (k as f32) * (core::f32::consts::TAU / 6.0);
                let (sa, ca) = sim_sin_cos(ang);
                self.spawn_particle(
                    hit_pos,
                    [ca * 1.7, sa * 1.7, 1.25],
                    0xB82A_6054u32,
                    0.075,
                    12,
                );
            }
            self.audio_queue.push_3d(pack_format::SoundId::FloodCombatPain, hit_pos, 0.96);
        }
    }

    /// Raycast for a prone feigning-death Flood Combat corpse along `(eye, dir)` up to `max_t`.
    fn raycast_feigning_flood_corpse(
        &self,
        pi: usize,
        eye: [f32; 3],
        dir: [f32; 3],
        max_t: f32,
    ) -> Option<(usize, f32, [f32; 3])> {
        let mut best: Option<(usize, f32, [f32; 3])> = None;
        for (ti, tb) in self.bipeds.iter().enumerate() {
            if ti == pi || !tb.active || tb.health > 0.0 || self.ai[ti].flood_feign_ticks == 0 {
                continue;
            }
            let c = [tb.pos[0], tb.pos[1], tb.pos[2] + 0.24];
            let oc = [c[0] - eye[0], c[1] - eye[1], c[2] - eye[2]];
            let proj = oc[0] * dir[0] + oc[1] * dir[1] + oc[2] * dir[2];
            if proj <= 0.1 || proj >= max_t {
                continue;
            }
            let px = eye[0] + dir[0] * proj;
            let py = eye[1] + dir[1] * proj;
            let pz = eye[2] + dir[2] * proj;
            let d2 = (px - c[0]) * (px - c[0]) + (py - c[1]) * (py - c[1]) + (pz - c[2]) * (pz - c[2]);
            if d2 <= 0.62 * 0.62 && best.map_or(true, |(_, bt, _)| proj < bt) {
                best = Some((ti, proj, [px, py, pz]));
            }
        }
        best
    }

    /// Record a lethal kill for scoreboard, MP team scores, enemy_kills_count, ground blood pool,
    /// AND authentic OpenCE campaign squad reactions (Hunter bond-brother rage, Elite-death Grunt panic, squad alert)!
    pub fn record_kill_and_blood(&mut self, killer_idx: usize, victim_idx: usize, col: CollisionWorld<'_>) {
        if victim_idx >= MAX_BIPEDS {
            return;
        }
        let vpos = self.bipeds[victim_idx].pos;
        let victim_ak = self.ai[victim_idx].actor_kind;
        let z_off = if victim_ak == ai::ACTOR_FLOOD_INFECTION { 0.18 } else { 0.40 };
        self.spawn_blood_splatter_for(victim_idx, [vpos[0], vpos[1], vpos[2] + z_off], true, col);
        if victim_ak == ai::ACTOR_FLOOD_INFECTION {
            // Popped Flood Infection Form: toxic green spore burst + fast husk cleanup + retail `c10.map`
            // `death_damage` (`rad=0.50..0.75..0.85 wu`, `dmg=1.0`) chain-popping adjacent Infection Forms!
            self.bipeds[victim_idx].death_ticks = self.bipeds[victim_idx].death_ticks.max(228);
            for k in 0..6usize {
                let ang = (k as f32) * (core::f32::consts::TAU / 6.0);
                let (sa, ca) = sim_sin_cos(ang);
                self.spawn_particle(
                    [vpos[0], vpos[1], vpos[2] + 0.18],
                    [ca * 1.8, sa * 1.8, 1.35],
                    0xFF48_F860,
                    0.075,
                    12,
                );
            }
            const CHAIN_POP_R2: f32 = 0.85 * 0.85;
            for oi in 0..MAX_BIPEDS {
                if oi == victim_idx || !self.bipeds[oi].active || self.bipeds[oi].health <= 0.0 {
                    continue;
                }
                if self.ai[oi].actor_kind == ai::ACTOR_FLOOD_INFECTION {
                    let op = self.bipeds[oi].pos;
                    let (dx, dy, dz) = (op[0] - vpos[0], op[1] - vpos[1], op[2] - vpos[2]);
                    if dx * dx + dy * dy + dz * dz <= CHAIN_POP_R2 {
                        self.bipeds[oi].health = 0.0;
                        self.audio_queue.push_3d(pack_format::SoundId::FloodInfectionPop, op, 0.78);
                        self.record_kill_and_blood(killer_idx, oi, col);
                    }
                }
            }
        } else if victim_ak == ai::ACTOR_FLOOD_CARRIER && !self.ai[victim_idx].carrier_detonated {
            // Authentic Halo CE Flood Carrier Form lethal belly-flop swell windup (`ANIM_CLIP_MELEE_RIFLE = 38`
            // + `FloodCarrierSwell`), ticked to detonation inside `integrate_world` (shorter on explosive/Shotgun hits)!
            if self.ai[victim_idx].carrier_swell_ticks == 0 {
                self.ai[victim_idx].carrier_swell_ticks = if self.ai[victim_idx].flood_perma_kill { 6 } else { 14 };
                self.bipeds[victim_idx].melee_cooldown = 20;
                self.bipeds[victim_idx].anim_clip = pack_format::ANIM_CLIP_MELEE_RIFLE;
                self.bipeds[victim_idx].anim_phase = 0.0;
                self.audio_queue.push_3d(pack_format::SoundId::FloodCarrierSwell, vpos, 1.0);
            }
        } else if ai::is_flood_combat_actor(victim_ak)
            && !self.ai[victim_idx].flood_resurrected
            && !self.ai[victim_idx].flood_perma_kill
            && (self.next_rand_u32() % 100)
                < if self.firefight.is_flood_firefight()
                    && self.firefight.has_skull(firefight::FF_SKULL_TOUGH_LUCK)
                {
                    75
                } else {
                    55
                }
        {
            // Authentic Halo CE Flood Combat Form feign-death -> resurrection (`ChupathingyCE/source/units/units.c:5603, 4147`)!
            // Body-shot knockdowns (non-Shotgun/Melee/Explosive) can rise back up ONCE after ~2.3–3.0s
            // playing `ANIM_CLIP_RESURRECT = 63` + `FloodCombatAlert` — unless double-tapped/mutilated!
            self.ai[victim_idx].flood_resurrected = true;
            self.ai[victim_idx].flood_feign_ticks = 68 + ((self.next_rand_u32() % 24) as u8);
            self.bipeds[victim_idx].last_hit_flags = 0;
            return;
        }

        self.bipeds[victim_idx].deaths = self.bipeds[victim_idx].deaths.saturating_add(1);
        self.bipeds[victim_idx].current_spree = 0;
        self.bipeds[victim_idx].overshield_charge_ticks = 0;
        self.bipeds[victim_idx].active_camo_ticks = 0;
        let victim_hit_flags = self.bipeds[victim_idx].last_hit_flags;
        self.bipeds[victim_idx].last_hit_flags = 0;
        let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id);
        let victim_team = self.bipeds[victim_idx].team;
        let is_suicide = killer_idx >= MAX_BIPEDS || killer_idx == victim_idx;

        let mut kill_flags = victim_hit_flags;
        let mut kill_cause = KILL_CAUSE_UNKNOWN;
        if is_mp {
            let cause = if is_suicide {
                KILL_CAUSE_UNKNOWN
            } else if (victim_hit_flags & halo_net::play::KILL_FLAG_SPLATTER) != 0 {
                KILL_CAUSE_SPLATTER
            } else if (victim_hit_flags & halo_net::play::KILL_FLAG_STICKY) != 0 {
                KILL_CAUSE_GRENADE
            } else if let Some((vi, seat)) = self.biped_vehicle(killer_idx) {
                match (self.vehicles[vi].kind, seat) {
                    (vehicle::VehicleKind::Warthog, vehicle::SeatRole::Gunner) => KILL_CAUSE_TURRET,
                    (vehicle::VehicleKind::Scorpion, vehicle::SeatRole::Driver) => KILL_CAUSE_ROCKET,
                    (vehicle::VehicleKind::Banshee | vehicle::VehicleKind::Ghost, vehicle::SeatRole::Driver) => {
                        KILL_CAUSE_TURRET
                    }
                    (_, vehicle::SeatRole::Passenger)
                    | (vehicle::VehicleKind::Scorpion, vehicle::SeatRole::Gunner) => {
                        let kb = &self.bipeds[killer_idx];
                        kb.weapons[(kb.active_weapon as usize).min(1)].kind as u8
                    }
                    (_, vehicle::SeatRole::Driver) => {
                        kill_flags |= halo_net::play::KILL_FLAG_SPLATTER;
                        KILL_CAUSE_SPLATTER
                    }
                    _ => KILL_CAUSE_TURRET,
                }
            } else if {
                let kb = &self.bipeds[killer_idx];
                if self.ai[killer_idx].enabled {
                    kb.melee_cooldown >= 14
                } else {
                    let kw = kb.weapons[(kb.active_weapon as usize).min(1)].kind;
                    let kflag = self.mp_objective.is_carrying_flag(killer_idx).is_some();
                    is_in_melee_hit_window(kw, kflag, kb.melee_cooldown)
                }
            } {
                KILL_CAUSE_MELEE
            } else {
                let kb = &self.bipeds[killer_idx];
                kb.weapons[(kb.active_weapon as usize).min(1)].kind as u8
            };
            kill_cause = cause;
            let entry = KillFeedEntry {
                active: true,
                killer_name_id: if is_suicide { self.bipeds[victim_idx].name_id } else { self.bipeds[killer_idx].name_id },
                victim_name_id: self.bipeds[victim_idx].name_id,
                killer_is_player: !is_suicide && killer_idx == self.player_index,
                victim_is_player: victim_idx == self.player_index,
                killer_color: if is_suicide { self.bipeds[victim_idx].armor_color } else { self.bipeds[killer_idx].armor_color },
                victim_color: self.bipeds[victim_idx].armor_color,
                is_suicide,
                cause,
                ttl_ticks: 180,
            };
            self.push_kill_feed(entry);
            if !is_suicide && killer_idx == self.player_index && self.bipeds[killer_idx].team != victim_team {
                self.trigger_hitmarker_kind(HITMARKER_KILL);
            }
            if victim_idx == self.player_index {
                self.mp_life_streak = 0;
                self.mp_multikill_count = 0;
                self.mp_multikill_timer = 0;
                if !is_suicide {
                    self.mp_killed_by_name_id = self.bipeds[killer_idx].name_id;
                    self.mp_killed_by_ticks = 105;
                }
            }
        }

        if !is_suicide {
            let killer_team = self.bipeds[killer_idx].team;
            if killer_team != victim_team {
                self.bipeds[killer_idx].kills = self.bipeds[killer_idx].kills.saturating_add(1);
                self.bipeds[killer_idx].last_kill_flags = kill_flags;
                self.bipeds[killer_idx].current_spree = self.bipeds[killer_idx].current_spree.saturating_add(1);
                if self.bipeds[killer_idx].current_spree > self.bipeds[killer_idx].best_spree {
                    self.bipeds[killer_idx].best_spree = self.bipeds[killer_idx].current_spree;
                }
                if (kill_flags & halo_net::play::KILL_FLAG_HEADSHOT) != 0 {
                    self.bipeds[killer_idx].headshot_kills = self.bipeds[killer_idx].headshot_kills.saturating_add(1);
                }
                if (kill_flags & halo_net::play::KILL_FLAG_STICKY) != 0 || kill_cause == KILL_CAUSE_GRENADE {
                    self.bipeds[killer_idx].grenade_kills = self.bipeds[killer_idx].grenade_kills.saturating_add(1);
                }
                if (kill_flags & halo_net::play::KILL_FLAG_BACKSMACK) != 0 || kill_cause == KILL_CAUSE_MELEE {
                    self.bipeds[killer_idx].melee_kills = self.bipeds[killer_idx].melee_kills.saturating_add(1);
                }
                if (kill_flags & halo_net::play::KILL_FLAG_SPLATTER) != 0 || kill_cause == KILL_CAUSE_SPLATTER {
                    self.bipeds[killer_idx].splatter_kills = self.bipeds[killer_idx].splatter_kills.saturating_add(1);
                }
                if (kill_cause as usize) < 8 {
                    self.bipeds[killer_idx].weapon_kills[kill_cause as usize] =
                        self.bipeds[killer_idx].weapon_kills[kill_cause as usize].saturating_add(1);
                }
                let is_first_strike = (is_mp || self.firefight.active) && !self.mp_first_strike_awarded;
                if is_first_strike {
                    self.mp_first_strike_awarded = true;
                }
                if self.firefight.active && ai::is_firefight_enemy_team(victim_team) {
                    self.on_firefight_enemy_killed(
                        killer_idx,
                        victim_idx,
                        (kill_flags & halo_net::play::KILL_FLAG_HEADSHOT) != 0,
                    );
                }
                if killer_idx == self.player_index {
                    self.mp_kills = self.mp_kills.saturating_add(1);
                    if is_mp {
                        self.mp_you_killed_name_id = self.bipeds[victim_idx].name_id;
                        self.mp_you_killed_ticks = 95;
                    }
                    if is_mp || (self.firefight.active && ai::is_firefight_enemy_team(victim_team)) {
                        // 5 Halo skill medals (First Strike, Headshot, Sticky, Backsmack, Splatter)!
                        if is_first_strike {
                            self.award_skill_medal(MEDAL_FIRST_STRIKE);
                        }
                        if (kill_flags & halo_net::play::KILL_FLAG_STICKY) != 0 {
                            self.award_skill_medal(MEDAL_STICKY);
                        } else if (kill_flags & halo_net::play::KILL_FLAG_BACKSMACK) != 0 {
                            self.award_skill_medal(MEDAL_BACKSMACK);
                        } else if (kill_flags & halo_net::play::KILL_FLAG_SPLATTER) != 0 {
                            self.award_skill_medal(MEDAL_SPLATTER);
                        } else if (kill_flags & halo_net::play::KILL_FLAG_HEADSHOT) != 0 {
                            self.award_skill_medal(MEDAL_HEADSHOT);
                        }
                        // Multi-kill window (4.0s / 120 ticks): Double Kill -> Triple Kill -> Killtacular!
                        if self.mp_multikill_timer > 0 {
                            self.mp_multikill_count = self.mp_multikill_count.saturating_add(1);
                        } else {
                            self.mp_multikill_count = 1;
                        }
                        self.mp_multikill_timer = MP_MULTIKILL_WINDOW_TICKS;
                        match self.mp_multikill_count {
                            2 => {
                                self.push_mp_medal(MEDAL_DOUBLE_KILL);
                                self.queue_announcer(pack_format::SoundId::AnnDoubleKill);
                            }
                            3 => {
                                self.push_mp_medal(MEDAL_TRIPLE_KILL);
                                self.queue_announcer(pack_format::SoundId::AnnTripleKill);
                            }
                            n if n >= 4 => {
                                self.push_mp_medal(MEDAL_KILLTACULAR);
                                self.queue_announcer(pack_format::SoundId::AnnKilltacular);
                            }
                            _ => {}
                        }
                        // Consecutive life kill streak: 5 = Killing Spree, 10 = Running Riot!
                        self.mp_life_streak = self.mp_life_streak.saturating_add(1);
                        if self.mp_life_streak == 5 {
                            self.push_mp_medal(MEDAL_KILLING_SPREE);
                            self.queue_announcer(pack_format::SoundId::AnnKillingSpree);
                        } else if self.mp_life_streak == 10 {
                            self.push_mp_medal(MEDAL_RUNNING_RIOT);
                            self.queue_announcer(pack_format::SoundId::AnnRunningRiot);
                        }
                    }
                }
                if is_mp && self.mp_winner < 0 && !self.is_warmup && !self.mp_config.mode.is_objective() {
                    let mut won = false;
                    if self.mp_config.mode == pack_format::campaign::MpMode::TeamSlayer {
                        let ts = (killer_team as usize).min(1);
                        self.mp_scores[ts] = self.mp_scores[ts].saturating_add(1);
                        if self.mp_scores[ts] >= self.mp_config.score_limit {
                            self.mp_winner = ts as i8;
                            self.mp_round_end_ticks = MP_ROUND_END_HOLD_TICKS;
                            won = true;
                        }
                    } else if self.bipeds[killer_idx].kills >= self.mp_config.score_limit {
                        self.mp_winner = killer_idx as i8;
                        self.mp_round_end_ticks = MP_ROUND_END_HOLD_TICKS;
                        won = true;
                    }
                    if won {
                        self.queue_announcer(pack_format::SoundId::AnnGameOver);
                    }
                }
            }
        }

        // OpenCE `actor_stimulus.c::actor_stimulus_prop_just_killed` + species death reactions (campaign only!)
        if !is_mp && victim_idx != self.player_index {
            let threat_pos = if killer_idx < MAX_BIPEDS && self.bipeds[killer_idx].active && self.bipeds[killer_idx].team != victim_team {
                self.bipeds[killer_idx].pos
            } else {
                vpos
            };
            let threat_idx = if killer_idx < MAX_BIPEDS && self.bipeds[killer_idx].active && self.bipeds[killer_idx].team != victim_team {
                killer_idx as i16
            } else {
                -1
            };
            for oi in 0..MAX_BIPEDS {
                if oi == victim_idx || oi == self.player_index || !self.bipeds[oi].active || self.bipeds[oi].health <= 0.0 {
                    continue;
                }
                if self.bipeds[oi].team != victim_team || !self.ai[oi].enabled {
                    continue;
                }
                let dx = self.bipeds[oi].pos[0] - vpos[0];
                let dy = self.bipeds[oi].pos[1] - vpos[1];
                let dz = self.bipeds[oi].pos[2] - vpos[2];
                let d2 = dx * dx + dy * dy + dz * dz;
                // 1. Halo CE Hunter Pair-Bond Rage: killing one Hunter enrages its twin partner within 28 wu!
                if victim_ak == ai::ACTOR_HUNTER && self.ai[oi].actor_kind == ai::ACTOR_HUNTER && d2 <= 28.0 * 28.0 {
                    if !self.bipeds[oi].berserk {
                        self.bipeds[oi].berserk = true;
                        self.audio_queue.push_3d(pack_format::SoundId::HunterPain, self.bipeds[oi].pos, 1.0);
                    }
                    self.ai[oi].alert_ticks = self.ai[oi].alert_ticks.max(300);
                    self.ai[oi].last_known_pos = threat_pos;
                    if threat_idx >= 0 {
                        self.ai[oi].target_idx = threat_idx;
                    }
                    self.bipeds[oi].wake();
                    continue;
                }
                if d2 <= 14.0 * 14.0 {
                    if !self.ai[oi].seen_target {
                        self.ai[oi].last_known_pos = threat_pos;
                        self.ai[oi].lost_sight_ticks = 0;
                        if self.ai[oi].alert_ticks < 210 {
                            self.ai[oi].alert_ticks = 210;
                        }
                        if self.ai[oi].target_idx < 0 && threat_idx >= 0 {
                            self.ai[oi].target_idx = threat_idx;
                        }
                        self.bipeds[oi].wake();
                    }
                    // 2. Halo CE Grunt Leader-Death Panic (`panic_chance_leader_type_killed = 1.0` in retail actr):
                    // When a nearby Elite leader drops, Grunts without another close Elite (<6.5 wu) immediately flee!
                    if victim_ak == ai::ACTOR_ELITE && self.ai[oi].actor_kind == ai::ACTOR_GRUNT && self.ai[oi].flee_ticks == 0 {
                        let gp = self.bipeds[oi].pos;
                        let mut other_close_elite = false;
                        for ei in 0..MAX_BIPEDS {
                            if ei != victim_idx && self.bipeds[ei].active && self.bipeds[ei].health > 0.0
                                && self.bipeds[ei].team == TEAM_COVENANT && self.ai[ei].actor_kind == ai::ACTOR_ELITE
                            {
                                let ex = self.bipeds[ei].pos[0] - gp[0];
                                let ey = self.bipeds[ei].pos[1] - gp[1];
                                let ez = self.bipeds[ei].pos[2] - gp[2];
                                if ex * ex + ey * ey + ez * ez < 6.5 * 6.5 {
                                    other_close_elite = true;
                                    break;
                                }
                            }
                        }
                        if !other_close_elite {
                            self.ai[oi].flee_ticks = 165;
                            self.ai[oi].blind_panic = false;
                            self.audio_queue.push_3d(pack_format::SoundId::GruntFlee, gp, 0.90);
                        }
                    }
                }
            }
        }
    }

    pub fn active_decal_count(&self) -> usize {
        self.decals.iter().filter(|d| d.active).count()
    }

    /// Spawn a visual-only glowing plasma bolt in the 24-slot ring buffer (zero sim/net side effects).
    pub fn spawn_visual_bolt(&mut self, kind: u8, pos: [f32; 3], vel: [f32; 3], ttl_ticks: u8) {
        if ttl_ticks == 0 {
            return;
        }
        let idx = self.visual_bolt_cursor % MAX_VISUAL_BOLTS;
        self.visual_bolt_cursor = self.visual_bolt_cursor.wrapping_add(1);
        self.visual_bolts[idx] = VisualBolt {
            active: true,
            kind,
            ttl_ticks,
            pos,
            vel,
        };
    }

    /// Spawn a particle into the fixed 256-slot ring buffer (Step 3.10, never exceeds 256).
    pub fn spawn_particle(&mut self, pos: [f32; 3], vel: [f32; 3], color_abgr: u32, size: f32, ttl_ticks: u8) {
        let idx = self.particle_cursor % MAX_PARTICLES;
        self.particle_cursor = self.particle_cursor.wrapping_add(1);
        self.particles[idx] = Particle {
            active: true,
            pos,
            vel,
            color_abgr,
            size,
            ttl_ticks,
        };
    }

    /// Spawn a patrolling Covenant character (Step 3.4 & 3.7).
    pub fn spawn_enemy(
        &mut self,
        model_id: u8,
        pos: [f32; 3],
        facing: f32,
        patrol_b: Option<[f32; 3]>,
    ) -> Result<usize, PoolFull> {
        let idx = self.spawn_biped(pos, facing)?;
        let b = &mut self.bipeds[idx];
        b.model_id = model_id;
        b.anim_phase = (idx as f32) * 0.7;
        if let Some(pb) = patrol_b {
            b.has_patrol = true;
            b.patrol_a = pos;
            b.patrol_b = pb;
            b.patrol_to_b = true;
        }
        Ok(idx)
    }

    /// Phase 3 Step 3.4/3.12: Place 20 animated Covenant enemies (10 Elites + 10 Grunts)
    /// across Cryo Bay & connecting corridors of *The Pillar of Autumn* (`a10a`).
    pub fn spawn_pillar_of_autumn_20_enemies(&mut self) {
        // Coordinates inside `a10a` Cryo Bay & adjacent hallway (`x in [-53..-48], y in [-4..4], z = 0.0`)
        for i in 0..20usize {
            let row = (i / 5) as f32;
            let col = (i % 5) as f32;
            let x = -52.8 + row * 1.15;
            let y = -2.4 + col * 1.20;
            let pos = [x, y, 0.05];
            let pb = if (i % 2) == 0 {
                Some([x + 0.85, y + 0.55, 0.05])
            } else {
                None
            };
            let model_id = if (i % 2) == 0 { 3 } else { 4 }; // 3=Elite, 4=Grunt
            let _ = self.spawn_enemy(model_id, pos, core::f32::consts::PI, pb);
        }
    }

    /// Authentic Halo CE velocity-gated Motion Tracker visibility (OpenCE §6.6):
    /// moving (not crouched) OR recently firing OR seated in a moving vehicle.
    pub fn is_visible_on_radar(&self, bi: usize) -> bool {
        if bi >= MAX_BIPEDS {
            return false;
        }
        let b = &self.bipeds[bi];
        if !b.active || b.health <= 0.0 {
            return false;
        }
        let firing = b.fire_cooldown > 0 || b.fire_anim_ticks > 0;
        if b.active_camo_ticks > 0 && b.team != self.bipeds[self.player_index].team {
            return firing;
        }
        let speed_sq = b.vel[0] * b.vel[0] + b.vel[1] * b.vel[1];
        (!b.crouching && speed_sq > 0.08) || firing
    }

    /// Record a shattered `COL_FLAG_BREAKABLE` glass triangle (plus coplanar neighbor glass within 1.1 wu).
    pub fn shatter_glass_tri(&mut self, tri_idx: u32, pos: [f32; 3], tris: &[PackCollisionTri]) {
        if tri_idx == u32::MAX {
            return;
        }
        let mut added = false;
        let mut push_idx = |idx: u32| {
            let cnt = self.broken_glass_count as usize;
            for k in 0..cnt {
                if self.broken_glass[k] == idx {
                    return;
                }
            }
            if cnt < self.broken_glass.len() {
                self.broken_glass[cnt] = idx;
                self.broken_glass_count += 1;
                added = true;
            }
        };
        push_idx(tri_idx);
        // Shatter adjacent glass pane triangles sharing the same window pane
        let r_sq = 1.15f32 * 1.15f32;
        for (ti, t) in tris.iter().enumerate() {
            if (t.flags & pack_format::COL_FLAG_BREAKABLE) == 0 {
                continue;
            }
            let cx = (t.v0[0] + t.v1[0] + t.v2[0]) * (1.0 / 3.0);
            let cy = (t.v0[1] + t.v1[1] + t.v2[1]) * (1.0 / 3.0);
            let cz = (t.v0[2] + t.v1[2] + t.v2[2]) * (1.0 / 3.0);
            let dx = cx - pos[0];
            let dy = cy - pos[1];
            let dz = cz - pos[2];
            if dx * dx + dy * dy + dz * dz <= r_sq {
                push_idx(ti as u32);
            }
        }
        if added {
            for k in 0..6 {
                let ang = (k as f32) * (core::f32::consts::TAU / 6.0);
                let (sa, ca) = sim_sin_cos(ang);
                self.spawn_particle(pos, [ca * 1.4, sa * 1.4, 0.9], 0xFFF0_F8FF, 0.06, 12);
            }
            self.audio_queue.push_3d(pack_format::SoundId::BulletImpact, pos, 0.85);
        }
    }

    /// Shatter all breakable glass within explosion radius `radius`.
    pub fn shatter_glass_at(&mut self, pos: [f32; 3], radius: f32, tris: &[PackCollisionTri]) {
        self.shatter_glass_at_col(pos, radius, CollisionWorld::from_flat(tris));
    }

    /// Grid-accelerated breakable-glass shatter (queries only the 1-4 spatial cells overlapping `pos ± radius`
    /// instead of linearly scanning 60,146 BSP triangles = 3.85 MB on every grenade/rocket blast!).
    pub fn shatter_glass_at_col(&mut self, pos: [f32; 3], radius: f32, col: CollisionWorld<'_>) {
        if col.tris.is_empty() {
            return;
        }
        let r_sq = radius * radius;
        let mut hit_any: Option<u32> = None;
        let mut check_slice = |slice: &[PackCollisionTri], base_idx: usize| {
            for (off, t) in slice.iter().enumerate() {
                if (t.flags & pack_format::COL_FLAG_BREAKABLE) == 0 {
                    continue;
                }
                let cx = (t.v0[0] + t.v1[0] + t.v2[0]) * (1.0 / 3.0);
                let cy = (t.v0[1] + t.v1[1] + t.v2[1]) * (1.0 / 3.0);
                let cz = (t.v0[2] + t.v1[2] + t.v2[2]) * (1.0 / 3.0);
                let dx = cx - pos[0];
                let dy = cy - pos[1];
                let dz = cz - pos[2];
                if dx * dx + dy * dy + dz * dz <= r_sq {
                    let ti = (base_idx + off) as u32;
                    let cnt = self.broken_glass_count as usize;
                    let mut exists = false;
                    for k in 0..cnt {
                        if self.broken_glass[k] == ti { exists = true; break; }
                    }
                    if !exists && cnt < self.broken_glass.len() {
                        self.broken_glass[cnt] = ti;
                        self.broken_glass_count += 1;
                        hit_any = Some(ti);
                    }
                }
            }
        };
        if let Some(hdr) = col.header {
            let dim = hdr.grid_dim as i32;
            if dim > 0 && col.cells.len() >= (dim * dim) as usize {
                let gx0 = (((pos[0] - radius - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
                let gx1 = (((pos[0] + radius - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
                let gy0 = (((pos[1] - radius - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
                let gy1 = (((pos[1] + radius - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
                for gy in gy0..=gy1 {
                    for gx in gx0..=gx1 {
                        let cell = col.cells[(gy * dim + gx) as usize];
                        let s = cell.start as usize;
                        let e = (s + cell.count as usize).min(col.tris.len());
                        check_slice(&col.tris[s..e], s);
                    }
                }
            } else {
                check_slice(col.tris, 0);
            }
        } else {
            check_slice(col.tris, 0);
        }
        if hit_any.is_some() {
            for k in 0..6 {
                let ang = (k as f32) * (core::f32::consts::TAU / 6.0);
                let (sa, ca) = sim_sin_cos(ang);
                self.spawn_particle(pos, [ca * 1.8, sa * 1.8, 1.1], 0xFFF0_F8FF, 0.065, 14);
            }
        }
    }

    /// OpenCE C1-C5 `game_safe_to_save` check: player alive, grounded, no recent damage,
    /// no active grenades nearby, no hostile Covenant within 2.5 wu, and healthy shield/HP.
    pub fn is_safe_to_save(&self) -> bool {
        let p = &self.bipeds[self.player_index];
        if !p.active || p.health <= 30.0 || p.recent_damage_ticks > 0 || self.death_cam_ticks > 0 || self.pending_death_revert {
            return false;
        }
        if p.max_shield > 0.0 && p.shield < p.max_shield * 0.45 {
            return false;
        }
        if !p.on_ground && self.biped_vehicle(self.player_index).is_none() {
            return false;
        }
        // Reject save if any grenade (<5.5 wu) or incoming hostile bolt/needle/rocket (<4.5 wu) is near player!
        for pr in &self.projectiles {
            if !pr.active {
                continue;
            }
            let is_gren = matches!(pr.kind, ProjectileKind::FragGrenade | ProjectileKind::PlasmaGrenade);
            let is_hostile_shot = !is_gren && (pr.owner_biped as usize) != self.player_index && {
                let oi = pr.owner_biped as usize;
                oi >= MAX_BIPEDS || self.bipeds[oi].team != p.team
            };
            if !is_gren && !is_hostile_shot {
                continue;
            }
            let dx = pr.pos[0] - p.pos[0];
            let dy = pr.pos[1] - p.pos[1];
            let dz = pr.pos[2] - p.pos[2];
            let r = if is_gren { 5.5f32 } else { 4.5f32 };
            if dx * dx + dy * dy + dz * dz < r * r {
                return false;
            }
        }
        // Check hostile living actors within 4.0 wu
        for (i, b) in self.bipeds.iter().enumerate() {
            if i == self.player_index || !b.active || b.health <= 0.0 || b.team == p.team {
                continue;
            }
            let dx = b.pos[0] - p.pos[0];
            let dy = b.pos[1] - p.pos[1];
            let dz = b.pos[2] - p.pos[2];
            if dx * dx + dy * dy + dz * dz < 4.0 * 4.0 {
                return false;
            }
        }
        true
    }

    /// Keep dead corpse count bounded (max 10 dead bipeds) so PSP `MAX_BIPEDS=64` pool never starves.
    pub fn gc_corpses(&mut self) {
        const MAX_CORPSES: usize = 10;
        let mut dead_count = 0usize;
        let mut oldest_idx: Option<usize> = None;
        let mut oldest_ticks = 0u16;
        for (i, b) in self.bipeds.iter().enumerate() {
            if i == self.player_index || b.is_player || !b.active || b.health > 0.0 {
                continue;
            }
            dead_count += 1;
            if b.death_ticks >= oldest_ticks {
                oldest_ticks = b.death_ticks;
                oldest_idx = Some(i);
            }
        }
        if dead_count > MAX_CORPSES {
            if let Some(oi) = oldest_idx {
                self.bipeds[oi].active = false;
                self.ai[oi].enabled = false;
            }
        }
    }

    pub fn player(&self) -> &Biped {
        &self.bipeds[self.player_index]
    }

    fn apply_ai_commands(
        &mut self,
        commands: &[hs_vm::HsAiCmd],
        groups: groups::AiGroups<'_>,
        spawns: &[pack_format::PackSpawnPoint],
        fps: &[pack_format::PackFiringPos],
    ) {
        for &cmd in commands {
            if matches!(cmd.kind, hs_vm::HsAiCmdKind::Place) {
                if let Some(e) = groups.encounters.get(cmd.enc_idx as usize) {
                    self.spawn_encounter_squad(cmd.enc_idx, cmd.squad_idx, e, groups.squads, spawns, fps);
                }
                continue;
            }
            for bi in 0..MAX_BIPEDS {
                if bi == self.player_index || !self.bipeds[bi].active {
                    continue;
                }
                let matches = if cmd.biped_idx >= 0 {
                    bi == cmd.biped_idx as usize
                } else {
                    groups.matches(&self.bipeds[bi], cmd.enc_idx, cmd.squad_idx)
                };
                if !matches { continue; }
                match cmd.kind {
                    hs_vm::HsAiCmdKind::None | hs_vm::HsAiCmdKind::Place => {}
                    hs_vm::HsAiCmdKind::Erase => {
                        self.leave_squad(bi, groups);
                        self.bipeds[bi].active = false;
                        self.bipeds[bi].health = 0.0;
                        self.ai[bi].enabled = false;
                    }
                    hs_vm::HsAiCmdKind::Kill => {
                        self.bipeds[bi].invulnerable = false;
                        self.bipeds[bi].playfight = false;
                        self.bipeds[bi].shield = 0.0;
                        self.bipeds[bi].health = 0.0;
                        self.bipeds[bi].death_ticks = 1;
                    }
                    hs_vm::HsAiCmdKind::Migrate { dst_enc, dst_sq } => {
                        self.migrate_actor(bi, groups, dst_enc, dst_sq);
                    }
                    hs_vm::HsAiCmdKind::Braindead(v) => { self.bipeds[bi].braindead = v; }
                    hs_vm::HsAiCmdKind::Berserk(v) => { self.bipeds[bi].berserk = v; }
                    hs_vm::HsAiCmdKind::Retreat(v) => { self.bipeds[bi].retreating = v; }
                    hs_vm::HsAiCmdKind::Playfight(v) => { self.bipeds[bi].playfight = v; }
                    hs_vm::HsAiCmdKind::FollowPlayer(v) => { self.bipeds[bi].follow_player = v; }
                    hs_vm::HsAiCmdKind::Alert => {
                        self.ai[bi].alert_ticks = self.ai[bi].alert_ticks.max(360);
                        if self.ai[bi].target_idx < 0 {
                            self.ai[bi].last_known_pos = self.bipeds[self.player_index].pos;
                        }
                    }
                    hs_vm::HsAiCmdKind::MagicSeePlayers => {
                        self.ai[bi].magic_sight_player_ticks = 1800;
                        self.ai[bi].alert_ticks = self.ai[bi].alert_ticks.max(600);
                        if self.bipeds[self.player_index].team != self.bipeds[bi].team {
                            self.ai[bi].target_idx = self.player_index as i16;
                            self.ai[bi].last_known_pos = self.bipeds[self.player_index].pos;
                        }
                    }
                    hs_vm::HsAiCmdKind::MagicSeeEncounter { target_enc } => {
                        self.ai[bi].magic_sight_enc = target_enc;
                        self.ai[bi].magic_sight_enc_ticks = 1800;
                        self.ai[bi].alert_ticks = self.ai[bi].alert_ticks.max(600);
                    }
                    hs_vm::HsAiCmdKind::SetInvulnerable(v) => { self.bipeds[bi].invulnerable = v; }
                    hs_vm::HsAiCmdKind::SetVitality { hp_frac, sh_frac } => {
                        let b = &mut self.bipeds[bi];
                        b.health = (b.max_health * hp_frac).clamp(0.0, b.max_health);
                        b.shield = (b.max_shield * sh_frac).clamp(0.0, b.max_shield * 2.0);
                    }
                    hs_vm::HsAiCmdKind::AssignCommandList(cl_idx) => {
                        let b = &mut self.bipeds[bi];
                        b.cmd_list_idx = cl_idx;
                        b.cmd_step = 0;
                        b.cmd_wait_ticks = 0;
                        b.cmd_status = 3; // running
                        b.cmd_told_to_advance = false;
                        b.cmd_radius = 0.65;
                    }
                    hs_vm::HsAiCmdKind::AdvanceCommandList => {
                        // Exact ChupathingyCE `action_obey.c:1530`: latch `_obey_metadata_told_to_advance_bit`.
                        self.bipeds[bi].cmd_told_to_advance = true;
                    }
                    hs_vm::HsAiCmdKind::LoadIntoDropship { obj_name_idx } => {
                        let cur_riders = self
                            .bipeds
                            .iter()
                            .filter(|x| x.active && x.riding_obj_name_idx == obj_name_idx as i16)
                            .count();
                        if cur_riders < 8 {
                            let b = &mut self.bipeds[bi];
                            b.riding_obj_name_idx = obj_name_idx as i16;
                            b.on_ground = false;
                            b.braindead = true;
                            b.vel = [0.0; 3];
                        }
                    }
                    hs_vm::HsAiCmdKind::UnloadFromDropship { .. } => {}
                }
            }
            // Handle `vehicle_unload <cship> <seat>`: drop one riding AI biped per seat unload call!
            if let hs_vm::HsAiCmdKind::UnloadFromDropship { obj_name_idx, pos } = cmd.kind {
                for bi in 0..MAX_BIPEDS {
                    if bi == self.player_index || !self.bipeds[bi].active {
                        continue;
                    }
                    if self.bipeds[bi].riding_obj_name_idx == obj_name_idx as i16 {
                        let b = &mut self.bipeds[bi];
                        b.riding_obj_name_idx = -1;
                        b.on_ground = false;
                        b.wake();
                        b.braindead = false;
                        // Fan troops cleanly under the dropship's side bays
                        let side = if (bi & 1) == 0 { 1.4f32 } else { -1.4f32 };
                        let fwd = ((bi % 4) as f32 - 1.5) * 0.7;
                        b.pos = [pos[0] + fwd, pos[1] + side, pos[2] - 0.6];
                        b.vel = [0.0, 0.0, -0.05];
                        let drop_pos = b.pos;
                        self.ai[bi].enabled = true;
                        self.ai[bi].alert_ticks = 450;
                        self.ai[bi].home_pos = drop_pos;
                        let pp = self.bipeds[self.player_index].pos;
                        let pd2 = (pp[0] - drop_pos[0]) * (pp[0] - drop_pos[0])
                            + (pp[1] - drop_pos[1]) * (pp[1] - drop_pos[1]);
                        self.ai[bi].last_known_pos = if pd2 <= 45.0 * 45.0 { pp } else { drop_pos };
                        break;
                    }
                }
            }
        }
    }

    fn leave_squad(&mut self, bi: usize, groups: groups::AiGroups<'_>) {
        let b = &self.bipeds[bi];
        if b.health > 0.0 {
            if let Some(n) = groups.global_index(b.encounter_idx, b.squad_idx)
                .and_then(|i| self.script_vm.original_counts.get_mut(i))
            {
                *n = n.saturating_sub(1);
            }
        }
    }

    fn migrate_actor(&mut self, bi: usize, groups: groups::AiGroups<'_>, enc: i16, selector: i16) {
        let b = &self.bipeds[bi];
        if b.health <= 0.0 { return; }
        let Some(sq) = groups.destination(b, enc, selector) else { return };
        let Some(i) = groups.global_index(enc, sq) else { return };
        if i >= self.script_vm.original_counts.len() { return; }
        self.leave_squad(bi, groups);
        let count = &mut self.script_vm.original_counts[i];
        *count = count.saturating_add(1);
        self.bipeds[bi].encounter_idx = enc;
        self.bipeds[bi].squad_idx = sq;
        let e = &groups.encounters[enc as usize];
        self.ai[bi].fp_slice_start = e.firing_pos_offset;
        self.ai[bi].fp_slice_count = e.firing_pos_count;
    }

    /// Clear distant non-player AI from a previous BSP on `switch_bsp` so new encounters spawn cleanly.
    pub fn despawn_distant_ai(&mut self, max_dist_wu: f32, groups: groups::AiGroups<'_>) {
        let p = self.bipeds[self.player_index].pos;
        let max_d2 = max_dist_wu * max_dist_wu;
        for i in 0..MAX_BIPEDS {
            if i == self.player_index || !self.bipeds[i].active {
                continue;
            }
            let b = &self.bipeds[i];
            let dx = b.pos[0] - p[0];
            let dy = b.pos[1] - p[1];
            let dz = b.pos[2] - p[2];
            if dx * dx + dy * dy + dz * dz > max_d2 || b.health <= 0.0 {
                self.leave_squad(i, groups);
                self.bipeds[i].active = false;
                self.ai[i].enabled = false;
            }
        }
    }

    /// Deterministic 64-bit FNV-1a world state hash over every active biped and projectile (Steps 2.2, 2.5, 2.8).
    pub fn world_state_hash(&self) -> u64 {
        #[inline]
        fn mix(h: &mut u64, bytes: &[u8]) {
            for &b in bytes {
                *h ^= b as u64;
                *h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        #[inline]
        fn mix_f32(h: &mut u64, v: f32) {
            let bits = if v == 0.0 { 0u32 } else { v.to_bits() };
            mix(h, &bits.to_le_bytes());
        }

        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for count in &self.script_vm.original_counts {
            mix(&mut h, &count.to_le_bytes());
        }
        for (i, b) in self.bipeds.iter().enumerate() {
            if !b.active {
                continue;
            }
            mix(&mut h, &(i as u32).to_le_bytes());
            mix(&mut h, &b.encounter_idx.to_le_bytes());
            mix(&mut h, &b.squad_idx.to_le_bytes());
            for k in 0..3 { mix_f32(&mut h, b.pos[k]); }
            for k in 0..3 { mix_f32(&mut h, b.vel[k]); }
            mix_f32(&mut h, b.yaw);
            mix_f32(&mut h, b.pitch);
            mix_f32(&mut h, b.health);
            mix_f32(&mut h, b.shield);
            mix(&mut h, &[b.grenades, b.active_weapon, b.on_ground as u8, b.crouching as u8]);
            mix(&mut h, &b.weapons[0].mag_ammo.to_le_bytes());
            mix(&mut h, &b.weapons[1].mag_ammo.to_le_bytes());
            if self.ai[i].enabled {
                mix(&mut h, &[self.ai[i].behavior as u8, self.ai[i].tier as u8]);
                mix(&mut h, &self.ai[i].target_idx.to_le_bytes());
                mix(&mut h, &self.ai[i].chosen_fp.to_le_bytes());
            }
        }
        if self.script_vm.initialized {
            mix(&mut h, &self.script_vm.current_bsp.to_le_bytes());
            mix(&mut h, &[self.script_vm.cutscene.active as u8, self.script_vm.mission_won as u8]);
        }
        for (i, v) in self.vehicles.iter().enumerate() {
            if !v.active { continue; }
            mix(&mut h, &(i as u32).to_le_bytes());
            mix(&mut h, &[v.kind as u8]);
            for k in 0..3 { mix_f32(&mut h, v.pos[k]); }
            for k in 0..3 { mix_f32(&mut h, v.vel[k]); }
            mix_f32(&mut h, v.yaw);
            mix_f32(&mut h, v.pitch);
            for s in 0..3 { mix(&mut h, &v.seats[s].to_le_bytes()); }
        }
        for (i, p) in self.projectiles.iter().enumerate() {
            if !p.active {
                continue;
            }
            mix(&mut h, &(i as u32).to_le_bytes());
            for k in 0..3 { mix_f32(&mut h, p.pos[k]); }
            for k in 0..3 { mix_f32(&mut h, p.vel[k]); }
            mix(&mut h, &p.fuse_ticks.to_le_bytes());
        }
        h
    }

    /// Step the simulation by one 30 Hz tick using raw PSP pad input.
    pub fn tick_pad(&mut self, pad: InputTick, col: CollisionWorld<'_>) {
        let mut cv = self.controls.update(pad);
        let ls = if self.look_sensitivity > 0.01 { self.look_sensitivity } else { 1.0 };
        cv.look_yaw *= ls;
        cv.look_pitch *= ls * if self.invert_look_y { -1.0 } else { 1.0 };
        self.tick_controls_world(cv, col);
    }

    /// Convenience wrapper for flat triangle slices (used in unit tests).
    pub fn tick_controls(&mut self, cv: ControlValues, collision_tris: &[PackCollisionTri]) {
        self.tick_controls_world(cv, CollisionWorld::from_flat(collision_tris));
    }

    /// Step the simulation by one 30 Hz tick using normalized `ControlValues` and spatial collision.

    /// Emit appropriate 2D/3D impact, shield, pain, and death audio events (Phase 7.5).
    /// Authentic Halo CE explosive-death launch: sends the killed Spartan/biped flying through the air
    /// away from the blast center with Bungie's `stand airborne-dead` arms-flailing animation and
    /// Master Chief's iconic retail `"AAARGHHH!!"` (`sound\dialog\chief\deathviolent`) scream!
    pub fn launch_explosive_death(&mut self, victim_idx: usize, blast_pos: [f32; 3], falloff: f32, power: f32) {
        if victim_idx >= MAX_BIPEDS {
            return;
        }
        let b = &mut self.bipeds[victim_idx];
        if !b.active || b.health > 0.0 {
            return;
        }
        let dx = b.pos[0] - blast_pos[0];
        let dy = b.pos[1] - blast_pos[1];
        let d_xy = sqrtf_approx(dx * dx + dy * dy);
        let (nx, ny) = if d_xy > 0.08 {
            (dx / d_xy, dy / d_xy)
        } else {
            // Blast directly underfoot: launch dramatically backwards opposite facing!
            let (sy, cy) = sim_sin_cos(b.yaw);
            (-cy, -sy)
        };
        // Calibrated to retail Xbox Halo CE `damage.c:1036-1042` (`jpt!.instantaneous_acceleration`
        // * `cyborg_mp.acceleration_scale = 0.70`, `direction.k += 0.45`):
        // - Frag / Plasma Grenade (`inst_accel = 4.0`): ~2.0–3.2 wu flight distance, ~0.6–0.85 wu arc height.
        // - Rocket / Scorpion / Vehicle blast (`inst_accel = 6.0`): ~3.8–4.5 wu flight distance, ~1.1 wu arc height.
        let f = falloff.clamp(0.20, 1.0);
        let p = power.clamp(0.75, 1.45);
        let horiz_spd = (1.65 + 1.55 * f) * p;
        let up_spd = (1.95 + 1.35 * f) * p;
        b.vel[0] = nx * horiz_spd;
        b.vel[1] = ny * horiz_spd;
        b.vel[2] = up_spd;
        b.on_ground = false;
        b.death_flying = true;
        b.death_bounced = false;
        b.anim_clip = pack_format::ANIM_CLIP_AIRBORNE_DEAD;
        b.anim_phase = 0.0;
        b.yaw = lib_atan2(-ny, -nx);
        b.wake();

        let local = b.is_player && victim_idx == self.player_index;
        let is_spartan = b.model_id == 14 || self.ai[victim_idx].actor_kind == ai::ACTOR_SPARTAN_BOT;
        let pos = b.pos;
        if local {
            self.audio_queue.push_2d(pack_format::SoundId::ChiefDeathViolent, 1.0);
        } else if is_spartan {
            self.audio_queue.push_3d(pack_format::SoundId::ChiefDeathViolent, pos, 1.0);
        }
    }

    pub fn emit_damage_audio(&mut self, target_idx: usize, prev_shield: f32, prev_hp: f32) {
        if target_idx >= MAX_BIPEDS {
            return;
        }
        let b = &self.bipeds[target_idx];
        let pos = b.pos;
        if b.is_player && target_idx == self.player_index {
            if prev_shield > 0.0 && b.shield <= 0.0 {
                self.audio_queue.push_2d(pack_format::SoundId::ShieldDepleted, 0.95);
            } else if prev_shield > b.shield {
                self.audio_queue.push_2d(pack_format::SoundId::ShieldHit, 0.85);
            }
            if prev_hp > 0.0 && b.health <= 0.0 && !b.death_flying {
                self.audio_queue.push_2d(pack_format::SoundId::ChiefDeathQuiet, 0.96);
            }
            return;
        }
        let b_team = b.team;
        let died = prev_hp > 0.0 && b.health <= 0.0;
        let shield_broke = prev_shield > 0.0 && b.shield <= 0.0;
        if shield_broke {
            // Authentic Halo CE: other players/bots/Elites emit ONLY an external 3D distance-attenuated shield pop,
            // never the local player's 2D helmet HUD visor depletion alarm!
            self.audio_queue.push_3d(pack_format::SoundId::ShieldPopExt, pos, 0.85);
            let burst_col = if b.model_id == 14 { 0xFF48_DCFF } else { 0xFFFF_F098 };
            for k in 0..6 {
                let ang = (k as f32) * (core::f32::consts::TAU / 6.0);
                let (sa, ca) = sim_sin_cos(ang);
                self.spawn_particle(
                    [pos[0] + ca * 0.22, pos[1] + sa * 0.22, pos[2] + 0.48],
                    [ca * 1.9, sa * 1.9, 1.4],
                    burst_col,
                    0.09,
                    12,
                );
            }
        }
        // A remote human can have team index 1 and no AI record. Keep
        // campaign dialogue and NPC drops out of a two-player round.
        if self.bipeds[target_idx].is_player {
            if died && !self.bipeds[target_idx].death_flying {
                self.audio_queue.push_3d(pack_format::SoundId::ChiefDeathQuiet, pos, 0.90);
            }
            return;
        }
        if died {
            let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id);
            let ak = self.ai[target_idx].actor_kind;
            let wk = self.ai[target_idx].weapon_kind;
            if !is_mp
                && ak != ai::ACTOR_SPARTAN_BOT
                && ai::is_firefight_enemy_team(b_team)
                && !self.ai[target_idx].flood_resurrected
                && !self.ai[target_idx].flood_disarmed
            {
                self.spawn_enemy_weapon_drop(pos, ak, wk);
            }
            if !is_mp
                && !self.firefight.active
                && !pack_format::campaign::MpMatchConfig::is_firefight_mission(self.script_vm.mission_id)
                && ak != ai::ACTOR_SPARTAN_BOT
                && !self.audio_queue.dialog_combat_played
                && b_team == TEAM_COVENANT
            {
                self.audio_queue.dialog_combat_played = true;
                self.audio_queue.script_sound_impulse_start(pack_format::SoundId::DialogCombat, None, 0.9);
            }
            match self.ai[target_idx].actor_kind {
                ai::ACTOR_ELITE => self.audio_queue.push_3d(pack_format::SoundId::EliteDeath, pos, 0.98),
                ai::ACTOR_GRUNT => self.audio_queue.push_3d(pack_format::SoundId::GruntDeath, pos, 0.95),
                ai::ACTOR_JACKAL => self.audio_queue.push_3d(pack_format::SoundId::JackalDeath, pos, 0.95),
                ai::ACTOR_HUNTER => self.audio_queue.push_3d(pack_format::SoundId::HunterDeath, pos, 1.0),
                ai::ACTOR_FLOOD_COMBAT_HUMAN | ai::ACTOR_FLOOD_COMBAT_ELITE => {
                    self.audio_queue.push_3d(pack_format::SoundId::FloodCombatDeath, pos, 0.98);
                }
                ai::ACTOR_FLOOD_CARRIER => {
                    if !self.ai[target_idx].carrier_detonated {
                        self.audio_queue.push_3d(pack_format::SoundId::FloodCarrierPop, pos, 1.0);
                    }
                }
                ai::ACTOR_FLOOD_INFECTION => {
                    self.audio_queue.push_3d(pack_format::SoundId::FloodInfectionPop, pos, 0.92);
                }
                ai::ACTOR_SPARTAN_BOT => {
                    if !self.bipeds[target_idx].death_flying {
                        self.audio_queue.push_3d(pack_format::SoundId::ChiefDeathQuiet, pos, 0.90);
                    }
                }
                _ => self.audio_queue.push_3d(pack_format::SoundId::MarinePain, pos, 0.85),
            }
        } else {
            let hp_hit = prev_hp > self.bipeds[target_idx].health + 0.01;
            let shield_hit = prev_shield > self.bipeds[target_idx].shield + 0.01;
            let emit_pain = shield_broke
                || (hp_hit && ((self.tick_count & 3) == 0 || self.bipeds[target_idx].hit_flash_ticks == 0 || ((self.tick_count.wrapping_add(target_idx as u32)) % 3) == 0))
                || (shield_hit && (self.bipeds[target_idx].hit_flash_ticks >= 14 || (self.tick_count & 3) == 0));
            if emit_pain {
                match self.ai[target_idx].actor_kind {
                    ai::ACTOR_ELITE => self.audio_queue.push_3d(pack_format::SoundId::ElitePain, pos, 0.88),
                    ai::ACTOR_GRUNT => self.audio_queue.push_3d(pack_format::SoundId::GruntPain, pos, 0.82),
                    ai::ACTOR_JACKAL => self.audio_queue.push_3d(pack_format::SoundId::JackalPain, pos, 0.85),
                    ai::ACTOR_HUNTER => self.audio_queue.push_3d(pack_format::SoundId::HunterPain, pos, 0.92),
                    ai::ACTOR_FLOOD_COMBAT_HUMAN | ai::ACTOR_FLOOD_COMBAT_ELITE | ai::ACTOR_FLOOD_CARRIER => {
                        self.audio_queue.push_3d(pack_format::SoundId::FloodCombatPain, pos, 0.88);
                    }
                    ai::ACTOR_FLOOD_INFECTION => {}
                    _ => self.audio_queue.push_3d(pack_format::SoundId::MarinePain, pos, 0.72),
                }
            }
        }
    }

    #[inline(never)]
    pub fn tick_controls_world(&mut self, cv: ControlValues, col_in: CollisionWorld<'_>) {
        if self.mp_winner >= 0 {
            // Freeze combat & movement cleanly while showing the post-game leaderboard countdown.
            self.audio_queue.clear_tick();
            self.step_announcer_and_mp_hud();
            self.last_shot_hit = false;
            self.aim_assist_active = false;
            self.last_damage_ticks = self.last_damage_ticks.saturating_sub(1);
            self.teleport_flash_ticks = self.teleport_flash_ticks.saturating_sub(1);
            self.reticle_hover_hold_ticks = 0;
            self.reticle_hover_alpha = (self.reticle_hover_alpha - 0.12).max(0.0);
            self.tick_count = self.tick_count.wrapping_add(1);
            return;
        }
        let bg_copy = self.broken_glass;
        let bg_cnt = self.broken_glass_count as usize;
        let col = col_in.with_broken_glass(&bg_copy[..bg_cnt]);
        self.audio_queue.clear_tick();
        self.step_announcer_and_mp_hud();
        if pack_format::campaign::MpMatchConfig::is_campaign_mission(self.script_vm.mission_id)
            && !self.firefight.active
            && !self.hs_vm.loaded
        {
            if self.tick_count == 1 && !self.audio_queue.music_playing {
                self.audio_queue.script_sound_looping_start(pack_format::SoundId::MusicLoop, 0.55);
            }
            if self.tick_count == 30 && !self.audio_queue.dialog_intro_played {
                self.audio_queue.dialog_intro_played = true;
                self.audio_queue.script_sound_impulse_start(pack_format::SoundId::DialogIntro, None, 0.95);
            }
        }
        self.last_shot_hit = false;
        self.aim_assist_active = false;
        self.last_damage_ticks = self.last_damage_ticks.saturating_sub(1);
        self.teleport_flash_ticks = self.teleport_flash_ticks.saturating_sub(1);

        // 0. Phase 6: Step vehicles (enter/exit, Warthog driving/turret/AI gunner, Banshee flight, dropships)
        self.step_vehicles(cv, col);
        let player_in_vehicle = self.biped_vehicle(self.player_index).is_some();

        // 1. Apply player controls to player biped (OpenCE 92-tick orbiting death camera + auto-revert!)
        let pi = self.player_index;
        if self.bipeds[pi].active && self.bipeds[pi].health <= 0.0 {
            self.bipeds[pi].scoped = false;
            self.bipeds[pi].zoom_level = 0;
            if !self.bipeds[pi].death_flying {
                self.bipeds[pi].vel[0] *= 0.6;
                self.bipeds[pi].vel[1] *= 0.6;
            }
            if self.death_cam_ticks == 0 {
                self.death_cam_yaw = self.bipeds[pi].yaw + core::f32::consts::PI;
            }
            self.death_cam_ticks = self.death_cam_ticks.saturating_add(1);
            self.death_cam_yaw += 0.022; // smooth 3rd-person orbit over ~3.07s
            self.respawn_timer = 92u16.saturating_sub(self.death_cam_ticks);
            let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id);
            if (is_mp || self.firefight.active) && matches!(self.respawn_timer, 90 | 60 | 30) {
                self.audio_queue.push_2d(pack_format::SoundId::RespawnCountdown, 0.92);
            }
            if self.death_cam_ticks >= 92 {
                if self.firefight.active {
                    self.mp_life_streak = 0;
                    if self.firefight.bonus_round {
                        // ODST / Reach Bonus Round: deaths never deduct a life!
                        self.audio_queue.push_2d(pack_format::SoundId::PlayerRespawn, 0.92);
                    } else if self.firefight.lives > 0 {
                        self.firefight.lives -= 1;
                        if self.firefight.lives == 0 {
                            self.firefight.trigger_banner(firefight::FF_BANNER_LAST_LIFE, 120);
                        }
                        self.audio_queue.push_2d(pack_format::SoundId::PlayerRespawn, 0.92);
                    } else {
                        self.firefight.game_over = true;
                        self.firefight.trigger_banner(firefight::FF_BANNER_GAME_OVER, 300);
                        self.queue_announcer(pack_format::SoundId::AnnGameOver);
                        self.death_cam_ticks = 92;
                        self.respawn_timer = 0;
                        self.integrate_world(
                            col,
                            Some(ControlValues::default()),
                            [false; halo_net::play::MAX_PLAYERS],
                            None,
                            multiplayer::BulletTargets::default(),
                        );
                        self.step_firefight(col);
                        return;
                    }
                } else if !is_mp {
                    self.pending_death_revert = true;
                } else {
                    self.audio_queue.push_2d(pack_format::SoundId::PlayerRespawn, 0.92);
                }
                self.death_cam_ticks = 0;
                self.spectate_target = None;
                self.respawn_timer = 0;
                let b = &mut self.bipeds[pi];
                b.pos = self.spawn_pos;
                b.vel = [0.0; 3];
                b.death_flying = false;
                b.death_bounced = false;
                b.yaw = self.spawn_facing;
                b.pitch = 0.0;
                b.health = b.max_health.max(75.0);
                b.shield = b.max_shield.max(75.0);
                b.shield_delay_ticks = 0;
                b.recent_damage_ticks = 0;
                b.grenades = 2;
                b.plasma_grenades = b.plasma_grenades.max(2);
                let m0 = Biped::weapon_spec_for(b.weapons[0].kind).mag_size;
                let m1 = Biped::weapon_spec_for(b.weapons[1].kind).mag_size;
                b.weapons[0].mag_ammo = m0;
                b.weapons[1].mag_ammo = m1;
                if self.firefight.active {
                    // ODST / Reach Firefight respawn: ensure player never respawns with 0 reserve ammo
                    b.weapons[0].reserve_ammo = b.weapons[0].reserve_ammo.max(m0.saturating_mul(2));
                    b.weapons[1].reserve_ammo = b.weapons[1].reserve_ammo.max(m1.saturating_mul(2));
                    if self.script_vm.mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
                        b.flashlight = true;
                    }
                }
                b.reload_timer = 0;
                b.shotgun_reload_stage = 0;
                b.shotgun_reload_was_empty = false;
                b.hit_flash_ticks = 0;
                b.plasma_heat = 0.0;
                b.plasma_overheated = false;
                b.plasma_charge = 0.0;
            }
        } else if self.bipeds[pi].active && !player_in_vehicle {
            self.death_cam_ticks = 0;
            self.spectate_target = None;
            let b = &mut self.bipeds[pi];
            let (dyaw, dpitch) = b.apply_look(cv, self.hs_vm.invert_pitch);
            self.hs_vm.record_player_input(
                dyaw,
                dpitch,
                cv.fire,
                cv.throw_grenade,
                cv.use_action || cv.reload || (self.fp_weapon.unarmed && cv.change_weapon),
                cv.jump,
                cv.melee || cv.crouch,
            );
            let unarmed = self.fp_weapon.unarmed;
            let carrying_flag_before = self.mp_objective.is_carrying_objective_weapon(pi);
            if carrying_flag_before && cv.change_weapon {
                self.drop_carried_flag(pi, Some(col));
            }
            let carrying_flag = self.mp_objective.is_carrying_objective_weapon(pi);
            let b = &mut self.bipeds[pi];
            if unarmed || carrying_flag {
                b.scoped = false;
                b.zoom_level = 0;
            }

            let swapped_weapons = (cv.change_weapon && !unarmed && !carrying_flag_before).then(|| b.change_slot());
            // Authentic Halo CE multi-stage scope zoom (never available while unarmed in Cryo Bay!):
            // - SRS99C-S2 AM Sniper Rifle: 1x (0) -> 2x (1) -> 10x (2) -> 1x (0)
            // - M6D Pistol: 1x (0) -> 2x (1) -> 1x (0)
            // - Assault Rifle / Plasma Rifle / Plasma Pistol: no scope
            if cv.scope_zoom && !unarmed {
                match b.weapons[b.active_weapon as usize].kind {
                    WeaponKind::SniperRifle => {
                        b.zoom_level = (b.zoom_level + 1) % 3;
                        b.scoped = b.zoom_level > 0;
                    }
                    WeaponKind::Pistol | WeaponKind::RocketLauncher => {
                        b.zoom_level = if b.zoom_level == 0 { 1 } else { 0 };
                        b.scoped = b.zoom_level > 0;
                    }
                    _ => {
                        b.zoom_level = 0;
                        b.scoped = false;
                    }
                }
            }
            // SELECT is reserved for the scoreboard in bot matches.
            let mut toggled_flashlight = false;
            if cv.flashlight && !pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id) {
                b.flashlight = !b.flashlight;
                toggled_flashlight = true;
            }

            let walk_allowed = (!self.hs_vm.loaded || self.hs_vm.input_enabled) && !self.hs_vm.player_in_cryotube;
            let (sy, cy) = b.apply_movement(
                cv, &self.gameplay, walk_allowed,
                &mut self.player_coyote_ticks, &mut self.player_jump_buf_ticks,
            );

            b.melee_cooldown = b.melee_cooldown.saturating_sub(1);
            if toggled_flashlight {
                self.audio_queue.push_2d(pack_format::SoundId::AssaultRifleDryFire, 0.55);
            }
            if let Some((old, new)) = swapped_weapons {
                self.fp_weapon.on_weapon_swap(old, new);
            }
            let _ = self.tick_pending_flag_melee(pi, col);
            let eye = self.bipeds[pi].eye_pos();
            let mut ranged_cv = cv;
            if carrying_flag {
                ranged_cv.fire = false;
                // Retail `weapons\flag\flag.weap`: `_weapon_prevents_grenade_throwing_bit` (0x40).
                ranged_cv.throw_grenade = false;
            }
            let aim_dir = self.player_ranged(pi, ranged_cv, col, (sy, cy), None, multiplayer::Targets::default()).aim_dir;

            self.player_grenade(pi, ranged_cv, eye, col, true);

            if cv.melee || (carrying_flag && cv.fire) { let _ = self.player_melee(pi, eye, aim_dir, col); }
        } else if self.bipeds[pi].active && player_in_vehicle {
            self.death_cam_ticks = 0;
            self.spectate_target = None;
            if self.seat_allows_handheld_weapons(pi) {
                // Warthog passengers and Scorpion tread riders can aim, scope, shoot, and throw grenades!
                let unarmed = self.fp_weapon.unarmed;
                let carrying_flag = self.mp_objective.is_carrying_objective_weapon(pi);
                {
                    let b = &mut self.bipeds[pi];
                    b.melee_cooldown = b.melee_cooldown.saturating_sub(1);
                    b.melee_hit_delay = 0;
                    b.melee_hit_is_flag = false;
                    if unarmed || carrying_flag {
                        b.scoped = false;
                        b.zoom_level = 0;
                    } else if cv.scope_zoom {
                        match b.weapons[b.active_weapon as usize].kind {
                            WeaponKind::SniperRifle => {
                                b.zoom_level = (b.zoom_level + 1) % 3;
                                b.scoped = b.zoom_level > 0;
                            }
                            WeaponKind::Pistol | WeaponKind::RocketLauncher => {
                                b.zoom_level = if b.zoom_level == 0 { 1 } else { 0 };
                                b.scoped = b.zoom_level > 0;
                            }
                            _ => {
                                b.zoom_level = 0;
                                b.scoped = false;
                            }
                        }
                    }
                }
                let eye = self.bipeds[pi].eye_pos();
                let (sy, cy) = sim_sin_cos(self.bipeds[pi].yaw);
                let mut ranged_cv = cv;
                ranged_cv.reload = false;
                if carrying_flag {
                    ranged_cv.fire = false;
                    ranged_cv.throw_grenade = false;
                }
                let _ = self.player_ranged(pi, ranged_cv, col, (sy, cy), None, multiplayer::Targets::default());
                self.player_grenade(pi, ranged_cv, eye, col, true);
            } else {
                let b = &mut self.bipeds[pi];
                b.scoped = false;
                b.zoom_level = 0;
                b.melee_cooldown = b.melee_cooldown.saturating_sub(1);
                b.melee_hit_delay = 0;
                b.melee_hit_is_flag = false;
            }
        }

        self.integrate_world(col, Some(cv), [false; halo_net::play::MAX_PLAYERS], None, multiplayer::BulletTargets::default());
        if self.firefight.active {
            self.step_firefight(col);
        }
    }

    fn player_sound(&mut self, pi: usize, id: pack_format::SoundId, volume: f32) {
        if pi == self.player_index {
            self.audio_queue.push_2d(id, volume);
        } else {
            self.audio_queue.push_3d(id, self.bipeds[pi].pos, volume);
        }
    }

    fn play_reload_sound(&mut self, pi: usize, kind: WeaponKind) {
        let id = match kind {
            WeaponKind::Pistol => pack_format::SoundId::PistolReload,
            WeaponKind::Shotgun => pack_format::SoundId::ShotgunReload,
            _ => pack_format::SoundId::AssaultRifleReload,
        };
        self.player_sound(pi, id, 0.8);
    }

    fn play_fire_sound(&mut self, pi: usize, wkind: WeaponKind, emp_release_fire: bool) {
        let fsid = match wkind {
            WeaponKind::Pistol => pack_format::SoundId::PistolFire,
            WeaponKind::PlasmaRifle => pack_format::SoundId::PlasmaRifleFire,
            WeaponKind::PlasmaPistol => pack_format::SoundId::PlasmaPistolFire,
            WeaponKind::SniperRifle => pack_format::SoundId::SniperFire,
            WeaponKind::Needler => pack_format::SoundId::NeedlerFire,
            WeaponKind::RocketLauncher => pack_format::SoundId::RocketFire,
            WeaponKind::Shotgun => pack_format::SoundId::ShotgunFire,
            WeaponKind::AssaultRifle => pack_format::SoundId::AssaultRifleFire,
        };
        let volume = if emp_release_fire || matches!(wkind, WeaponKind::RocketLauncher | WeaponKind::Shotgun) { 1.0 } else { 0.92 };
        self.player_sound(pi, fsid, volume);
    }

    // Both modes use the same collision, timing, inventory and scoring code.
    // Duels have per-seat footsteps. Offline play has one local footstep clock.
    #[inline(never)]
    fn player_ranged(&mut self, pi: usize, cv: ControlValues, col: CollisionWorld<'_>,
                     (sy, cy): (f32, f32), mut effects: Option<&mut Effects>, targets: multiplayer::Targets) -> RangedStep {
        let offline = effects.is_none();
        let mut result = RangedStep::default();
        if self.bipeds[pi].active && self.bipeds[pi].health > 0. {
            let local = pi == self.player_index;
            let unarmed = local && self.fp_weapon.unarmed;
            let b = &mut self.bipeds[pi];
            // Reload handling
            let spec = b.current_weapon_spec();
            let wslot = &mut b.weapons[b.active_weapon as usize];
            let auto_reload = cv.fire && wslot.mag_ammo == 0;
            let mut started_reload: Option<(WeaponKind, bool)> = None;
            let mut shotgun_shell_fx = false;
            let mut shotgun_exit_fx: Option<bool> = None;
            if (cv.reload || auto_reload) && b.reload_timer == 0 && b.melee_cooldown == 0 && wslot.mag_ammo < spec.mag_size && wslot.reserve_ammo > 0 {
                let was_empty = wslot.mag_ammo == 0;
                if wslot.kind == WeaponKind::Shotgun {
                    // Authentic Halo CE M90 Shotgun shell-by-shell reload:
                    // Enter (15f) -> Loop (12f per shell, +1 mag / -1 reserve) -> ExitFull (24f) or ExitEmpty (42f)
                    b.shotgun_reload_stage = 1;
                    b.shotgun_reload_was_empty = was_empty;
                    b.reload_timer = 15;
                } else {
                    b.shotgun_reload_stage = 0;
                    b.shotgun_reload_was_empty = false;
                    b.reload_timer = if was_empty && wslot.kind == WeaponKind::Pistol {
                        67
                    } else if was_empty && wslot.kind == WeaponKind::SniperRifle {
                        90
                    } else if was_empty && wslot.kind == WeaponKind::RocketLauncher {
                        125
                    } else {
                        spec.reload_ticks
                    };
                }
                b.weapon_bloom = 0.0;
                b.zoom_level = 0;
                b.scoped = false;
                started_reload = Some((wslot.kind, was_empty));
            }
            // Shoot-to-cancel reload: pulling Fire mid-reload with rounds in the magazine
            // (including mid-Shotgun shell-by-shell reload once >=1 shell is loaded!)
            // immediately cancels the reload and lets the player fire right away!
            if cv.fire && b.reload_timer > 0 && !unarmed && wslot.mag_ammo > 0 {
                b.reload_timer = 0;
                b.shotgun_reload_stage = 0;
                b.shotgun_reload_was_empty = false;
            }
            if b.reload_timer > 0 {
                b.reload_timer -= 1;
                if b.reload_timer == 0 {
                    if wslot.kind == WeaponKind::Shotgun && b.shotgun_reload_stage != 0 {
                        match b.shotgun_reload_stage {
                            1 => {
                                // Enter finished -> load first shell (12f)
                                if wslot.mag_ammo < spec.mag_size && wslot.reserve_ammo > 0 {
                                    b.shotgun_reload_stage = 2;
                                    b.reload_timer = 12;
                                    shotgun_shell_fx = true;
                                } else {
                                    b.shotgun_reload_stage = 0;
                                    b.shotgun_reload_was_empty = false;
                                }
                            }
                            2 => {
                                // One shell finished inserting -> +1 mag / -1 reserve
                                if wslot.mag_ammo < spec.mag_size && wslot.reserve_ammo > 0 {
                                    wslot.mag_ammo += 1;
                                    wslot.reserve_ammo -= 1;
                                }
                                if wslot.mag_ammo < spec.mag_size && wslot.reserve_ammo > 0 {
                                    // More shells needed -> loop another 12f shell insert!
                                    b.reload_timer = 12;
                                    shotgun_shell_fx = true;
                                } else {
                                    // Tube full or reserve empty -> play ExitEmpty (42f pump) or ExitFull (24f)
                                    let was_empty = b.shotgun_reload_was_empty;
                                    b.shotgun_reload_stage = if was_empty { 4 } else { 3 };
                                    b.reload_timer = if was_empty { 42 } else { 24 };
                                    shotgun_exit_fx = Some(was_empty);
                                }
                            }
                            _ => {
                                // ExitFull / ExitEmpty finished -> ready to fire!
                                b.shotgun_reload_stage = 0;
                                b.shotgun_reload_was_empty = false;
                            }
                        }
                    } else {
                        let needed = spec.mag_size.saturating_sub(wslot.mag_ammo);
                        let take = needed.min(wslot.reserve_ammo);
                        wslot.mag_ammo += take;
                        wslot.reserve_ammo -= take;
                        b.shotgun_reload_stage = 0;
                        b.shotgun_reload_was_empty = false;
                    }
                }
            }
            if b.fire_cooldown > 0 {
                b.fire_cooldown -= 1;
            }
            let player_moving_ground = b.on_ground && (b.vel[0] * b.vel[0] + b.vel[1] * b.vel[1]) > 0.35;
            let player_pos_now = b.pos;
            let dryfire_now = cv.fire && b.fire_cooldown == 0 && b.reload_timer == 0 && b.melee_cooldown == 0 && b.weapons[b.active_weapon as usize].mag_ammo == 0 && b.weapons[b.active_weapon as usize].reserve_ammo == 0;

            // Step 2.9: Aim assist pull toward nearest non-player biped inside weapon cone
            let wkind = b.weapons[b.active_weapon as usize].kind;
            let eye = b.eye_pos();
            let player_team = b.team;
            let (sp, cp) = sim_sin_cos(b.pitch);
            let mut aim_dir = [cy * cp, sy * cp, sp];
            let max_angle = match self.aim_assist_mode {
                controls::AimAssistMode::Off => 0.0,
                controls::AimAssistMode::Original => spec.tag_aim_assist_rad,
                controls::AimAssistMode::Psp => {
                    if self.psp_aim_assist_override {
                        spec.psp_aim_assist_rad
                    } else {
                        spec.tag_aim_assist_rad
                    }
                }
            };
            let eff_angle = if wkind == WeaponKind::SniperRifle {
                // Authentic Halo CE Sniper optical zoom: super-tight RRR highlight cone inside 2x/10x scope!
                match b.zoom_level {
                    2 => max_angle * 0.14, // ~0.12 deg inside 10x inner scope circle
                    1 => max_angle * 0.28, // ~0.24 deg inside 2x/5x inner scope circle
                    _ => max_angle,
                }
            } else {
                match b.zoom_level {
                    2 => max_angle * 0.35,
                    1 => max_angle * 0.50,
                    _ => max_angle,
                }
            };
            // Exact Halo CE Red Reticle Range (RRR) & outer auto-aim cutoff (Bungie `aim_assist.c:142-193`
            // & `hud_weapon.c:779`):
            // - Reticle turns RED (`aim_assist_active = true`) ONLY when target is inside `eff_rrr`
            //   (`0.5 * autoaim_range_wu * zoom_mag`, capped by `spec.range_wu`) AND inside `eff_angle`.
            // - Between `eff_rrr` and `eff_autoaim_range`, reticle stays BLUE while bullet magnetism
            //   attenuates linearly `1.0 -> 0.0`. Beyond `eff_autoaim_range`, magnetism is `0.0`!
            let eff_rrr = spec.red_reticle_range_wu(b.zoom_level);
            let eff_autoaim_range = spec.effective_autoaim_range_wu(b.zoom_level);
            let reticle_angle = if max_angle > 0.0 { eff_angle } else { 0.038 };
            let min_cos = 1.0 - 0.5 * reticle_angle * reticle_angle;
            // (target_idx, target_dir, dot, dist_attenuation)
            let mut best_target: Option<(usize, [f32; 3], f32, f32)> = None;
            let scan_range = eff_autoaim_range.max(eff_rrr);
            if scan_range > 0.1 {
                for (ti, tb) in self.bipeds.iter().enumerate() {
                    if ti == pi || !tb.active || tb.health <= 0.0 || tb.team == player_team || tb.active_camo_ticks > 0 {
                        continue;
                    }
                    // Precision headshot weapons (Sniper Rifle & M6D Pistol) check BOTH per-species head and chest
                    // so Grunts (+0.40/+0.26) & Spartans/Elites (+0.57/+0.42) aim-assist onto their actual body!
                    let pose = targets.pose(ti, tb);
                    let (_, _, _, _, chest_off, head_off) = tb.hit_capsule_at(pose.crouching);
                    let z_offs: [f32; 2] = if matches!(wkind, WeaponKind::SniperRifle | WeaponKind::Pistol) {
                        [head_off, chest_off]
                    } else {
                        [chest_off, chest_off]
                    };
                    let n_pts = if matches!(wkind, WeaponKind::SniperRifle | WeaponKind::Pistol) { 2 } else { 1 };
                    for zi in 0..n_pts {
                        let tcenter = [pose.pos[0], pose.pos[1], pose.pos[2] + z_offs[zi]];
                        let dx = tcenter[0] - eye[0];
                        let dy = tcenter[1] - eye[1];
                        let dz = tcenter[2] - eye[2];
                        let dist = sqrtf_approx(dx * dx + dy * dy + dz * dz);
                        if dist < 0.1 || dist >= scan_range {
                            continue;
                        }
                        let dir = [dx / dist, dy / dist, dz / dist];
                        let d = dir[0] * aim_dir[0] + dir[1] * aim_dir[1] + dir[2] * aim_dir[2];
                        if d >= min_cos {
                            let dist_atten = if dist <= eff_rrr {
                                1.0
                            } else if eff_autoaim_range > eff_rrr + 0.01 {
                                ((eff_autoaim_range - dist) / (eff_autoaim_range - eff_rrr)).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            let better = match best_target {
                                None => true,
                                Some((_, _, bd, ba)) => {
                                    dist_atten > ba + 1e-4 || ((dist_atten - ba).abs() <= 1e-4 && d > bd)
                                }
                            };
                            if better {
                                // Full cover occlusion check: don't highlight or magnetize enemies behind buildings, rocks, trees, doors or vehicles!
                                if !self.raycast_all_blocked(eye, dir, (dist - 0.25).max(0.05), col) {
                                    best_target = Some((ti, dir, d, dist_atten));
                                }
                            }
                        }
                    }
                }
            }
            if let Some((_ti, target_dir, _, dist_atten)) = best_target {
                if dist_atten >= 1.0 - 1e-4 {
                    result.assisted = true;
                }
                if spec.bend_magnetism && max_angle > 0.0 {
                    if dist_atten >= 1.0 - 1e-4 {
                        // Full Red Reticle Range magnetism snaps cleanly inside weapon cone
                        aim_dir = target_dir;
                    } else if dist_atten > 0.0 {
                        // Outer soft-attenuation zone (Bungie `aim_assist.c:622`): partial blend while reticle stays BLUE
                        let blend = dist_atten * 0.65;
                        let bx = aim_dir[0] + (target_dir[0] - aim_dir[0]) * blend;
                        let by = aim_dir[1] + (target_dir[1] - aim_dir[1]) * blend;
                        let bz = aim_dir[2] + (target_dir[2] - aim_dir[2]) * blend;
                        let bl = sqrtf_approx(bx * bx + by * by + bz * bz).max(1e-5);
                        aim_dir = [bx / bl, by / bl, bz / bl];
                    }
                }
            }
            // Classic Halo CE Red Reticle on occupied enemy vehicles (Warthog/Ghost/Scorpion/Banshee)
            // within weapon Red Reticle Range (0 FPS cost — pure visual reticle cue, zero bullet bending).
            if !result.assisted && eff_rrr > 0.1 {
                for v in &self.vehicles {
                    if !v.active || v.health <= 0.0 {
                        continue;
                    }
                    let has_enemy = v.seats.iter().any(|&si| {
                        si >= 0 && (si as usize) < MAX_BIPEDS && {
                            let occ = &self.bipeds[si as usize];
                            occ.active && occ.health > 0.0 && occ.team != player_team
                        }
                    });
                    if !has_enemy {
                        continue;
                    }
                    let veh_r = match v.kind {
                        vehicle::VehicleKind::Scorpion => 2.15f32,
                        vehicle::VehicleKind::Warthog => 1.55f32,
                        vehicle::VehicleKind::Banshee => 1.45f32,
                        vehicle::VehicleKind::Ghost => 1.25f32,
                        _ => 1.80f32,
                    };
                    let vcenter = [v.pos[0], v.pos[1], v.pos[2] + 0.65];
                    let dx = vcenter[0] - eye[0];
                    let dy = vcenter[1] - eye[1];
                    let dz = vcenter[2] - eye[2];
                    let dist = sqrtf_approx(dx * dx + dy * dy + dz * dz);
                    if dist < 0.5 || dist > eff_rrr {
                        continue;
                    }
                    let dir = [dx / dist, dy / dist, dz / dist];
                    let proj = dx * aim_dir[0] + dy * aim_dir[1] + dz * aim_dir[2];
                    if proj <= 0.0 {
                        continue;
                    }
                    let px = dx - aim_dir[0] * proj;
                    let py = dy - aim_dir[1] * proj;
                    let pz = dz - aim_dir[2] * proj;
                    if px * px + py * py + pz * pz <= veh_r * veh_r
                        && !self.raycast_all_blocked(eye, dir, (dist - veh_r).max(0.05), col)
                    {
                        result.assisted = true;
                        break;
                    }
                }
            }

            result.aim_dir = aim_dir;
            if local { self.aim_assist_active = result.assisted; }
            if let Some((rk, was_empty)) = started_reload {
                if local { self.fp_weapon.on_reload(rk, was_empty); }
                if rk != WeaponKind::Shotgun {
                    self.play_reload_sound(pi, rk);
                }
            }
            if shotgun_shell_fx {
                if local { self.fp_weapon.on_shotgun_shell(); }
                self.play_reload_sound(pi, WeaponKind::Shotgun);
            }
            if let Some(was_empty) = shotgun_exit_fx {
                if local { self.fp_weapon.on_shotgun_exit(was_empty); }
            }
            if dryfire_now {
                self.bipeds[pi].fire_cooldown = 10;
                self.player_sound(pi, pack_format::SoundId::AssaultRifleDryFire, 0.7);
            }
            if offline && player_moving_ground {
                if self.audio_queue.footstep_timer == 0 {
                    self.audio_queue.footstep_timer = 13;
                    let step_gain = if self.firefight.is_flood_firefight() { 0.72 } else { 0.45 };
                    self.audio_queue.push_3d(pack_format::SoundId::Footstep, player_pos_now, step_gain);
                } else {
                    self.audio_queue.footstep_timer -= 1;
                }
            } else if offline {
                self.audio_queue.footstep_timer = 4;
            }

            // Tier 2 (OpenCE D10): Plasma heat cooling, overheat venting, and Plasma Pistol EMP overcharge
            let mut emp_release_fire = false;
            {
                let b = &mut self.bipeds[pi];
                let wkind = b.weapons[b.active_weapon as usize].kind;
                let is_plasma = matches!(wkind, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol);
                let starting_grenade = !unarmed
                    && cv.throw_grenade
                    && b.grenade_cd == 0
                    && (b.grenades > 0 || b.plasma_grenades > 0);
                let busy_throwing = b.throw_anim_ticks > 0 || b.grenade_cd > 3 || starting_grenade || b.melee_cooldown > 0;
                if busy_throwing {
                    b.needler_ramp = 0;
                }
                if is_plasma {
                    let cool_rate = if b.plasma_overheated { 0.014 } else { 0.011 };
                    if !cv.fire || b.plasma_overheated || busy_throwing {
                        b.plasma_heat = (b.plasma_heat - cool_rate).max(0.0);
                    }
                    if b.plasma_overheated && b.plasma_heat <= 0.15 {
                        b.plasma_overheated = false;
                        if local {
                            self.fp_weapon.on_overheat_exit(wkind);
                        }
                    }
                    if !busy_throwing && wkind == WeaponKind::PlasmaPistol && !b.plasma_overheated {
                        if cv.fire && b.weapons[b.active_weapon as usize].mag_ammo > 0 {
                            // 1:1 Halo CE Plasma Pistol overcharge: builds smoothly to 1.0 in ~0.83s,
                            // holds ready at 1.0 while slowly draining battery (1 unit / 30 ticks = 1%/s),
                            // and fires a homing EMP bolt upon releasing the trigger!
                            b.plasma_charge = (b.plasma_charge + 0.04).min(1.0);
                            if b.plasma_charge < 1.0 {
                                b.plasma_heat = (b.plasma_heat + 0.006).min(0.85);
                            } else if (self.tick_count % 30) == 0 {
                                let sl = &mut b.weapons[b.active_weapon as usize];
                                sl.mag_ammo = sl.mag_ammo.saturating_sub(1);
                                if sl.mag_ammo == 0 {
                                    b.plasma_charge = 0.0;
                                    b.was_firing_plasma = false;
                                }
                            }
                            b.was_firing_plasma = true;
                            if local && b.plasma_charge >= 0.25 {
                                self.fp_weapon.on_overcharge_state(wkind, true);
                            }
                        } else if b.was_firing_plasma && !cv.fire {
                            if b.plasma_charge >= 0.45 && b.weapons[b.active_weapon as usize].mag_ammo > 0 {
                                emp_release_fire = true;
                            }
                            b.plasma_charge = 0.0;
                            b.was_firing_plasma = false;
                            if local && !emp_release_fire {
                                self.fp_weapon.on_overcharge_state(wkind, false);
                            }
                        }
                    } else {
                        b.plasma_charge = 0.0;
                        b.was_firing_plasma = false;
                        if local {
                            self.fp_weapon.on_overcharge_state(wkind, false);
                        }
                    }
                } else {
                    b.plasma_heat = (b.plasma_heat - 0.02).max(0.0);
                    if b.plasma_heat <= 0.15 { b.plasma_overheated = false; }
                    b.plasma_charge = 0.0;
                    b.was_firing_plasma = false;
                }
            }

            // Step 2.8 & Tier 2: Weapon Fire (hitscan + headshots + Jackal shield + plasma EMP + glass shatter)
            let can_fire = if unarmed {
                false
            } else {
                let b = &self.bipeds[pi];
                let wkind = b.weapons[b.active_weapon as usize].kind;
                let is_plasma = matches!(wkind, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol);
                let starting_grenade = cv.throw_grenade
                    && b.grenade_cd == 0
                    && (b.grenades > 0 || b.plasma_grenades > 0);
                if b.throw_anim_ticks > 0 || b.grenade_cd > 3 || starting_grenade || b.melee_cooldown > 0 {
                    // Throwing a grenade or meleeing immediately blocks weapon firing (`units.c:5905`).
                    false
                } else if is_plasma && b.plasma_overheated {
                    false
                } else if emp_release_fire {
                    b.weapons[b.active_weapon as usize].mag_ammo > 0
                } else if wkind == WeaponKind::PlasmaPistol && b.plasma_charge > 0.25 {
                    false // holding trigger charges EMP instead of semi-auto spam
                } else {
                    cv.fire && b.fire_cooldown == 0 && b.reload_timer == 0 && b.weapons[b.active_weapon as usize].mag_ammo > 0
                }
            };
            if can_fire {
                let spec = self.bipeds[pi].current_weapon_spec();
                let wkind = self.bipeds[pi].weapons[self.bipeds[pi].active_weapon as usize].kind;
                let ammo_cost: u16 = if emp_release_fire {
                    10
                } else if wkind == WeaponKind::PlasmaPistol {
                    // Authentic Halo CE Plasma Pistol: 0.2% battery per uncharged shot (500 shots per 100 battery).
                    let b = &mut self.bipeds[pi];
                    b.plasma_pistol_frac = b.plasma_pistol_frac.wrapping_add(1);
                    if b.plasma_pistol_frac >= 5 {
                        b.plasma_pistol_frac = 0;
                        1
                    } else {
                        0
                    }
                } else {
                    1
                };
                {
                    let slot = &mut self.bipeds[pi].weapons[self.bipeds[pi].active_weapon as usize];
                    slot.mag_ammo = slot.mag_ammo.saturating_sub(ammo_cost);
                }
                let mut just_overheated = false;
                if matches!(wkind, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol) {
                    let heat_add = if emp_release_fire { 1.0 } else if wkind == WeaponKind::PlasmaRifle { 0.085 } else { 0.11 };
                    let b = &mut self.bipeds[pi];
                    b.plasma_heat = (b.plasma_heat + heat_add).min(1.0);
                    if b.plasma_heat >= 1.0 {
                        if !b.plasma_overheated {
                            just_overheated = true;
                        }
                        b.plasma_overheated = true;
                    }
                }
                // 1:1 Halo CE Plasma Rifle & Needler accelerating fire-rate ramps (5 -> 4 -> 3 ticks)!
                let pr_cd = if wkind == WeaponKind::PlasmaRifle {
                    let h = self.bipeds[pi].plasma_heat;
                    if h >= 0.55 { 3 } else if h >= 0.25 { 4 } else { 5 }
                } else if wkind == WeaponKind::Needler {
                    let r = self.bipeds[pi].needler_ramp.saturating_add(1).min(12);
                    self.bipeds[pi].needler_ramp = r;
                    if r >= 6 { 3 } else if r >= 3 { 4 } else { 5 }
                } else {
                    spec.fire_cooldown_ticks
                };
                self.bipeds[pi].fire_cooldown = if emp_release_fire { 18 } else { pr_cd };
                self.bipeds[pi].fire_anim_ticks = if matches!(wkind, WeaponKind::RocketLauncher | WeaponKind::Shotgun) { 12 } else if wkind == WeaponKind::Pistol || emp_release_fire { 10 } else { 6 };
                result.fired = true;
                if local {
                    if emp_release_fire {
                        self.fp_weapon.on_fire_charged(wkind);
                    } else if just_overheated {
                        self.fp_weapon.on_overheat(wkind);
                    } else {
                        self.fp_weapon.on_fire(wkind);
                    }
                }
                self.play_fire_sound(pi, wkind, emp_release_fire);

                // Retail Halo CE weapon error bloom (`weapons.c:2571-2584`):
                // - Scoped Sniper (`zero_spread_when_scoped`) and EMP blast have 0° spread.
                // - First cold-trigger shot (`prev_bloom == 0`) inside full Red Reticle lock fires on the locked ray;
                //   sustained fire & out-of-RRR shots apply the authentic `.weap.triggers` spread cone!
                let prev_bloom = self.bipeds[pi].weapon_bloom;
                let spread_rad = if (spec.zero_spread_when_scoped && self.bipeds[pi].scoped) || emp_release_fire {
                    0.0
                } else if prev_bloom <= 0.001 && result.assisted && !matches!(wkind, WeaponKind::AssaultRifle | WeaponKind::SniperRifle) {
                    0.0
                } else {
                    spec.spread_min_rad + prev_bloom.clamp(0.0, 1.0) * (spec.spread_max_rad - spec.spread_min_rad)
                };
                if spec.bloom_per_shot > 0.0 {
                    self.bipeds[pi].weapon_bloom = (prev_bloom + spec.bloom_per_shot).min(1.0);
                }
                let shot_dir = if spread_rad > 1e-5 {
                    let u_r = self.next_rand_f32();
                    let u_a = self.next_rand_f32();
                    apply_spread_cone(aim_dir, spread_rad, u_r, u_a)
                } else {
                    aim_dir
                };

                // Authentic Halo CE M41 SPNKr Rocket Launcher: launches 14.5 wu/s explosive warhead (`ProjectileKind::Rocket`)
                // capped to retail `.proj maximum_range = 128.0 wu` (`265` ticks)!
                if wkind == WeaponKind::RocketLauncher {
                    self.emit_sound(eye, 45.0, TEAM_HUMAN);
                    let rvel = [shot_dir[0] * 14.5, shot_dir[1] * 14.5, shot_dir[2] * 14.5];
                    match self.safe_muzzle_pos(eye, shot_dir, 0.62, 0.05, col) {
                        Ok(muzzle) => {
                            let _ = self.spawn_projectile(ProjectileKind::Rocket, pi as u16, muzzle, rvel, 265);
                            self.spawn_particle(muzzle, [shot_dir[0] * 1.8, shot_dir[1] * 1.8, 0.35], 0xF028_98FF, 0.14, 6);
                            self.spawn_particle(muzzle, [-shot_dir[0] * 0.6, -shot_dir[1] * 0.6, 0.45], 0xA8D4_D4D4, 0.16, 12);
                        }
                        Err(wh) => {
                            // Fired point-blank into a floor/wall/rock: spawn cleanly on the shooter's side
                            // of the impact plane with `fuse_ticks = 0` so it detonates immediately on this
                            // tick instead of ever tunneling behind the surface!
                            let mut sn = wh.normal;
                            if sn[0] * shot_dir[0] + sn[1] * shot_dir[1] + sn[2] * shot_dir[2] > 0.0 {
                                sn = [-sn[0], -sn[1], -sn[2]];
                            }
                            let mp = [
                                wh.point[0] + sn[0] * 0.08,
                                wh.point[1] + sn[1] * 0.08,
                                wh.point[2] + sn[2] * 0.08,
                            ];
                            let _ = self.spawn_projectile(ProjectileKind::Rocket, pi as u16, mp, rvel, 0);
                        }
                    }
                    self.hs_vm.add_explosion_shake(0.28);
                } else if wkind == WeaponKind::Needler {
                    self.emit_sound(eye, 24.0, TEAM_HUMAN);
                    let nvel = [shot_dir[0] * 14.5, shot_dir[1] * 14.5, shot_dir[2] * 14.5];
                    match self.safe_muzzle_pos(eye, shot_dir, 0.45, 0.06, col) {
                        Ok(muzzle) => {
                            // Retail Halo CE Needler `.proj maximum_range = 20.0 wu` (`14.5 wu/s * 42/30 = 20.3 wu`)!
                            let _ = self.spawn_projectile(ProjectileKind::Needle, pi as u16, muzzle, nvel, 42);
                            self.spawn_particle(muzzle, [shot_dir[0] * 1.2, shot_dir[1] * 1.2, 0.25], 0xFFFF_40FF, 0.075, 4);
                        }
                        Err(wh) => {
                            self.impact(&mut effects, ImpactKind::NeedleBlocked, wh.point, wh.normal);
                        }
                    }
                } else if wkind == WeaponKind::SniperRifle {
                    // Authentic Halo CE SRS99C-S2 AM Sniper Rifle ballistic projectile (`bloodgulch.map`
                    // `weapons\sniper rifle\sniper bullet.proj`: `initial_velocity = 33.3333 wu/tick = 1000.0 wu/s`,
                    // OpenCE `projectiles.c` tick-by-tick air travel -> requires leading moving targets across Blood Gulch!).
                    self.emit_sound(eye, 48.0, TEAM_HUMAN);
                    let svel = [shot_dir[0] * 1000.0, shot_dir[1] * 1000.0, shot_dir[2] * 1000.0];
                    match self.safe_muzzle_pos(eye, shot_dir, 0.22, 0.04, col) {
                        Ok(muzzle) => {
                            let _ = self.spawn_projectile(ProjectileKind::SniperBullet, pi as u16, muzzle, svel, 7);
                            self.spawn_particle(muzzle, [shot_dir[0] * 1.4, shot_dir[1] * 1.4, 0.14], 0xD8FF_F4DC, 0.055, 8);
                        }
                        Err(wh) => {
                            self.impact(&mut effects, ImpactKind::SniperBlocked, wh.point, wh.normal);
                        }
                    }
                } else if wkind == WeaponKind::Shotgun {
                    // Authentic Halo CE M90 Shotgun: 15-pellet 10° cone blast with 1-shot CQB lethality & distance falloff!
                    self.emit_sound(eye, 38.0, TEAM_HUMAN);
                    let shooter_veh = self.biped_vehicle(pi).map(|(vi, _)| vi);
                    let mut total_dmg = [0.0f32; MAX_BIPEDS];
                    let mut hit_pos = [[0.0f32; 3]; MAX_BIPEDS];
                    let mut veh_dmg = [0.0f32; vehicle::MAX_VEHICLES];
                    let mut veh_hit_pos = [[0.0f32; 3]; vehicle::MAX_VEHICLES];
                    let mut surf_fx = 0u8;
                    for _ in 0..15 {
                        let u_r = self.next_rand_f32();
                        let u_a = self.next_rand_f32();
                        let pdir = apply_spread_cone(aim_dir, spec.spread_min_rad, u_r, u_a);
                        let wh = self.raycast_all_ignoring_vehicle(eye, pdir, spec.range_wu, col, shooter_veh);
                        let wt = wh.map(|h| h.t).unwrap_or(spec.range_wu);
                        let mut p_hit: Option<(usize, f32)> = None;
                        for (ti, tb) in self.bipeds.iter().enumerate() {
                            if ti == pi || !tb.active || tb.health <= 0.0 || self.is_blocked_friendly_fire(pi, ti) {
                                continue;
                            }
                            let pose = targets.pose(ti, tb);
                            let (z_lo, z_hi, hr, _, _, _) = tb.hit_capsule_at(pose.crouching);
                            let z0 = pose.pos[2] + z_lo;
                            let seg_len = (z_hi - z_lo).max(0.01);
                            let wx = eye[0] - pose.pos[0];
                            let wy = eye[1] - pose.pos[1];
                            let wz = eye[2] - z0;
                            let b_dot = pdir[2];
                            let d_w = pdir[0] * wx + pdir[1] * wy + pdir[2] * wz;
                            let denom = 1.0 - b_dot * b_dot;
                            let s_seg = if denom > 1e-5 {
                                ((wz - b_dot * d_w) / denom).clamp(0.0, seg_len)
                            } else if b_dot < 0.0 {
                                seg_len
                            } else {
                                0.0
                            };
                            let qx = pose.pos[0] - eye[0];
                            let qy = pose.pos[1] - eye[1];
                            let qz = (z0 + s_seg) - eye[2];
                            let proj = qx * pdir[0] + qy * pdir[1] + qz * pdir[2];
                            if proj <= 0.0 {
                                continue;
                            }
                            let perp_sq = (qx * qx + qy * qy + qz * qz) - proj * proj;
                            let hr2 = hr * hr;
                            if perp_sq <= hr2 {
                                let half_chord = sqrtf_approx((hr2 - perp_sq).max(0.0));
                                let entry_t = (proj - half_chord).max(0.05);
                                let behind_cover = wh.is_some() && proj > wt;
                                if !behind_cover && entry_t < wt && p_hit.map_or(true, |(_, bt)| entry_t < bt) {
                                    p_hit = Some((ti, entry_t));
                                }
                            }
                        }
                        if let Some((ti, ht)) = p_hit {
                            let scale = spec.distance_damage_scale(ht);
                            total_dmg[ti] += spec.damage * scale;
                            hit_pos[ti] = [eye[0] + pdir[0] * ht, eye[1] + pdir[1] * ht, eye[2] + pdir[2] * ht];
                        } else if let Some((vi, vh)) = self.raycast_vehicle(eye, pdir, wt + 0.02, shooter_veh) {
                            let scale = spec.distance_damage_scale(vh.t);
                            veh_dmg[vi] += spec.damage * scale;
                            veh_hit_pos[vi] = vh.point;
                        } else if let Some(h) = wh {
                            if surf_fx < 3 {
                                surf_fx += 1;
                                self.impact(&mut effects, ImpactKind::Surface, h.point, h.normal);
                            }
                        }
                    }
                    for vi in 0..vehicle::MAX_VEHICLES {
                        if veh_dmg[vi] > 0.0 {
                            self.damage_vehicle(vi, veh_dmg[vi], pi, veh_hit_pos[vi], false, col);
                            result.veh_hit = true;
                        }
                    }
                    for ti in 0..MAX_BIPEDS {
                        let mut dmg = total_dmg[ti];
                        if dmg <= 0.0 {
                            continue;
                        }
                        let hp = hit_pos[ti];
                        let prev_sh = self.bipeds[ti].shield;
                        let prev_hp = self.bipeds[ti].health;
                        if ai::is_flood_actor(self.ai[ti].actor_kind) {
                            dmg *= 1.25; // Retail Halo CE M90 Shotgun anti-Flood biomass shredding bonus!
                        }
                        self.ai[ti].flood_perma_kill = true;
                        self.bipeds[ti].apply_damage(dmg);
                        self.notify_ai_damaged(ti, pi, dmg, prev_sh);
                        self.emit_damage_audio(ti, prev_sh, prev_hp);
                        result.hit = true;
                        let broke = prev_sh > 0.0 && self.bipeds[ti].shield <= 0.0;
                        self.impact(&mut effects, if broke { ImpactKind::ShieldBreak } else { ImpactKind::Hit }, hp, [0.; 3]);
                        if self.bipeds[ti].shield <= 0.0 {
                            self.spawn_blood_splatter_for(ti, hp, false, col);
                        }
                        if prev_hp > 0.0 && self.bipeds[ti].health <= 0.0 {
                            if ai::is_flood_combat_actor(self.ai[ti].actor_kind) {
                                self.launch_explosive_death(ti, eye, 0.85, 0.92);
                            }
                            self.record_kill_and_blood(pi, ti, col);
                        } else {
                            self.try_disarm_flood_combat(ti, hp, dmg, col);
                        }
                    }
                    // Shotgun double-tap mutilation of any downed feigning Flood Combat corpse in front!
                    if let Some((ci, _, chp)) = self.raycast_feigning_flood_corpse(pi, eye, shot_dir, 10.5) {
                        if self.mutilate_feigning_flood_corpse(pi, ci, chp, col) {
                            result.hit = true;
                        }
                    }
                    self.hs_vm.add_explosion_shake(0.14);
                } else {
                // Retail EMP charged plasma bolt caps at `40.0 wu`; all other weapons cap at retail `spec.range_wu`!
                let eff_fire_range = if emp_release_fire { 40.0f32.min(spec.range_wu) } else { spec.range_wu };
                let shooter_veh = self.biped_vehicle(pi).map(|(vi, _)| vi);
                let world_hit = self.raycast_all_ignoring_vehicle(eye, shot_dir, eff_fire_range, col, shooter_veh);
                self.emit_sound(eye, 32.0, TEAM_HUMAN);
                let world_hit_t = world_hit.map(|h| h.t).unwrap_or(eff_fire_range);

                // Exact per-species vertical capsule raycast (head + torso + legs) with front-surface entry distance
                // so short Grunts, tall Hunters, and enemies backed up against rocks/walls always register cleanly!
                let mut hit_biped: Option<(usize, f32)> = None;
                for (ti, tb) in self.bipeds.iter().enumerate() {
                    if ti == pi || !tb.active || tb.health <= 0.0 || self.is_blocked_friendly_fire(pi, ti) {
                        continue;
                    }
                    let pose = targets.pose(ti, tb);
                    let (z_lo, z_hi, base_hr, head_off_c, _, _) = tb.hit_capsule_at(pose.crouching);
                    // Skill-based Halo CE Sniper Rifle hitbox: realistic Spartan shoulder torso (`0.44 * base_hr` ~= 0.15 wu)
                    // and strict helmet radius (`0.30 * base_hr` ~= 0.10 wu) above head_z so near-misses miss!
                    let hr = if wkind == WeaponKind::SniperRifle { base_hr * 0.44 } else { base_hr };
                    let z0 = pose.pos[2] + z_lo;
                    let seg_len = (z_hi - z_lo).max(0.01);
                    let wx = eye[0] - pose.pos[0];
                    let wy = eye[1] - pose.pos[1];
                    let wz = eye[2] - z0;
                    let b_dot = shot_dir[2];
                    let d_w = shot_dir[0] * wx + shot_dir[1] * wy + shot_dir[2] * wz;
                    let denom = 1.0 - b_dot * b_dot;
                    let s_seg = if denom > 1e-5 {
                        ((wz - b_dot * d_w) / denom).clamp(0.0, seg_len)
                    } else if b_dot < 0.0 {
                        seg_len
                    } else {
                        0.0
                    };
                    let qx = pose.pos[0] - eye[0];
                    let qy = pose.pos[1] - eye[1];
                    let qz = (z0 + s_seg) - eye[2];
                    let proj = qx * shot_dir[0] + qy * shot_dir[1] + qz * shot_dir[2];
                    if proj <= 0.0 {
                        continue;
                    }
                    let perp_sq = (qx * qx + qy * qy + qz * qz) - proj * proj;
                    let eff_hr = if wkind == WeaponKind::SniperRifle && (z0 + s_seg) >= (pose.pos[2] + head_off_c) {
                        base_hr * 0.30
                    } else {
                        hr
                    };
                    let hr2 = eff_hr * eff_hr;
                    if perp_sq <= hr2 {
                        let half_chord = sqrtf_approx((hr2 - perp_sq).max(0.0));
                        let entry_t = (proj - half_chord).max(0.05);
                        // Cover check: if the ray struck a building wall, rock, or tree in front of the
                        // target's capsule axis (`proj > world_hit_t`), the cover blocks the bullet!
                        let behind_cover = world_hit.is_some() && proj > world_hit_t;
                        if !behind_cover && entry_t < world_hit_t && hit_biped.map_or(true, |(_, bt)| entry_t < bt) {
                            hit_biped = Some((ti, entry_t));
                        }
                    }
                }
                // Iconic Halo CE SRS99C-S2 AM Sniper Rifle vapor contrail streaking from barrel to target!
                if wkind == WeaponKind::SniperRifle {
                    let trail_end = hit_biped.map(|(_, t)| t).unwrap_or(world_hit_t).min(95.0);
                    let steps = 8usize;
                    for si in 1..=steps {
                        let frac = (si as f32) / (steps as f32);
                        let dist_s = (0.8 + frac * (trail_end - 0.8)).max(0.8);
                        let tp = [
                            eye[0] + shot_dir[0] * dist_s,
                            eye[1] + shot_dir[1] * dist_s,
                            eye[2] + shot_dir[2] * dist_s - 0.04,
                        ];
                        self.spawn_particle(tp, [0.0, 0.0, 0.12], 0xD8FF_F4DC, 0.045, 16);
                    }
                } else if matches!(wkind, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol) {
                    // Authentic Halo CE luminous flying plasma bolt streak (cyan for Plasma Rifle,
                    // emerald green for Plasma Pistol, blazing overcharged EMP sphere on charge release).
                    let bolt_end = hit_biped.map(|(_, t)| t).unwrap_or(world_hit_t).min(eff_fire_range);
                    let bolt_spd = if emp_release_fire { 16.0f32 } else { 36.0f32 };
                    let start_t = if emp_release_fire {
                        0.28f32.min((bolt_end - 0.10).max(0.05))
                    } else {
                        0.42f32.min((bolt_end - 0.15).max(0.05))
                    };
                    let travel = (bolt_end - start_t).max(0.2);
                    let ttl = (((travel / (bolt_spd * DT)) as u32) + 1).clamp(if emp_release_fire { 3 } else { 2 }, 30) as u8;
                    let (sy, cy) = sim_sin_cos(self.bipeds[pi].yaw);
                    // Offset slightly right/down from camera eye so bolt visibly exits the weapon barrel!
                    let right_off = if emp_release_fire { 0.09f32 } else { 0.08f32 };
                    let down_off = if emp_release_fire { 0.07f32 } else { 0.06f32 };
                    let bpos = [
                        eye[0] + shot_dir[0] * start_t + sy * right_off,
                        eye[1] + shot_dir[1] * start_t - cy * right_off,
                        eye[2] + shot_dir[2] * start_t - down_off,
                    ];
                    let bvel = [shot_dir[0] * bolt_spd, shot_dir[1] * bolt_spd, shot_dir[2] * bolt_spd];
                    let bkind = if emp_release_fire { 2 } else if wkind == WeaponKind::PlasmaPistol { 1 } else { 0 };
                    self.spawn_visual_bolt(bkind, bpos, bvel, ttl);
                }
                // FP muzzle flash is rendered in 3D camera space using real Bungie `flash h ar fp` / `flash h pistol` bitmaps.
                if let Some((ti, hit_t)) = hit_biped {
                    let hp = [eye[0] + shot_dir[0] * hit_t, eye[1] + shot_dir[1] * hit_t, eye[2] + shot_dir[2] * hit_t];
                    let prev_sh = self.bipeds[ti].shield;
                    let prev_hp = self.bipeds[ti].health;
                    let pose = targets.pose(ti, &self.bipeds[ti]);
                    let (_, _, _, head_off, _, _) = self.bipeds[ti].hit_capsule_at(pose.crouching);
                    let head_z = pose.pos[2] + head_off;
                    let is_headshot = hp[2] >= head_z;

                    // OpenCE Jackal (`actor_kind == 4`): front gauntlet energy shield blocks frontal gunfire
                    // unless staggered (`flinch_ticks > 0`), flanked, EMP'd, or head/hand-sniped!
                    let mut blocked_by_jackal_shield = false;
                    if self.ai[ti].actor_kind == ai::ACTOR_JACKAL
                        && !emp_release_fire
                        && !is_headshot
                        && prev_sh > 0.0
                        && self.bipeds[ti].flinch_ticks == 0
                    {
                        let (jsy, jcy) = sim_sin_cos(self.bipeds[ti].yaw);
                        let front_dot = jcy * (-aim_dir[0]) + jsy * (-aim_dir[1]);
                        if front_dot > 0.40 {
                            blocked_by_jackal_shield = true;
                        }
                    }

                    if emp_release_fire {
                        self.bipeds[ti].shield = 0.0;
                        self.bipeds[ti].shield_depleted_ticks = 52;
                        if self.ai[ti].actor_kind == ai::ACTOR_JACKAL {
                            self.bipeds[ti].flinch_ticks = 30;
                        }
                        self.bipeds[ti].apply_damage(18.0);
                        self.notify_ai_damaged(ti, pi, 35.0, prev_sh);
                        self.emit_damage_audio(ti, prev_sh, prev_hp);
                        result.hit = true;
                        self.impact(&mut effects, ImpactKind::Charged, hp, [0.; 3]);
                        if prev_hp > 0.0 && self.bipeds[ti].health <= 0.0 {
                            self.record_kill_and_blood(pi, ti, col);
                        }
                    } else if blocked_by_jackal_shield {
                        let falloff = spec.distance_damage_scale(hit_t);
                        let sh_chip = if matches!(wkind, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol) {
                            spec.damage * falloff * 1.65
                        } else {
                            spec.damage * falloff * 0.28
                        };
                        self.bipeds[ti].shield = (self.bipeds[ti].shield - sh_chip).max(0.0);
                        self.bipeds[ti].shield_delay_ticks = 180;
                        self.bipeds[ti].hit_flash_ticks = 14;
                        if self.bipeds[ti].shield <= 0.0 {
                            self.bipeds[ti].shield_depleted_ticks = 48;
                            self.bipeds[ti].flinch_ticks = 28;
                            self.emit_damage_audio(ti, prev_sh, prev_hp);
                        } else {
                            self.audio_queue.push_3d(pack_format::SoundId::BulletImpact, hp, 0.80);
                        }
                        self.notify_ai_damaged(ti, pi, sh_chip, prev_sh);
                        self.spawn_particle(hp, [-aim_dir[0] * 1.4, -aim_dir[1] * 1.4, 0.5], 0xFFFF_F070, 0.085, 8);
                    } else {
                        if self.ai[ti].actor_kind == ai::ACTOR_JACKAL {
                            self.bipeds[ti].flinch_ticks = self.bipeds[ti].flinch_ticks.max(24);
                        }
                        let mut dmg = spec.damage * spec.distance_damage_scale(hit_t);
                        let is_hunter = self.ai[ti].actor_kind == ai::ACTOR_HUNTER;
                        let is_flood_target = ai::is_flood_actor(self.ai[ti].actor_kind);
                        // Retail Halo CE: Flood have NO brain/skull headshot instakill (parasite lives in chest!).
                        let eff_headshot = is_headshot && !is_flood_target;
                        // 1:1 Halo CE Hunter (`ACTOR_HUNTER == 8`): heavy front armor deflects bullets (0.15x),
                        // while exposed orange Lekgolo worm flesh on its back takes massive weak-spot damage (1-shot M6D Pistol)!
                        let mut use_split: Option<(f32, f32)> = None;
                        if is_hunter {
                            let (hsy, hcy) = sim_sin_cos(self.bipeds[ti].yaw);
                            let front_dot = hcy * (-aim_dir[0]) + hsy * (-aim_dir[1]);
                            if front_dot > 0.10 {
                                dmg *= 0.15;
                            } else if front_dot < -0.25 {
                                dmg = if wkind == WeaponKind::Pistol {
                                    (dmg * 12.0).max(self.bipeds[ti].health + 1.0)
                                } else {
                                    dmg * 3.0
                                };
                            }
                        } else if is_flood_target {
                            // Retail Halo CE Flood biomass damage table (`c10.map` `coll`/`jpt!`):
                            // Sniper/Pistol rounds pass right through Flood (zero headshot instakill),
                            // while Assault Rifle, Shotgun, Plasma Rifle, Grenades & Melee shred them!
                            match wkind {
                                WeaponKind::SniperRifle => use_split = Some((0.50, 0.25)),
                                WeaponKind::Pistol => use_split = Some((0.90, 0.85)),
                                WeaponKind::AssaultRifle => use_split = Some((1.00, 1.25)),
                                WeaponKind::PlasmaRifle => {
                                    use_split = Some((2.00, 1.10));
                                    self.bipeds[ti].stun_ticks = self.bipeds[ti].stun_ticks.max(5);
                                }
                                WeaponKind::PlasmaPistol => {
                                    use_split = Some((1.00, 1.00));
                                    self.bipeds[ti].stun_ticks = self.bipeds[ti].stun_ticks.max(5);
                                }
                                _ => {}
                            }
                        } else if wkind == WeaponKind::SniperRifle && eff_headshot {
                            // 1:1 Halo CE SRS99C-S2 AM Sniper Rifle headshot: 1-shot lethal kill even through full shields!
                            dmg = (dmg * 3.0).max(self.bipeds[ti].shield + self.bipeds[ti].health + 5.0);
                        } else if wkind == WeaponKind::Pistol {
                            // Exact retail Xbox Halo CE M6D Pistol (`bloodgulch.map` `pistol\bullet.jpt!` + `damage.c:930 & 1227`):
                            // 25.0 base, 1.0x vs cyborg_shield (25.0/shot), 1.5x vs cyborg_armor (37.5/shot -> 5-shot body kill),
                            // and iconic 3-shot headshot kill (any headshot that breaks remaining shield `prev_sh <= dmg + 0.05`
                            // or hits unshielded flesh kills instantly!).
                            if eff_headshot && prev_sh <= dmg + 0.05 {
                                dmg = (dmg * 4.0).max(self.bipeds[ti].shield + self.bipeds[ti].health + 1.0);
                            } else {
                                use_split = Some((1.0, 1.5));
                            }
                        } else if wkind == WeaponKind::AssaultRifle {
                            // Exact retail Xbox Halo CE MA5B AR (`bloodgulch.map` `assault rifle\bullet.jpt!`):
                            // 10.0 base, 1.0x vs cyborg_shield, 1.0x vs cyborg_armor (8 shots strip shield, 16 shots kill!).
                            use_split = Some((1.0, 1.0));
                        } else if wkind == WeaponKind::PlasmaRifle {
                            // Exact retail Xbox Halo CE Plasma Rifle (`bloodgulch.map` `plasma rifle\bolt.jpt!`):
                            // 13.0 base, 2.0x vs energy shields (26.0/bolt -> 3 bolts strip full shield!), 0.5x vs armor,
                            // 2.0x MP headshot on flesh, plus iconic 0.15s (`5` ticks) Plasma Stun movement slow!
                            let hs_mult = if eff_headshot { 2.0 } else { 1.0 };
                            use_split = Some((2.0, 0.5 * hs_mult));
                            self.bipeds[ti].stun_ticks = self.bipeds[ti].stun_ticks.max(5);
                        } else if wkind == WeaponKind::PlasmaPistol {
                            // Exact retail Xbox Halo CE Plasma Pistol (`bloodgulch.map` `plasma pistol\bolt.jpt!`):
                            // 18.0 base, 0.6x vs shields & armor (10.8/shot) + 0.15s (`5` ticks) Plasma Stun!
                            use_split = Some((0.6, 0.6));
                            self.bipeds[ti].stun_ticks = self.bipeds[ti].stun_ticks.max(5);
                        }
                        self.bipeds[ti].last_hit_flags =
                            if eff_headshot && matches!(wkind, WeaponKind::Pistol | WeaponKind::SniperRifle) {
                                halo_net::play::KILL_FLAG_HEADSHOT
                            } else {
                                0
                            };
                        if eff_headshot || (!is_flood_target && wkind == WeaponKind::SniperRifle) {
                            self.ai[ti].flood_perma_kill = true;
                        }
                        if self.ai[ti].actor_kind == ai::ACTOR_JACKAL {
                            if let Some((_, hp_mult)) = use_split {
                                dmg *= hp_mult;
                            }
                            self.bipeds[ti].apply_health_damage(dmg);
                        } else if let Some((sh_mult, hp_mult)) = use_split {
                            dmg = self.bipeds[ti].apply_split_damage(dmg, sh_mult, hp_mult);
                        } else {
                            self.bipeds[ti].apply_damage(dmg);
                        }
                        self.emit_damage_audio(ti, prev_sh, prev_hp);
                        result.hit = true;
                        let kind = if matches!(wkind, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol) {
                            ImpactKind::Plasma
                        } else if eff_headshot && matches!(wkind, WeaponKind::Pistol | WeaponKind::SniperRifle) {
                            ImpactKind::Critical
                        } else { ImpactKind::Hit };
                        self.impact(&mut effects, kind, hp, [0.; 3]);
                        if prev_sh > 0.0 && self.bipeds[ti].shield <= 0.0 {
                            if local {
                                self.trigger_hitmarker_kind(HITMARKER_SHIELD_BREAK);
                            }
                            if self.bipeds[ti].model_id == 14 {
                                self.shield_sparks(hp, 0xFF40_E0FF);
                            } else {
                                self.impact(&mut effects, ImpactKind::ShieldBreak, hp, [0.; 3]);
                            }
                        }
                        if prev_hp > 0.0 && self.bipeds[ti].health <= 0.0 {
                            self.record_kill_and_blood(pi, ti, col);
                        } else {
                            self.notify_ai_damaged(ti, pi, dmg, prev_sh);
                            if self.bipeds[ti].shield <= 0.0 {
                                self.spawn_blood_splatter_for(ti, hp, false, col);
                                self.try_disarm_flood_combat(ti, hp, dmg, col);
                            }
                        }
                    }
                } else if let Some((ci, _, chp)) = self.raycast_feigning_flood_corpse(pi, eye, shot_dir, world_hit_t) {
                    // Authentic Halo CE double-tap corpse mutilation: shooting a downed feigning Flood
                    // permanently destroys its biomass before it can rise!
                    if self.mutilate_feigning_flood_corpse(pi, ci, chp, col) {
                        result.hit = true;
                        self.impact(&mut effects, ImpactKind::Hit, chp, [0.; 3]);
                    }
                } else if let Some(wh) = world_hit {
                    if let Some((vi, vh)) = self.raycast_vehicle(eye, shot_dir, world_hit_t + 0.02, shooter_veh) {
                        let vdmg = if emp_release_fire {
                            45.0
                        } else {
                            let mult = if matches!(wkind, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol) {
                                1.25
                            } else {
                                1.0
                            };
                            spec.damage * spec.distance_damage_scale(vh.t) * mult
                        };
                        self.damage_vehicle(vi, vdmg, pi, vh.point, false, col);
                        result.veh_hit = true;
                        if emp_release_fire {
                            self.impact(&mut effects, ImpactKind::Charged, vh.point, vh.normal);
                        } else if matches!(wkind, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol) {
                            self.impact(&mut effects, ImpactKind::Plasma, vh.point, vh.normal);
                        }
                    } else if (wh.flags & pack_format::COL_FLAG_BREAKABLE) != 0 {
                        self.shatter_glass_tri(wh.tri_idx, wh.point, col.tris);
                    } else {
                        self.impact(&mut effects, ImpactKind::Surface, wh.point, wh.normal);
                        if matches!(wkind, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol) {
                            self.mark_last_decal_plasma();
                        }
                    }
                }
                }
            }
            if local && result.hit {
                self.last_shot_hit = true;
                self.trigger_hitmarker(false);
            }
        }
        result
    }

    // One action path for both simulation modes. Camera and viewmodel
    /// Shared Halo CE grenade switch & throw handler for both offline and Ad Hoc multiplayer seats.
    pub(crate) fn player_grenade(
        &mut self,
        pi: usize,
        cv: ControlValues,
        eye: [f32; 3],
        col: CollisionWorld<'_>,
        allow_throw: bool,
    ) {
        let local = pi == self.player_index;
        if self.bipeds[pi].grenade_cd > 0 {
            self.bipeds[pi].grenade_cd -= 1;
        }
        // Switch Grenade Type: toggle Frag <-> Plasma
        if cv.change_grenade {
            if self.bipeds[pi].selected_grenade == 0 && self.bipeds[pi].plasma_grenades > 0 {
                self.bipeds[pi].selected_grenade = 1;
                if local {
                    self.audio_queue.push_2d(pack_format::SoundId::AssaultRifleDryFire, 0.55);
                }
            } else if self.bipeds[pi].selected_grenade == 1 && self.bipeds[pi].grenades > 0 {
                self.bipeds[pi].selected_grenade = 0;
                if local {
                    self.audio_queue.push_2d(pack_format::SoundId::AssaultRifleDryFire, 0.55);
                }
            }
        }
        if self.bipeds[pi].selected_grenade == 0 && self.bipeds[pi].grenades == 0 && self.bipeds[pi].plasma_grenades > 0 {
            self.bipeds[pi].selected_grenade = 1;
        } else if self.bipeds[pi].selected_grenade == 1 && self.bipeds[pi].plasma_grenades == 0 && self.bipeds[pi].grenades > 0 {
            self.bipeds[pi].selected_grenade = 0;
        }

        // Authentic Halo CE Frag & Sticky Plasma Grenade throw
        let unarmed = local && self.fp_weapon.unarmed;
        if allow_throw && cv.throw_grenade && self.bipeds[pi].grenade_cd == 0 && !unarmed {
            let use_plasma = self.bipeds[pi].selected_grenade == 1 && self.bipeds[pi].plasma_grenades > 0;
            let can_throw = if use_plasma { self.bipeds[pi].plasma_grenades > 0 } else { self.bipeds[pi].grenades > 0 };
            if can_throw {
                let wkind = self.bipeds[pi].weapons[self.bipeds[pi].active_weapon as usize].kind;
                if use_plasma {
                    self.bipeds[pi].plasma_grenades -= 1;
                } else {
                    self.bipeds[pi].grenades -= 1;
                }
                self.bipeds[pi].grenade_cd = 18;
                self.bipeds[pi].throw_anim_ticks = 15;
                self.bipeds[pi].reload_timer = 0;
                self.bipeds[pi].shotgun_reload_stage = 0;
                self.bipeds[pi].shotgun_reload_was_empty = false;
                self.bipeds[pi].plasma_charge = 0.0;
                self.bipeds[pi].was_firing_plasma = false;
                self.bipeds[pi].needler_ramp = 0;
                if local {
                    self.fp_weapon.on_throw_grenade(wkind);
                }
                // Pure un-magnetized camera aim vector so throwing up high soars straight along look pitch!
                let (gy_s, gy_c) = sim_sin_cos(self.bipeds[pi].yaw);
                let (gp_s, gp_c) = sim_sin_cos(self.bipeds[pi].pitch);
                let throw_dir = [gp_c * gy_c, gp_c * gy_s, gp_s];
                let spawn_t = self.raycast_all(eye, throw_dir, 0.36, col)
                    .map_or(0.30f32, |h| (h.t - 0.09).max(0.05));
                let gpos = [
                    eye[0] + throw_dir[0] * spawn_t,
                    eye[1] + throw_dir[1] * spawn_t,
                    eye[2] + throw_dir[2] * spawn_t - 0.04,
                ];
                let throw_spd = if use_plasma { 8.4f32 } else { 9.2f32 };
                let up_flick = 1.25 * (1.0 - throw_dir[2].max(0.0) * 0.35);
                let gvel = [
                    throw_dir[0] * throw_spd + self.bipeds[pi].vel[0] * 0.35,
                    throw_dir[1] * throw_spd + self.bipeds[pi].vel[1] * 0.35,
                    throw_dir[2] * throw_spd + up_flick,
                ];
                let kind = if use_plasma { ProjectileKind::PlasmaGrenade } else { ProjectileKind::FragGrenade };
                let fuse = if use_plasma { 120 } else { 180 };
                let _ = self.spawn_projectile(kind, pi as u16, gpos, gvel, fuse);
                if local {
                    self.audio_queue.push_2d(pack_format::SoundId::FragThrow, 0.88);
                } else {
                    self.audio_queue.push_3d(pack_format::SoundId::FragThrow, eye, 0.88);
                }
            }
        }
    }

    /// Shared melee contact resolver for both CTF Flag (`is_flag_melee = true`, called at `kf1 = 6`,
    /// exact retail `weapons\flag\melee.jpt!` 80.0 dmg, zero Halo-2 lunge, grounded recoil, vehicle nudge)
    /// and standard equipped weapons (`is_flag_melee = false`). Returns `true` if an enemy biped was hit.
    fn resolve_melee_strike(
        &mut self,
        pi: usize,
        eye: [f32; 3],
        aim_dir: [f32; 3],
        is_flag_melee: bool,
        col: CollisionWorld<'_>,
    ) -> bool {
        let player_team = self.bipeds[pi].team;
        let local = pi == self.player_index;
        let wkind = self.bipeds[pi].weapons[self.bipeds[pi].active_weapon as usize].kind;
        let scan_reach = if is_flag_melee { 1.22 } else { 1.38 };
        let hit_reach = if is_flag_melee { 1.22 } else { 1.20 };

        let allow_ff = self.allows_mp_friendly_fire();
        let mut best_m: Option<(usize, f32, [f32; 3], f32)> = None;
        for (ti, tb) in self.bipeds.iter().enumerate() {
            if ti == pi || !tb.active || tb.health <= 0.0 || (tb.team == player_team && !allow_ff) {
                continue;
            }
            let tc = [tb.pos[0], tb.pos[1], tb.pos[2] + 0.45];
            let dx = tc[0] - eye[0];
            let dy = tc[1] - eye[1];
            let dz = tc[2] - eye[2];
            let dist = sqrtf_approx(dx * dx + dy * dy + dz * dz);
            if dist > scan_reach || dz.abs() > 0.95 {
                continue;
            }
            let inv_d = 1.0 / dist.max(0.05);
            let dir = [dx * inv_d, dy * inv_d, dz * inv_d];
            let fwd_dot = dir[0] * aim_dir[0] + dir[1] * aim_dir[1] + dir[2] * aim_dir[2];
            if fwd_dot < 0.45 && dist > 0.65 {
                continue;
            }
            if dist > 0.45 && self.raycast_all_blocked(eye, dir, (dist - 0.25).max(0.1), col) {
                continue;
            }
            let score = dist - fwd_dot * 0.55;
            if best_m.map_or(true, |(_, _, _, bs)| score < bs) {
                best_m = Some((ti, dist, dir, score));
            }
        }

        let mut melee_hit: Option<(usize, f32, f32)> = None;
        if let Some((ti, dist, dir, _)) = best_m {
            if !is_flag_melee && dist >= 0.62 {
                let hlen = sqrtf_approx(dir[0] * dir[0] + dir[1] * dir[1]).max(0.05);
                self.bipeds[pi].vel[0] += (dir[0] / hlen) * 2.2;
                self.bipeds[pi].vel[1] += (dir[1] / hlen) * 2.2;
            }
            if dist <= hit_reach {
                let ps = self.bipeds[ti].shield;
                let ph = self.bipeds[ti].health;
                let (tsy, tcy) = sim_sin_cos(self.bipeds[ti].yaw);
                let back_dot = dir[0] * tcy + dir[1] * tsy;
                let base_dmg = if is_flag_melee {
                    FLAG_MELEE_DAMAGE
                } else {
                    match wkind {
                        WeaponKind::RocketLauncher | WeaponKind::SniperRifle => 85.0,
                        _ => 80.0,
                    }
                };
                let is_backsmack = back_dot > 0.45 && self.ai[ti].actor_kind != ai::ACTOR_HUNTER;
                let dmg = if is_backsmack {
                    (ps + ph + 25.0).max(250.0)
                } else {
                    base_dmg
                };
                self.bipeds[ti].last_hit_flags = if is_backsmack {
                    halo_net::play::KILL_FLAG_BACKSMACK
                } else {
                    0
                };
                self.bipeds[ti].apply_damage(dmg);
                self.bipeds[ti].hit_flash_ticks = 8;
                let hlen = sqrtf_approx(dir[0] * dir[0] + dir[1] * dir[1]).max(0.05);
                let kb = if is_flag_melee { 1.35 } else { 3.2 };
                self.bipeds[ti].vel[0] += (dir[0] / hlen) * kb;
                self.bipeds[ti].vel[1] += (dir[1] / hlen) * kb;
                if !is_flag_melee {
                    self.bipeds[ti].vel[2] += 0.85;
                    self.bipeds[ti].on_ground = false;
                }
                if self.ai[ti].enabled && self.bipeds[ti].health > 0.0 {
                    self.notify_ai_damaged(ti, pi, dmg, ps);
                }
                let hp = [
                    self.bipeds[ti].pos[0],
                    self.bipeds[ti].pos[1],
                    self.bipeds[ti].pos[2] + 0.48,
                ];
                self.spawn_particle(
                    hp,
                    [0.0, 0.0, 1.0],
                    if is_backsmack { 0xFF30_D0FF } else { 0xFF60_F0FF },
                    0.09,
                    8,
                );
                if ps > 0.0 && self.bipeds[ti].shield <= 0.0 {
                    for k in 0..5 {
                        let a = (k as f32) * 1.2566;
                        let (sa, ca) = sim_sin_cos(a);
                        self.spawn_particle(hp, [ca * 1.6, sa * 1.6, 0.9], 0xFF40_E0FF, 0.095, 12);
                    }
                }
                if local {
                    self.hs_vm.add_explosion_shake(if is_flag_melee { 0.16 } else { 0.18 });
                    self.last_shot_hit = true;
                    self.trigger_hitmarker(ps > 0.0 && self.bipeds[ti].shield <= 0.0);
                }
                melee_hit = Some((ti, ps, ph));
            }
        }

        if let Some((ti, ps, ph)) = melee_hit {
            if local {
                self.audio_queue.push_2d(pack_format::SoundId::MeleeImpact, 0.95);
            } else {
                self.audio_queue.push_3d(pack_format::SoundId::MeleeImpact, self.bipeds[ti].eye_pos(), 0.95);
            }
            self.emit_damage_audio(ti, ps, ph);
            if ph > 0.0 && self.bipeds[ti].health <= 0.0 {
                self.ai[ti].flood_perma_kill = true;
                self.record_kill_and_blood(pi, ti, col);
            } else if self.bipeds[ti].shield <= 0.0 {
                let hp = [self.bipeds[ti].pos[0], self.bipeds[ti].pos[1], self.bipeds[ti].pos[2] + 0.45];
                self.spawn_blood_splatter_for(ti, hp, false, col);
                self.try_disarm_flood_combat(ti, hp, 80.0, col);
            }
            return true;
        }

        // Authentic Halo CE melee corpse-smash: punching a downed feigning Flood Combat corpse
        // permanently mutilates it so it cannot resurrect!
        for ti in 0..MAX_BIPEDS {
            if ti == pi || !self.bipeds[ti].active || self.bipeds[ti].health > 0.0 || self.ai[ti].flood_feign_ticks == 0 {
                continue;
            }
            let tp = [self.bipeds[ti].pos[0], self.bipeds[ti].pos[1], self.bipeds[ti].pos[2] + 0.25];
            let dx = tp[0] - eye[0];
            let dy = tp[1] - eye[1];
            let dz = tp[2] - eye[2];
            let dist = sqrtf_approx(dx * dx + dy * dy + dz * dz);
            if dist <= 1.55 {
                let inv_d = 1.0 / dist.max(0.05);
                let dot = (dx * aim_dir[0] + dy * aim_dir[1] + dz * aim_dir[2]) * inv_d;
                if dot >= 0.30 || dist <= 0.90 {
                    if self.mutilate_feigning_flood_corpse(pi, ti, tp, col) {
                        if local {
                            self.audio_queue.push_2d(pack_format::SoundId::MeleeImpact, 0.92);
                            self.hs_vm.add_explosion_shake(0.14);
                            self.last_shot_hit = true;
                            self.trigger_hitmarker(false);
                        } else {
                            self.audio_queue.push_3d(pack_format::SoundId::MeleeImpact, tp, 0.92);
                        }
                        return true;
                    }
                }
            }
        }

        // Retail `units.c:9069-9081`: meleeing an adjacent vehicle nudges it, deals light hull damage, and plays thud.
        let mut melee_hit_veh = false;
        let my_veh = self.biped_vehicle(pi).map(|(vi, _)| vi);
        for vi in 0..vehicle::MAX_VEHICLES {
            if !self.vehicles[vi].active || my_veh == Some(vi) {
                continue;
            }
            let vpos = self.vehicles[vi].pos;
            let vkind = self.vehicles[vi].kind;
            let dx = vpos[0] - eye[0];
            let dy = vpos[1] - eye[1];
            let dz = (vpos[2] + 0.55) - eye[2];
            let dist = sqrtf_approx(dx * dx + dy * dy + dz * dz);
            if dist <= 2.35 && dz.abs() <= 1.35 {
                let inv_d = 1.0 / dist.max(0.05);
                if (dx * aim_dir[0] + dy * aim_dir[1] + dz * aim_dir[2]) * inv_d >= 0.45 {
                    let nudge = match vkind {
                        vehicle::VehicleKind::Scorpion => 0.25,
                        vehicle::VehicleKind::Warthog => 0.75,
                        _ => 1.15,
                    };
                    self.vehicles[vi].vel[0] += aim_dir[0] * nudge;
                    self.vehicles[vi].vel[1] += aim_dir[1] * nudge;
                    let m_dmg = if is_flag_melee { 32.0 } else { 20.0 };
                    self.damage_vehicle(vi, m_dmg, pi, [vpos[0], vpos[1], vpos[2] + 0.55], false, col);
                    if local {
                        self.hs_vm.add_explosion_shake(0.10);
                        self.audio_queue.push_2d(pack_format::SoundId::MeleeImpact, 0.78);
                    } else {
                        self.audio_queue.push_3d(pack_format::SoundId::MeleeImpact, vpos, 0.78);
                    }
                    melee_hit_veh = true;
                    break;
                }
            }
        }
        if !melee_hit_veh {
            if local {
                self.audio_queue.push_2d(pack_format::SoundId::MeleeImpact, 0.38);
            } else {
                self.audio_queue.push_3d(pack_format::SoundId::MeleeImpact, eye, 0.38);
            }
        }
        false
    }

    /// Advance any pending melee swing (equipped weapon or CTF flag) and resolve contact on its
    /// retail `fp.antr` `key_frame_index` (`ChupathingyCE/source/units/bipeds.c:4386` + `units.c:8882`).
    /// Returns `true` if a melee strike connected with an enemy biped on this tick.
    pub(crate) fn tick_pending_melee(&mut self, pi: usize, col: CollisionWorld<'_>) -> bool {
        if pi >= MAX_BIPEDS || self.bipeds[pi].melee_hit_delay == 0 {
            return false;
        }
        let carrying_obj = self.mp_objective.is_carrying_objective_weapon(pi);
        let is_flag_melee = self.bipeds[pi].melee_hit_is_flag;
        if !self.bipeds[pi].active
            || self.bipeds[pi].health <= 0.0
            || self.biped_vehicle(pi).is_some()
            || (is_flag_melee && !carrying_obj)
            || (!is_flag_melee && carrying_obj)
        {
            self.bipeds[pi].melee_hit_delay = 0;
            self.bipeds[pi].melee_hit_is_flag = false;
            return false;
        }
        self.bipeds[pi].melee_hit_delay -= 1;
        if self.bipeds[pi].melee_hit_delay == 0 {
            self.bipeds[pi].melee_hit_is_flag = false;
            let eye = self.bipeds[pi].eye_pos();
            let (sy, cy) = sim_sin_cos(self.bipeds[pi].yaw);
            let (sp, cp) = sim_sin_cos(self.bipeds[pi].pitch);
            return self.resolve_melee_strike(pi, eye, [cy * cp, sy * cp, sp], is_flag_melee, col);
        }
        false
    }

    #[inline]
    pub(crate) fn tick_pending_flag_melee(&mut self, pi: usize, col: CollisionWorld<'_>) -> bool {
        self.tick_pending_melee(pi, col)
    }

    // feedback belong only to the participant viewing this world.
    fn player_melee(&mut self, pi: usize, eye: [f32; 3], _aim_dir: [f32; 3], _col: CollisionWorld<'_>) -> bool {
        let local = pi == self.player_index;
        if self.bipeds[pi].melee_cooldown == 0 && (!local || !self.fp_weapon.unarmed) {
            let carrying_ball = self.mp_objective.is_carrying_ball(pi);
            let carrying_obj = carrying_ball || self.mp_objective.is_carrying_flag(pi).is_some();
            self.bipeds[pi].reload_timer = 0;
            self.bipeds[pi].shotgun_reload_stage = 0;
            self.bipeds[pi].shotgun_reload_was_empty = false;
            self.bipeds[pi].fire_anim_ticks = 0;
            self.bipeds[pi].zoom_level = 0;
            self.bipeds[pi].scoped = false;

            if carrying_obj {
                // Retail Halo CE (`weapons\flag\fp\fp.antr` / `weapons\ball\fp\fp.antr` + `bipeds.c:4365-4386`):
                // 30-tick cooldown (1.00s), `flag_melee.snd!` on frame 0,
                // and `unit_cause_player_melee_damage` (80.0 dmg) at `key_frame_index = 6` (0.20s).
                self.bipeds[pi].melee_cooldown = FLAG_MELEE_COOLDOWN_TICKS;
                self.bipeds[pi].melee_hit_delay = FLAG_MELEE_HIT_DELAY_TICKS;
                self.bipeds[pi].melee_hit_is_flag = true;
                if local {
                    if carrying_ball {
                        self.fp_weapon.on_ball_melee();
                    } else {
                        self.fp_weapon.on_flag_melee();
                    }
                    self.audio_queue.push_2d(pack_format::SoundId::FlagMelee, 0.92);
                } else {
                    self.audio_queue.push_3d(pack_format::SoundId::FlagMelee, eye, 0.92);
                }
                return false;
            }

            // Retail Halo CE (`bloodgulch.map` `fp.antr` + `bipeds.c:4365-4389`):
            // per-weapon cooldown = `frames - (frames >> 2)`, contact deferred to `key_frame_index`.
            let wkind = self.bipeds[pi].weapons[self.bipeds[pi].active_weapon as usize].kind;
            self.bipeds[pi].melee_cooldown = weapon_melee_cooldown_ticks(wkind);
            self.bipeds[pi].melee_hit_delay = weapon_melee_hit_delay_ticks(wkind);
            self.bipeds[pi].melee_hit_is_flag = false;
            if local { self.fp_weapon.on_melee(wkind); }
            return false;
        }
        false
    }

    /// Authentic Halo CE Biped-vs-Biped solid cylinder separation & classic head-standing (`bipeds.c`).
    /// Marked `#[inline(never)]` so `integrate_world` stays safely inside the MIPS PC16 branch range on PSP!
    #[inline(never)]
    fn resolve_biped_biped_collisions(&mut self, seated_mask: u64, col: CollisionWorld<'_>) {
        if self.hs_vm.cinematic_active || self.hs_vm.player_in_cryotube {
            return;
        }
        let bsp_only = col.without_props();
        let has_bsp = !bsp_only.tris.is_empty();
        for i in 0..MAX_BIPEDS {
            if !self.bipeds[i].active
                || self.bipeds[i].health <= 0.0
                || self.bipeds[i].on_ladder
                || (seated_mask & (1u64 << i)) != 0
                || self.bipeds[i].riding_obj_name_idx >= 0
            {
                continue;
            }
            for j in (i + 1)..MAX_BIPEDS {
                if !self.bipeds[j].active
                    || self.bipeds[j].health <= 0.0
                    || self.bipeds[j].on_ladder
                    || (seated_mask & (1u64 << j)) != 0
                    || self.bipeds[j].riding_obj_name_idx >= 0
                {
                    continue;
                }
                let pi = self.bipeds[i].pos;
                let pj = self.bipeds[j].pos;
                let ri = self.bipeds[i].collision_radius();
                let rj = self.bipeds[j].collision_radius();
                let min_r = ri + rj;
                let dx = pj[0] - pi[0];
                let dy = pj[1] - pi[1];
                let d2 = dx * dx + dy * dy;
                if d2 >= min_r * min_r {
                    continue;
                }
                let hi = self.bipeds[i].collision_height();
                let hj = self.bipeds[j].collision_height();
                if pi[2] >= pj[2] + hj + 0.04 || pj[2] >= pi[2] + hi + 0.04 {
                    continue;
                }
                // Classic Halo CE head-standing
                if pi[2] >= pj[2] + hj - 0.14 && self.bipeds[i].vel[2] <= 0.25 {
                    self.bipeds[i].pos[2] = pj[2] + hj;
                    if self.bipeds[i].vel[2] < 0.0 {
                        self.bipeds[i].vel[2] = 0.0;
                    }
                    self.bipeds[i].on_ground = true;
                    self.bipeds[i].air_crouch_tucked = false;
                    continue;
                }
                if pj[2] >= pi[2] + hi - 0.14 && self.bipeds[j].vel[2] <= 0.25 {
                    self.bipeds[j].pos[2] = pi[2] + hi;
                    if self.bipeds[j].vel[2] < 0.0 {
                        self.bipeds[j].vel[2] = 0.0;
                    }
                    self.bipeds[j].on_ground = true;
                    self.bipeds[j].air_crouch_tucked = false;
                    continue;
                }
                // Horizontal cylinder separation + subtle bot-vs-bot shoulder-slide so bots pass smoothly in hallways!
                let (nx, ny, pen) = if d2 > 1e-6 {
                    let d = sqrtf_approx(d2);
                    (dx / d, dy / d, (min_r - d).min(0.24))
                } else {
                    (1.0, 0.0, 0.12)
                };
                let half = pen * 0.52;
                let (tx, ty) = if !self.bipeds[i].is_player && !self.bipeds[j].is_player {
                    (-ny * (pen * 0.28), nx * (pen * 0.28))
                } else {
                    (0.0, 0.0)
                };
                let cand_i = [pi[0] - nx * half + tx, pi[1] - ny * half + ty, pi[2]];
                let cand_j = [pj[0] + nx * half - tx, pj[1] + ny * half - ty, pj[2]];
                let ok_i = !has_bsp || check_wall_segment(pi, cand_i, bsp_only).is_none();
                let ok_j = !has_bsp || check_wall_segment(pj, cand_j, bsp_only).is_none();
                if ok_i {
                    self.bipeds[i].pos[0] = cand_i[0];
                    self.bipeds[i].pos[1] = cand_i[1];
                    let vn_i = self.bipeds[i].vel[0] * nx + self.bipeds[i].vel[1] * ny;
                    if vn_i > 0.0 {
                        self.bipeds[i].vel[0] -= nx * vn_i * 0.75;
                        self.bipeds[i].vel[1] -= ny * vn_i * 0.75;
                    }
                    self.bipeds[i].wake();
                }
                if ok_j {
                    self.bipeds[j].pos[0] = cand_j[0];
                    self.bipeds[j].pos[1] = cand_j[1];
                    let vn_j = self.bipeds[j].vel[0] * nx + self.bipeds[j].vel[1] * ny;
                    if vn_j < 0.0 {
                        self.bipeds[j].vel[0] -= nx * vn_j * 0.75;
                        self.bipeds[j].vel[1] -= ny * vn_j * 0.75;
                    }
                    self.bipeds[j].wake();
                }
            }
        }
    }

    #[inline(never)]
    fn step_needler_supercombine(
        &mut self,
        duel: bool,
        col: CollisionWorld<'_>,
        effects: &mut Option<&mut Effects>,
    ) {
        for bi in 0..MAX_BIPEDS {
            if !self.bipeds[bi].active || self.bipeds[bi].stuck_needles == 0 {
                continue;
            }
            let stuck = self.bipeds[bi].stuck_needles;
            if self.bipeds[bi].needle_fuse_ticks > 0 {
                self.bipeds[bi].needle_fuse_ticks -= 1;
            }
            if (self.tick_count & 3) == 0 {
                let bp = self.bipeds[bi].pos;
                self.spawn_particle([bp[0], bp[1], bp[2] + 0.50], [0.0, 0.0, 0.9], 0xFFFF_50FF, 0.065, 6);
            }
            let supercombine = stuck >= 7 && self.bipeds[bi].needle_fuse_ticks <= 34;
            let small_pop = self.bipeds[bi].needle_fuse_ticks == 0;
            if supercombine || small_pop {
                let npos = [self.bipeds[bi].pos[0], self.bipeds[bi].pos[1], self.bipeds[bi].pos[2] + 0.45];
                let owner_idx = (self.bipeds[bi].needle_owner as usize).min(MAX_BIPEDS - 1);
                self.bipeds[bi].stuck_needles = 0;
                self.bipeds[bi].needle_fuse_ticks = 0;
                if supercombine {
                    let blast_r = 3.5f32;
                    for ti in 0..MAX_BIPEDS {
                        if !self.bipeds[ti].active || self.bipeds[ti].health <= 0.0 || self.is_blocked_friendly_fire(owner_idx, ti) {
                            continue;
                        }
                        let dx = self.bipeds[ti].pos[0] - npos[0];
                        let dy = self.bipeds[ti].pos[1] - npos[1];
                        let dz = (self.bipeds[ti].pos[2] + 0.42) - npos[2];
                        let d = sqrtf_approx(dx * dx + dy * dy + dz * dz);
                        if d < blast_r {
                            let fall = if ti == bi { 1.0 } else { (1.0 - d / blast_r).clamp(0.25, 1.0) };
                            let is_campaign_ai = !duel
                                && !pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id)
                                && owner_idx != self.player_index;
                            let base_sc = if !duel && ti == self.player_index {
                                match self.difficulty {
                                    pack_format::campaign::Difficulty::Easy => 50.0f32,
                                    pack_format::campaign::Difficulty::Normal => 68.0f32,
                                    pack_format::campaign::Difficulty::Heroic => 118.0f32,
                                    pack_format::campaign::Difficulty::Legendary => 155.0f32,
                                }
                            } else if is_campaign_ai && self.bipeds[ti].team == ai::TEAM_HUMAN {
                                match self.difficulty {
                                    pack_format::campaign::Difficulty::Easy => 62.0f32,
                                    pack_format::campaign::Difficulty::Normal => 82.0f32,
                                    pack_format::campaign::Difficulty::Heroic => 120.0f32,
                                    pack_format::campaign::Difficulty::Legendary => 145.0f32,
                                }
                            } else {
                                145.0f32
                            };
                            let dmg = base_sc * fall;
                            let ps = self.bipeds[ti].shield;
                            let ph = self.bipeds[ti].health;
                            self.bipeds[ti].apply_damage_ext(dmg, owner_idx == self.player_index);
                            let inv_d = if d > 0.05 { 1.0 / d } else { 0.0 };
                            self.bipeds[ti].vel[0] += dx * inv_d * 3.8 * fall;
                            self.bipeds[ti].vel[1] += dy * inv_d * 3.8 * fall;
                            self.bipeds[ti].vel[2] += 2.6 * fall;
                            self.bipeds[ti].on_ground = false;
                            if ph > 0.0 && self.bipeds[ti].health <= 0.0 {
                                self.ai[ti].flood_perma_kill = true;
                                self.launch_explosive_death(ti, npos, fall, 0.90);
                            }
                            self.emit_damage_audio(ti, ps, ph);
                            if ph > 0.0 && self.bipeds[ti].health <= 0.0 {
                                self.record_kill_and_blood(owner_idx, ti, col);
                            }
                        }
                    }
                    self.impact(effects, ImpactKind::NeedleBurst, npos, [0.; 3]);
                    self.emit_sound(npos, 38.0, self.bipeds[owner_idx].team);
                } else if self.bipeds[bi].health > 0.0 {
                    let ps = self.bipeds[bi].shield;
                    let ph = self.bipeds[bi].health;
                    self.bipeds[bi].apply_damage_ext(6.0 * (stuck as f32), owner_idx == self.player_index);
                    self.emit_damage_audio(bi, ps, ph);
                    if ph > 0.0 && self.bipeds[bi].health <= 0.0 {
                        self.record_kill_and_blood(owner_idx, bi, col);
                    }
                    self.impact(effects, ImpactKind::NeedlePop, npos, [0.; 3]);
                }
            }
        }
    }

    // All owners submit movement before this single shared step. Offline use
    // actions and campaign checkpoints require a single local controller.
    #[inline(never)]
    fn integrate_world(
        &mut self,
        col: CollisionWorld<'_>,
        offline: Option<ControlValues>,
        duel_fire: [bool; halo_net::play::MAX_PLAYERS],
        mut effects: Option<&mut Effects>,
        bullets: multiplayer::BulletTargets,
    ) -> [u16; halo_net::play::MAX_PLAYERS] {
        // All arena owners are human. Only feedback uses the local camera.
        // Report delayed contacts separately from the tick that launched them.
        let duel = offline.is_none();
        let mut contacts = [0u16; halo_net::play::MAX_PLAYERS];
        let mut contact = |owner: usize, target: usize| {
            if duel
                && owner < halo_net::play::MAX_PLAYERS
                && (target == usize::MAX || (target < halo_net::play::MAX_PLAYERS && owner != target))
            {
                contacts[owner] += 1;
            }
        };
        let collision_tris = col.tris;
        self.refresh_spatial_masks();
        // 2. Integrate active bipeds (respecting Sierra-III sleeping optimization & vehicle seats)
        let mut seated_mask: u64 = 0;
        for v in &self.vehicles {
            if !v.active { continue; }
            for &s in &v.seats {
                if s >= 0 && (s as usize) < MAX_BIPEDS {
                    seated_mask |= 1u64 << (s as usize);
                }
            }
        }
        let ppos_snap = self.bipeds[self.player_index].pos;
        let mut mp_resp_mask: u64 = 0;
        for bi_m in 0..MAX_BIPEDS {
            if self.mp_bot_respawn[bi_m] > 0 {
                mp_resp_mask |= 1u64 << bi_m;
            }
        }
        let mut shield_fx_pts: [([f32; 3], u32); 16] = [([0.0; 3], 0); 16];
        let mut shield_fx_cnt = 0usize;
        let mut carrier_detonate: [usize; 8] = [0; 8];
        let mut carrier_detonate_cnt = 0usize;
        let mut swell_fx_pts: [[f32; 3]; 8] = [[0.0; 3]; 8];
        let mut swell_fx_cnt = 0usize;
        for (bi_idx, b) in self.bipeds.iter_mut().enumerate() {
            if !b.active {
                continue;
            }
            if self.sleeping_enabled && b.sleeping && b.health > 0.0 {
                continue;
            }
            if b.hit_flash_ticks > 0 {
                b.hit_flash_ticks -= 1;
            }
            if b.recent_damage_ticks > 0 {
                b.recent_damage_ticks -= 1;
            }
            if b.fire_anim_ticks > 0 {
                b.fire_anim_ticks -= 1;
            }
            if b.swap_anim_ticks > 0 {
                b.swap_anim_ticks -= 1;
            }
            if b.throw_anim_ticks > 0 {
                b.throw_anim_ticks -= 1;
            }
            if !b.is_player && b.reload_timer > 0 {
                b.reload_timer -= 1;
            }
            if b.health <= 0.0 {
                let carrier_swelling = self.ai[bi_idx].actor_kind == ai::ACTOR_FLOOD_CARRIER
                    && self.ai[bi_idx].carrier_swell_ticks > 0
                    && !self.ai[bi_idx].carrier_detonated;
                if carrier_swelling {
                    // Dying Flood Carrier Form visible belly-flop swell windup (`ANIM_CLIP_MELEE_RIFLE = 38`)
                    // before exploding into toxic spores + 4–6 live Flood Infection Forms!
                    if b.anim_clip != pack_format::ANIM_CLIP_MELEE_RIFLE {
                        b.anim_clip = pack_format::ANIM_CLIP_MELEE_RIFLE;
                        b.anim_phase = 0.0;
                    }
                    b.anim_phase += DT;
                    b.sleeping = false;
                    b.vel[0] *= 0.45;
                    b.vel[1] *= 0.45;
                    if (self.tick_count & 1) == 0 && swell_fx_cnt < swell_fx_pts.len() {
                        swell_fx_pts[swell_fx_cnt] = b.pos;
                        swell_fx_cnt += 1;
                    }
                    self.ai[bi_idx].carrier_swell_ticks -= 1;
                    if self.ai[bi_idx].carrier_swell_ticks == 0 && carrier_detonate_cnt < carrier_detonate.len() {
                        carrier_detonate[carrier_detonate_cnt] = bi_idx;
                        carrier_detonate_cnt += 1;
                    }
                } else {
                    let want_dead_clip = if b.death_flying {
                        pack_format::ANIM_CLIP_AIRBORNE_DEAD
                    } else {
                        pack_format::ANIM_CLIP_DIE
                    };
                    if b.anim_clip != want_dead_clip {
                        b.anim_clip = want_dead_clip;
                        b.anim_phase = 0.0;
                    }
                    b.death_ticks = b.death_ticks.saturating_add(1);
                    b.anim_phase += DT;
                    b.sleeping = false;
                    if self.ai[bi_idx].flood_feign_ticks > 0 {
                        // Authentic Halo CE Flood Combat Form feign-death -> resurrection (`units.c:5603, 4147`)!
                        // Wait until corpse settles on the floor, count down eerie lie-down, then surge back up!
                        if b.on_ground || b.death_ticks > 15 {
                            self.ai[bi_idx].flood_feign_ticks -= 1;
                            if self.ai[bi_idx].flood_feign_ticks == 0 {
                                b.health = (b.max_health * 0.65).max(55.0);
                                b.death_ticks = 0;
                                b.death_flying = false;
                                b.death_bounced = false;
                                b.anim_clip = pack_format::ANIM_CLIP_RESURRECT;
                                b.anim_phase = 0.0;
                                self.ai[bi_idx].flood_resurrect_ticks = 30;
                                self.ai[bi_idx].alert_ticks = 240;
                                self.audio_queue.push_3d(pack_format::SoundId::FloodCombatAlert, b.pos, 1.0);
                            }
                        }
                    } else if !b.is_player && b.death_ticks > 240 && (mp_resp_mask & (1u64 << bi_idx)) == 0 {
                        // Despawn dead bodies cleanly after 8s (240 ticks), preserving pending MP bot respawns (90 ticks).
                        b.active = false;
                        b.vel = [0.0; 3];
                        continue;
                    }
                }
            } else {
                let spd_sq = b.vel[0] * b.vel[0] + b.vel[1] * b.vel[1];
                let is_flood_b = b.has_flood_blood();
                // Keep legs animating (`ANIM_CLIP_WALK`) when moving AND shooting so Spartans never ice-skate in gunfights!
                // For Flood forms, drive authentic Halo CE resurrection, ballistic leap start/airborne/leap-melee,
                // whip-melee, Carrier swell, and Infection pounce clips!
                let desired_clip = if is_flood_b && self.ai[bi_idx].flood_resurrect_ticks > 0 {
                    pack_format::ANIM_CLIP_RESURRECT
                } else if is_flood_b && !b.on_ground {
                    if b.model_id == 23 {
                        pack_format::ANIM_CLIP_AIRBORNE
                    } else if self.ai[bi_idx].flood_leap_ticks >= 32 {
                        pack_format::ANIM_CLIP_LEAP_START
                    } else if b.melee_cooldown > 10 {
                        pack_format::ANIM_CLIP_LEAP_MELEE
                    } else {
                        pack_format::ANIM_CLIP_LEAP_AIRBORNE
                    }
                } else if is_flood_b && b.melee_cooldown > 6 {
                    pack_format::ANIM_CLIP_MELEE_RIFLE
                } else if spd_sq > 0.16 && b.on_ground {
                    pack_format::ANIM_CLIP_WALK
                } else if b.fire_anim_ticks > 0 {
                    pack_format::ANIM_CLIP_FIRE
                } else {
                    pack_format::ANIM_CLIP_IDLE
                };
                if desired_clip != b.anim_clip {
                    b.anim_clip = desired_clip;
                    if matches!(
                        desired_clip,
                        pack_format::ANIM_CLIP_FIRE
                            | pack_format::ANIM_CLIP_MELEE_RIFLE
                            | pack_format::ANIM_CLIP_LEAP_START
                            | pack_format::ANIM_CLIP_LEAP_AIRBORNE
                            | pack_format::ANIM_CLIP_LEAP_MELEE
                            | pack_format::ANIM_CLIP_RESURRECT
                    ) {
                        b.anim_phase = 0.0;
                    }
                }
                let rate = if desired_clip == pack_format::ANIM_CLIP_WALK {
                    (sqrtf_approx(spd_sq) * 0.55).clamp(0.65, 1.8)
                } else {
                    1.0
                };
                b.anim_phase += DT * rate;
                if b.anim_phase > 1000.0 {
                    b.anim_phase -= 1000.0;
                }
            }
            // Shield recharge (authentic Halo CE: player + bots + Elites recharge with iconic golden-yellow hue & hum!)
            let mut emit_bot_charge_fx: Option<[f32; 3]> = None;
            let mut emit_bot_depleted_spark: Option<[f32; 3]> = None;
            let is_mp_map = pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id);
            if b.active_camo_ticks > 0 {
                if b.health > 0.0 {
                    b.active_camo_ticks -= 1;
                } else {
                    b.active_camo_ticks = 0;
                }
            }
            if b.overshield_charge_ticks > 0 && b.health > 0.0 {
                // Authentic Halo CE 1.5s (`45`-tick) Overshield surge shimmer (holds 3.0x without decaying during surge!)
                b.overshield_charge_ticks -= 1;
                b.shield_delay_ticks = 0;
                if ((self.tick_count.wrapping_add(bi_idx as u32)) & 1) == 0 {
                    emit_bot_charge_fx = Some(b.pos);
                }
            } else if b.shield_delay_ticks > 0 {
                if is_mp_map && b.shield_delay_ticks > 150 {
                    b.shield_delay_ticks = 150;
                }
                b.shield_delay_ticks -= 1;
                if b.shield_delay_ticks == 0 && b.shield < b.max_shield && b.health > 0.0 {
                    // Authentic Halo CE: ONLY the local player hears their helmet visor's energy-bar recharge sound;
                    // other Spartans/Elites still show the visual golden/cyan energy recharge shimmer silently.
                    if b.is_player && bi_idx == self.player_index {
                        self.audio_queue.push_2d(pack_format::SoundId::ShieldCharge, 0.75);
                    }
                } else if !b.is_player && b.max_shield > 0.0 && b.shield <= 0.5 && b.health > 0.0
                    && ((self.tick_count.wrapping_add(bi_idx as u32 * 5)) % 9) == 0
                {
                    emit_bot_depleted_spark = Some(b.pos);
                }
            } else if b.max_shield > 0.0 && b.shield < b.max_shield && b.health > 0.0 {
                let rech_ticks = if is_mp_map { 90.0 } else { (self.gameplay.shield_recharge_ticks as f32).max(30.0) };
                let rate = b.max_shield / (rech_ticks * DT);
                b.shield = (b.shield + rate * DT).min(b.max_shield);
                if !b.is_player && ((self.tick_count.wrapping_add(bi_idx as u32 * 3)) % 4) == 0 {
                    emit_bot_charge_fx = Some(b.pos);
                }
            } else if b.shield > b.max_shield && b.health > 0.0 {
                // Authentic Halo CE Overshield gradual decay back toward 1.0x shield (~100s full drain)
                b.shield = (b.shield - 1.5 * DT).max(b.max_shield);
            }
            if b.shield_depleted_ticks > 0 {
                b.shield_depleted_ticks -= 1;
            }
            if b.flinch_ticks > 0 {
                b.flinch_ticks -= 1;
            }
            if b.stun_ticks > 0 {
                b.stun_ticks -= 1;
            }
            if b.on_ground {
                b.air_crouch_tucked = false;
            }
            let firing = offline.map_or_else(|| duel_fire.get(bi_idx).copied().unwrap_or(false), |cv| cv.fire);
            if b.needler_ramp > 0 && b.fire_cooldown == 0 && !firing {
                b.needler_ramp = b.needler_ramp.saturating_sub(1);
            }
            if b.weapon_bloom > 0.0 && !firing {
                let dec = b.current_weapon_spec().bloom_decay_per_tick;
                b.weapon_bloom = (b.weapon_bloom - dec).max(0.0);
            }
            if let Some(bp) = emit_bot_charge_fx {
                if shield_fx_cnt < shield_fx_pts.len() {
                    let scol = if b.model_id == 14 { 0xFF38_E0FF } else { 0xFFFF_F088 };
                    shield_fx_pts[shield_fx_cnt] = ([bp[0], bp[1], bp[2] + 0.42], scol);
                    shield_fx_cnt += 1;
                }
            } else if let Some(bp) = emit_bot_depleted_spark {
                if shield_fx_cnt < shield_fx_pts.len() {
                    let scol = if b.model_id == 14 { 0xFF60_F0FF } else { 0xFFFF_F4B0 };
                    shield_fx_pts[shield_fx_cnt] = ([bp[0], bp[1], bp[2] + 0.48], scol);
                    shield_fx_cnt += 1;
                }
            }
            if b.is_player && bi_idx == self.player_index && b.health > 0.0 && b.shield < 18.0 {
                if self.audio_queue.shield_low_timer == 0 {
                    self.audio_queue.shield_low_timer = 36;
                    self.audio_queue.push_2d(pack_format::SoundId::ShieldLow, 0.6);
                } else {
                    self.audio_queue.shield_low_timer -= 1;
                }
            }

            let prev_pos = b.pos;
            // Seated vehicle occupants and transport passengers get their transform
            // from the vehicle; skip independent ground collision and gravity.
            if (seated_mask & (1u64 << bi_idx)) != 0 && b.health > 0.0 {
                continue;
            }
            if b.riding_obj_name_idx >= 0 {
                if b.health > 0.0 {
                    continue;
                }
                b.riding_obj_name_idx = -1;
            }
            if b.dropship_safe_fall_ticks > 0 {
                b.dropship_safe_fall_ticks -= 1;
            }
            // Dead bodies (both Covenant & Human) must NEVER drift across the map:
            // - Once grounded (or after brief airborne fall settle), lock vel = 0 and stay completely static until despawn.
            // - If briefly airborne when killed (jump/explosion), rapidly damp XY velocity so the corpse drops straight onto the floor.
            if b.health <= 0.0 {
                if b.death_flying {
                    if b.death_ticks >= 72 {
                        b.death_flying = false;
                        b.vel = [0.0; 3];
                        b.anim_clip = pack_format::ANIM_CLIP_DIE;
                        b.anim_phase = 0.0;
                        if b.on_ground {
                            continue;
                        }
                    } else {
                        // Gentle air drag during explosive launch so corpses follow a tight Halo CE ballistic arc.
                        b.vel[0] *= 0.985;
                        b.vel[1] *= 0.985;
                    }
                } else {
                    if b.on_ground {
                        b.vel = [0.0; 3];
                        continue;
                    }
                    if b.death_ticks >= 12 {
                        b.vel[0] = 0.0;
                        b.vel[1] = 0.0;
                    } else {
                        b.vel[0] *= 0.50;
                        b.vel[1] *= 0.50;
                        let vxy2 = b.vel[0] * b.vel[0] + b.vel[1] * b.vel[1];
                        if vxy2 > 2.2 * 2.2 {
                            let inv = 2.2 / sqrtf_approx(vxy2);
                            b.vel[0] *= inv;
                            b.vel[1] *= inv;
                        }
                        if vxy2 < 0.01 {
                            b.vel[0] = 0.0;
                            b.vel[1] = 0.0;
                        }
                    }
                }
            }
            // Step 3.5-3.7: Patrol waypoint walking & animation phase update for non-player bipeds
            if !b.is_player && b.health > 0.0 {
                if b.has_patrol {
                    let target = if b.patrol_to_b { b.patrol_b } else { b.patrol_a };
                    let dx = target[0] - b.pos[0];
                    let dy = target[1] - b.pos[1];
                    let dist = sqrtf_approx(dx * dx + dy * dy);
                    if dist < 0.25 {
                        b.patrol_to_b = !b.patrol_to_b;
                    } else if dist > 1e-4 {
                        let spd = 1.05f32;
                        b.vel[0] = (dx / dist) * spd;
                        b.vel[1] = (dy / dist) * spd;
                        // Face movement direction (approx atan2 via unit vector)
                        b.yaw = lib_atan2(dy, dx);
                    }
                }
            }
            let was_on_ground = b.on_ground;
            if !b.on_ground && !b.on_ladder {
                b.vel[2] += GRAVITY * DT;
            }
            let pre_land_vz = b.vel[2];
            let next_pos = [
                b.pos[0] + b.vel[0] * DT,
                b.pos[1] + b.vel[1] * DT,
                b.pos[2] + b.vel[2] * DT,
            ];
            let h = if b.crouching { PLAYER_HEIGHT_CROUCH } else { PLAYER_HEIGHT_STAND };
            if !collision_tris.is_empty() {
                // Stationary grounded AI skip redundant BSP+prop sweep (keeps real PSP-3000 cpu_sim_ms < 4 ms on b30!).
                let v_xy2 = b.vel[0] * b.vel[0] + b.vel[1] * b.vel[1];
                let mut need_post_wall_check = b.is_player;
                if !b.is_player && b.on_ground && v_xy2 < 1e-4 && b.vel[2].abs() < 1e-3 {
                    // Stay cleanly parked on floor with zero collision cost
                } else if b.is_player {
                    let (res, w_blocked) = sweep_and_resolve_biped_world(prev_pos, next_pos, b.vel, PLAYER_RADIUS, h, 2, col);
                    b.pos = res.pos;
                    b.vel = res.vel;
                    b.on_ground = res.on_ground;
                    b.on_ladder = res.on_ladder;
                    if w_blocked {
                        self.wall_blocks = self.wall_blocks.saturating_add(1);
                    }
                } else {
                    // Moving AI: MP Spartan bots run full 2-pass BSP wall-sliding (just like players!) so they
                    // glide cleanly around corners & base doorways without snagging; campaign squads stay 1-pass for b30 PSP perf!
                    let ai_passes = if self.ai[bi_idx].actor_kind == ai::ACTOR_SPARTAN_BOT { 2 } else { 1 };
                    let (mut res, w_blocked) = sweep_and_resolve_biped_world(prev_pos, next_pos, b.vel, PLAYER_RADIUS, h, ai_passes, col.without_props());
                    if !col.prop_bytes.is_empty() {
                        let pdx = res.pos[0] - ppos_snap[0];
                        let pdy = res.pos[1] - ppos_snap[1];
                        if pdx * pdx + pdy * pdy <= 22.0 * 22.0 {
                            let pre_prop = res.pos;
                            collision::resolve_prop_collisions_fast_grid(
                                &mut res.pos,
                                &mut res.vel,
                                PLAYER_RADIUS,
                                h,
                                col.prop_bytes,
                                col.bsp_mask,
                                col.prop_grid,
                            );
                            if res.pos[0] != pre_prop[0] || res.pos[1] != pre_prop[1] {
                                need_post_wall_check = true;
                            }
                        }
                    }
                    b.pos = res.pos;
                    b.vel = res.vel;
                    b.on_ground = res.on_ground;
                    b.on_ladder = res.on_ladder;
                    if w_blocked {
                        self.wall_blocks = self.wall_blocks.saturating_add(1);
                    }
                }
                // Post-step audit: only needed for player or when prop pushout shifted AI after `sweep_and_resolve_biped_world`
                // already verified `prev_pos -> res.pos` against static BSP walls!
                let pdx2 = b.pos[0] - prev_pos[0];
                let pdy2 = b.pos[1] - prev_pos[1];
                if need_post_wall_check && pdx2 * pdx2 + pdy2 * pdy2 > 0.0004 && pdx2 * pdx2 + pdy2 * pdy2 < 12.25 {
                    if check_wall_segment(prev_pos, b.pos, col.without_props()).is_some() {
                        self.wall_crossings = self.wall_crossings.saturating_add(1);
                        b.pos[0] = prev_pos[0];
                        b.pos[1] = prev_pos[1];
                        b.vel[0] = 0.0;
                        b.vel[1] = 0.0;
                    }
                }
            } else {
                b.pos = next_pos;
                if b.pos[2] <= 0.0 {
                    b.pos[2] = 0.0;
                    if b.vel[2] < 0.0 { b.vel[2] = 0.0; }
                    b.on_ground = true;
                }
            }
            if b.health <= 0.0 && b.on_ground {
                if b.death_flying {
                    if !b.death_bounced && pre_land_vz < -2.2 && b.death_ticks < 60 {
                        b.death_bounced = true;
                        b.vel[0] *= 0.35;
                        b.vel[1] *= 0.35;
                        b.vel[2] = (-pre_land_vz * 0.22).clamp(0.85, 1.85);
                        b.on_ground = false;
                        self.audio_queue.push_3d(pack_format::SoundId::Footstep, b.pos, 0.85);
                    } else {
                        b.death_flying = false;
                        b.vel = [0.0; 3];
                        b.anim_clip = pack_format::ANIM_CLIP_DIE;
                        b.anim_phase = 0.0;
                        self.audio_queue.push_3d(pack_format::SoundId::Footstep, b.pos, 0.70);
                    }
                } else {
                    b.vel = [0.0; 3];
                }
            }

            // 1:1 ChupathingyCE `biped_falling_damage` (`units/bipeds.c:790-845`):
            // Lethal mid-air terminal fall velocity (`<-14.5 wu/s` or abyss `z < -45`) + scaled landing impact damage (`7.2..11.8 wu/s`)!
            if b.is_player && b.health > 0.0 && !self.hs_vm.cinematic_active && !self.hs_vm.player_in_cryotube {
                if !b.on_ground && (b.vel[2] < -14.5 || b.pos[2] < -45.0) {
                    b.shield = 0.0;
                    b.health = 0.0;
                    b.death_flying = true;
                    b.anim_clip = pack_format::ANIM_CLIP_AIRBORNE_DEAD;
                    b.anim_phase = 0.0;
                    b.recent_damage_ticks = 30;
                    if bi_idx == self.player_index {
                        self.death_cam_ticks = self.death_cam_ticks.max(1);
                        self.audio_queue.push_2d(pack_format::SoundId::ChiefDeathViolent, 1.0);
                    } else {
                        self.audio_queue.push_3d(pack_format::SoundId::ChiefDeathViolent, b.pos, 1.0);
                    }
                } else if !was_on_ground && b.on_ground && pre_land_vz < -7.2 && b.dropship_safe_fall_ticks == 0 {
                    let impact_v = -pre_land_vz;
                    let frac = ((impact_v - 7.2) / (11.8 - 7.2)).clamp(0.0, 1.0);
                    let fall_dmg = frac * (b.max_shield + b.max_health) * 1.05;
                    let sh_abs = fall_dmg.min(b.shield);
                    b.shield -= sh_abs;
                    let rem = fall_dmg - sh_abs;
                    if rem > 0.0 {
                        b.health = (b.health - rem).max(0.0);
                    }
                    b.shield_delay_ticks = self.gameplay.shield_recharge_ticks;
                    b.recent_damage_ticks = 24;
                    if b.health <= 0.0 {
                        if bi_idx == self.player_index {
                            self.death_cam_ticks = self.death_cam_ticks.max(1);
                            self.audio_queue.push_2d(pack_format::SoundId::ChiefDeathViolent, 0.98);
                        } else {
                            self.audio_queue.push_3d(pack_format::SoundId::ChiefDeathViolent, b.pos, 0.98);
                        }
                    }
                }
            }

            // Put non-player biped to sleep ONLY when alive, idle & not running an active HaloScript command list
            if self.sleeping_enabled
                && !b.is_player
                && b.health > 0.0
                && b.cmd_status < 2
                && b.on_ground
                && b.shield >= b.max_shield
                && b.shield_delay_ticks == 0
                && b.recent_damage_ticks == 0
                && b.pos == prev_pos
                && b.vel == [0.0; 3]
            {
                b.sleeping = true;
            }
        }

        // Authentic Halo CE Biped-vs-Biped solid cylinder separation & classic head-standing (`bipeds.c`)
        self.resolve_biped_biped_collisions(seated_mask, col);

        for k in 0..shield_fx_cnt {
            let (sp, col_abgr) = shield_fx_pts[k];
            let ang = ((self.tick_count.wrapping_add(k as u32 * 13)) as f32) * 0.9;
            let (sa, ca) = sim_sin_cos(ang);
            self.spawn_particle(
                [sp[0] + ca * 0.24, sp[1] + sa * 0.24, sp[2]],
                [ca * 0.25, sa * 0.25, 0.95],
                col_abgr,
                0.055,
                9,
            );
        }
        for k in 0..swell_fx_cnt {
            let sp = swell_fx_pts[k];
            let ang = ((self.tick_count.wrapping_add(k as u32 * 7)) as f32) * 1.3;
            let (sa, ca) = sim_sin_cos(ang);
            self.spawn_particle(
                [sp[0] + ca * 0.26, sp[1] + sa * 0.26, sp[2] + 0.48],
                [ca * 0.7, sa * 0.7, 1.0],
                0xE844_F058,
                0.09,
                8,
            );
        }
        for k in 0..carrier_detonate_cnt {
            self.detonate_flood_carrier(carrier_detonate[k], col);
        }

        // Covenant Needler embedded-crystal timer & iconic 7-Needle Pink Supercombine Explosion!
        self.step_needler_supercombine(duel, col, &mut effects);

        // 2b. Authentic Halo CE Multiplayer Teleporters (OpenCE `game_engine_update_teleporter`, Blood Gulch & Battle Creek)
        if self.teleporter_count > 0 {
            self.step_teleporters(col);
        }

        // 2c. Halo 2-style Reticle Player-Name Hover & Smooth Look-Away Fade-Out (MP teammates + enemies)
        self.step_reticle_hover_name(col);

        // 3. Integrate active projectiles (grenades bounce & detonate; sniper bullets, plasma bolts, bullets & homing needles)
        for i in 0..MAX_PROJECTILES {
            if !self.projectiles[i].active {
                continue;
            }
            let mut p = self.projectiles[i];
            let owner_idx = p.owner_biped as usize;
            let owner_team = if owner_idx < MAX_BIPEDS && self.bipeds[owner_idx].active {
                self.bipeds[owner_idx].team
            } else {
                TEAM_HUMAN
            };

            if p.kind == ProjectileKind::SniperBullet {
                if p.just_spawned {
                    p.just_spawned = false;
                    self.projectiles[i] = p;
                    continue;
                }
                let raw_step = [p.vel[0] * DT, p.vel[1] * DT, p.vel[2] * DT];
                let step_len = sqrtf_approx(raw_step[0] * raw_step[0] + raw_step[1] * raw_step[1] + raw_step[2] * raw_step[2]).min(33.34);
                if step_len <= 1e-4 {
                    self.projectiles[i].active = false;
                    continue;
                }
                let dir = [raw_step[0] / step_len, raw_step[1] / step_len, raw_step[2] / step_len];
                let owner_veh = if owner_idx < MAX_BIPEDS {
                    self.biped_vehicle(owner_idx).map(|(vi, _)| vi)
                } else {
                    None
                };
                let world_hit = self.raycast_all_ignoring_vehicle(p.pos, dir, step_len, col, owner_veh);
                let max_bt = world_hit.map_or(step_len, |h| h.t);

                let mut hit_b: Option<(usize, f32, bool)> = None;
                let sb_end_x = p.pos[0] + dir[0] * max_bt;
                let sb_end_y = p.pos[1] + dir[1] * max_bt;
                let sb_x_lo = p.pos[0].min(sb_end_x) - 0.65;
                let sb_x_hi = p.pos[0].max(sb_end_x) + 0.65;
                let sb_y_lo = p.pos[1].min(sb_end_y) - 0.65;
                let sb_y_hi = p.pos[1].max(sb_end_y) + 0.65;
                for (bi, tb) in self.bipeds.iter().enumerate() {
                    if bi == owner_idx || !tb.active || tb.health <= 0.0 || self.is_blocked_friendly_fire(owner_idx, bi) {
                        continue;
                    }
                    let pose = bullets.pose(owner_idx, bi, tb);
                    if pose.pos[0] < sb_x_lo || pose.pos[0] > sb_x_hi || pose.pos[1] < sb_y_lo || pose.pos[1] > sb_y_hi {
                        continue;
                    }
                    let (z_lo, z_hi, base_hr, head_off_c, _, _) = tb.hit_capsule_at(pose.crouching);
                    let hr = base_hr * 0.44;
                    let z0 = pose.pos[2] + z_lo;
                    let seg_len = (z_hi - z_lo).max(0.01);
                    let wx = p.pos[0] - pose.pos[0];
                    let wy = p.pos[1] - pose.pos[1];
                    let wz = p.pos[2] - z0;
                    let b_dot = dir[2];
                    let d_w = dir[0] * wx + dir[1] * wy + dir[2] * wz;
                    let denom = 1.0 - b_dot * b_dot;
                    let s_seg = if denom > 1e-5 {
                        ((wz - b_dot * d_w) / denom).clamp(0.0, seg_len)
                    } else if b_dot < 0.0 {
                        seg_len
                    } else {
                        0.0
                    };
                    let qx = pose.pos[0] - p.pos[0];
                    let qy = pose.pos[1] - p.pos[1];
                    let qz = (z0 + s_seg) - p.pos[2];
                    let proj = qx * dir[0] + qy * dir[1] + qz * dir[2];
                    if proj <= 0.0 || proj > max_bt + hr {
                        continue;
                    }
                    let perp_sq = (qx * qx + qy * qy + qz * qz) - proj * proj;
                    let is_head_zone = (z0 + s_seg) >= (pose.pos[2] + head_off_c);
                    let eff_hr = if is_head_zone { base_hr * 0.30 } else { hr };
                    let hr2 = eff_hr * eff_hr;
                    if perp_sq <= hr2 {
                        let half_chord = sqrtf_approx((hr2 - perp_sq).max(0.0));
                        let entry_t = (proj - half_chord).max(0.01);
                        let behind_cover = world_hit.is_some() && proj > max_bt;
                        if !behind_cover && entry_t <= max_bt && hit_b.map_or(true, |(_, bt, _)| entry_t < bt) {
                            let hit_z = p.pos[2] + dir[2] * entry_t;
                            let is_hs = hit_z >= pose.pos[2] + head_off_c;
                            hit_b = Some((bi, entry_t, is_hs));
                        }
                    }
                }

                let seg_end = hit_b.map(|(_, t, _)| t).unwrap_or(max_bt);
                let wisps = ((seg_end / 4.5) as usize).clamp(1, 7);
                for si in 1..=wisps {
                    let frac = (si as f32) / (wisps as f32);
                    let ds = frac * seg_end;
                    let tp = [p.pos[0] + dir[0] * ds, p.pos[1] + dir[1] * ds, p.pos[2] + dir[2] * ds - 0.03];
                    self.spawn_particle(tp, [0.0, 0.0, 0.10], 0xD8FF_F4DC, 0.044, 15);
                }

                if let Some((ti, hit_t, is_headshot)) = hit_b {
                    let hp = [p.pos[0] + dir[0] * hit_t, p.pos[1] + dir[1] * hit_t, p.pos[2] + dir[2] * hit_t];
                    let prev_sh = self.bipeds[ti].shield;
                    let prev_hp = self.bipeds[ti].health;
                    let mut blocked_by_jackal = false;
                    if self.ai[ti].actor_kind == ai::ACTOR_JACKAL
                        && !is_headshot
                        && prev_sh > 0.0
                        && self.bipeds[ti].flinch_ticks == 0
                    {
                        let (jy_s, jy_c) = sim_sin_cos(self.bipeds[ti].yaw);
                        let to_s_x = p.pos[0] - self.bipeds[ti].pos[0];
                        let to_s_y = p.pos[1] - self.bipeds[ti].pos[1];
                        let jl = sqrtf_approx(to_s_x * to_s_x + to_s_y * to_s_y).max(1e-4);
                        if (to_s_x * jy_c + to_s_y * jy_s) / jl > 0.40 {
                            blocked_by_jackal = true;
                        }
                    }
                    if blocked_by_jackal {
                        self.spawn_particle(hp, [-dir[0] * 1.4, -dir[1] * 1.4, 0.8], 0xFFFF_C840, 0.085, 7);
                        self.audio_queue.push_3d(pack_format::SoundId::ShieldHit, hp, 0.85);
                        self.notify_ai_damaged(ti, owner_idx, 12.0, prev_sh);
                    } else {
                        let dmg = if is_headshot { WEAPON_SNIPER.damage * 3.0 } else { WEAPON_SNIPER.damage };
                        self.bipeds[ti].last_hit_flags = if is_headshot {
                            halo_net::play::KILL_FLAG_HEADSHOT
                        } else {
                            0
                        };
                        self.bipeds[ti].apply_damage_ext(dmg, owner_idx == self.player_index);
                        contact(owner_idx, ti);
                        if owner_idx == self.player_index {
                            self.last_shot_hit = true;
                            self.trigger_hitmarker(prev_sh > 0.0 && self.bipeds[ti].shield <= 0.0);
                        }
                        if prev_sh > 0.0 {
                            self.impact(&mut effects, ImpactKind::SniperShield, hp, dir);
                        } else if self.bipeds[ti].has_alien_blood() {
                            self.spawn_particle(hp, [-dir[0] * 0.9, -dir[1] * 0.9, 1.0], 0xFFD8_3890, 0.075, 8);
                        } else {
                            self.impact(&mut effects, ImpactKind::SniperBody, hp, dir);
                        }
                        if ti == self.player_index {
                            self.last_damage_dir = [-dir[0], -dir[1]];
                            self.last_damage_ticks = 22;
                        } else {
                            self.notify_ai_damaged(ti, owner_idx, dmg, prev_sh);
                        }
                        self.emit_damage_audio(ti, prev_sh, prev_hp);
                        if prev_hp > 0.0 && self.bipeds[ti].health <= 0.0 {
                            self.ai[ti].flood_perma_kill = true;
                            self.record_kill_and_blood(owner_idx, ti, col);
                        }
                    }
                    self.projectiles[i].active = false;
                } else if let Some(wh) = world_hit {
                    if let Some((vi, vh)) = self.raycast_vehicle(p.pos, dir, max_bt + 0.04, owner_veh) {
                        self.damage_vehicle(vi, WEAPON_SNIPER.damage, owner_idx, vh.point, false, col);
                        contact(owner_idx, usize::MAX);
                    } else {
                        self.impact(&mut effects, ImpactKind::SniperSurface, wh.point, wh.normal);
                    }
                    self.projectiles[i].active = false;
                } else {
                    p.pos = [p.pos[0] + dir[0] * step_len, p.pos[1] + dir[1] * step_len, p.pos[2] + dir[2] * step_len];
                    if p.fuse_ticks > 1 {
                        p.fuse_ticks -= 1;
                        self.projectiles[i] = p;
                    } else {
                        self.projectiles[i].active = false;
                    }
                }
                continue;
            }
            if matches!(p.kind, ProjectileKind::FragGrenade | ProjectileKind::PlasmaGrenade) {
                let is_plasma = p.kind == ProjectileKind::PlasmaGrenade;
                if is_plasma && p.stuck_biped >= 0 && (p.stuck_biped as usize) < MAX_BIPEDS && self.bipeds[p.stuck_biped as usize].active {
                    let sb = &self.bipeds[p.stuck_biped as usize];
                    p.pos = [sb.pos[0] + p.stuck_offset[0], sb.pos[1] + p.stuck_offset[1], sb.pos[2] + p.stuck_offset[2]];
                    p.vel = [0.0; 3];
                    if (self.tick_count & 1) == 0 {
                        self.spawn_particle(p.pos, [0.0, 0.0, 0.85], 0xFFFF_D840, 0.075, 6);
                    }
                } else if is_plasma && p.stuck_biped <= -10 {
                    let svi = (-(p.stuck_biped + 10)) as usize;
                    if svi < vehicle::MAX_VEHICLES && self.vehicles[svi].active {
                        p.pos = self.vehicles[svi].local_to_world(p.stuck_offset);
                        p.vel = [0.0; 3];
                        if (self.tick_count & 1) == 0 {
                            self.spawn_particle(p.pos, [0.0, 0.0, 0.85], 0xFFFF_D840, 0.075, 6);
                        }
                    } else {
                        p.stuck_biped = -1;
                    }
                } else if is_plasma && p.stuck_biped == -2 {
                    p.vel = [0.0; 3];
                    if (self.tick_count & 1) == 0 {
                        self.spawn_particle(p.pos, [0.0, 0.0, 0.6], 0xFFFF_D030, 0.065, 5);
                    }
                } else {
                    const GREN_R: f32 = 0.065;
                    // Retail Halo CE `frag grenade.proj` `air_gravity_scale = 0.50` so high sky lobs soar like Halo CE!
                    let gren_grav = if is_plasma { GRAVITY * 0.65 } else { GRAVITY * 0.52 };
                    let pre_spd2 = p.vel[0] * p.vel[0] + p.vel[1] * p.vel[1] + p.vel[2] * p.vel[2];

                    // Resting check: settled frag grenade sits rock-solid on the floor without jittering or clipping!
                    let mut resting = false;
                    if !is_plasma && p.bounced && pre_spd2 < 0.08 {
                        if let Some(fh) = self.raycast_all(p.pos, [0.0, 0.0, -1.0], GREN_R + 0.05, col) {
                            let fn_z = fh.normal[2].abs();
                            if fn_z >= 0.55 {
                                p.pos[2] = fh.point[2] + GREN_R;
                                p.vel = [0.0; 3];
                                resting = true;
                            }
                        }
                    }

                    if !resting {
                        p.vel[2] += gren_grav * DT;
                        if is_plasma {
                            if (self.tick_count & 1) == 0 {
                                self.spawn_particle(p.pos, [0.0, 0.0, 0.12], 0xFFFF_C830, 0.055, 5);
                            }
                        } else if pre_spd2 > 0.45 {
                            // Classic Halo CE pale grey-white frag smoke trail so arc & bounces read clearly at 480x272!
                            self.spawn_particle(p.pos, [0.0, 0.0, 0.16], 0xB8DC_E4EC, 0.052, 9);
                        }

                        let mut stuck_now = false;
                        if is_plasma {
                            let step = [p.vel[0] * DT, p.vel[1] * DT, p.vel[2] * DT];
                            let step_len = sqrtf_approx(step[0] * step[0] + step[1] * step[1] + step[2] * step[2]);
                            if step_len > 1e-4 {
                                let dir = [step[0] / step_len, step[1] / step_len, step[2] / step_len];
                                for bi in 0..MAX_BIPEDS {
                                    if bi == owner_idx || !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.is_blocked_friendly_fire(owner_idx, bi) {
                                        continue;
                                    }
                                    let tc = [self.bipeds[bi].pos[0], self.bipeds[bi].pos[1], self.bipeds[bi].pos[2] + 0.42];
                                    let oc = [tc[0] - p.pos[0], tc[1] - p.pos[1], tc[2] - p.pos[2]];
                                    let proj = (oc[0] * dir[0] + oc[1] * dir[1] + oc[2] * dir[2]).clamp(0.0, step_len + 0.12);
                                    let dx = p.pos[0] + dir[0] * proj - tc[0];
                                    let dy = p.pos[1] + dir[1] * proj - tc[1];
                                    let dz = p.pos[2] + dir[2] * proj - tc[2];
                                    if dx * dx + dy * dy + dz * dz <= 0.42 * 0.42 {
                                        p.stuck_biped = bi as i16;
                                        p.stuck_offset = [
                                            (p.pos[0] + dir[0] * proj - self.bipeds[bi].pos[0]).clamp(-0.22, 0.22),
                                            (p.pos[1] + dir[1] * proj - self.bipeds[bi].pos[1]).clamp(-0.22, 0.22),
                                            (p.pos[2] + dir[2] * proj - self.bipeds[bi].pos[2]).clamp(0.18, 0.62),
                                        ];
                                        p.pos = [
                                            self.bipeds[bi].pos[0] + p.stuck_offset[0],
                                            self.bipeds[bi].pos[1] + p.stuck_offset[1],
                                            self.bipeds[bi].pos[2] + p.stuck_offset[2],
                                        ];
                                        p.vel = [0.0; 3];
                                        p.bounced = true;
                                        p.fuse_ticks = p.fuse_ticks.min(45);
                                        self.audio_queue.push_3d(pack_format::SoundId::PlasmaRifleHit, p.pos, 0.95);
                                        if owner_idx == self.player_index {
                                            self.last_shot_hit = true;
                                            self.trigger_hitmarker(false);
                                        }
                                        stuck_now = true;
                                        break;
                                    }
                                }
                            }
                        }

                        // Swept multi-bounce solver (up to 3 rebounds/tick): immune to inverted BSP normals & floor tunneling!
                        if !stuck_now {
                            let mut rem_dt = DT;
                            for _bounce_iter in 0..3 {
                                if rem_dt <= 1e-4 {
                                    break;
                                }
                                let step = [p.vel[0] * rem_dt, p.vel[1] * rem_dt, p.vel[2] * rem_dt];
                                let step_len = sqrtf_approx(step[0] * step[0] + step[1] * step[1] + step[2] * step[2]);
                                if step_len <= 1e-5 {
                                    break;
                                }
                                let dir = [step[0] / step_len, step[1] / step_len, step[2] / step_len];
                                if let Some(hit) = self.raycast_all(p.pos, dir, step_len + GREN_R, col) {
                                    // Always orient surface normal strictly against incoming motion (handles inverted CW BSP faces!)
                                    let raw_dn = dir[0] * hit.normal[0] + dir[1] * hit.normal[1] + dir[2] * hit.normal[2];
                                    let n = if raw_dn > 0.0 {
                                        [-hit.normal[0], -hit.normal[1], -hit.normal[2]]
                                    } else {
                                        hit.normal
                                    };
                                    let prev_gpos = p.pos;
                                    p.pos = [
                                        hit.point[0] + n[0] * GREN_R,
                                        hit.point[1] + n[1] * GREN_R,
                                        hit.point[2] + n[2] * GREN_R,
                                    ];
                                    let used = ((hit.t - GREN_R).max(0.0) / step_len).clamp(0.0, 1.0);
                                    rem_dt *= (1.0 - used).max(0.0);

                                    if is_plasma {
                                        if let Some((svi, vh)) = self.raycast_vehicle(prev_gpos, dir, hit.t + 0.04, None) {
                                            p.stuck_biped = -10 - (svi as i16);
                                            p.stuck_offset = self.vehicles[svi].world_to_local(vh.point);
                                            p.pos = vh.point;
                                            p.vel = [0.0; 3];
                                            p.bounced = true;
                                            p.fuse_ticks = p.fuse_ticks.min(45);
                                            self.audio_queue.push_3d(pack_format::SoundId::PlasmaRifleHit, vh.point, 0.92);
                                            if owner_idx == self.player_index {
                                                self.last_shot_hit = true;
                                                self.trigger_hitmarker(false);
                                            }
                                        } else {
                                            p.stuck_biped = -2;
                                            p.vel = [0.0; 3];
                                            p.bounced = true;
                                            p.fuse_ticks = p.fuse_ticks.min(45);
                                            self.audio_queue.push_3d(pack_format::SoundId::PlasmaRifleHit, hit.point, 0.72);
                                        }
                                        break;
                                    } else {
                                        let vn = (p.vel[0] * n[0] + p.vel[1] * n[1] + p.vel[2] * n[2]).min(0.0);
                                        let impact_spd = -vn;
                                        let vn_x = vn * n[0];
                                        let vn_y = vn * n[1];
                                        let vn_z = vn * n[2];
                                        let vt_x = p.vel[0] - vn_x;
                                        let vt_y = p.vel[1] - vn_y;
                                        let vt_z = p.vel[2] - vn_z;
                                        let is_floor = n[2] >= 0.55;
                                        let (bounce_e, fric) = if !is_floor {
                                            // Crisp Halo CE wall/corner bank shot!
                                            (0.56f32, 0.84f32)
                                        } else if impact_spd > 0.90 {
                                            // Lively Halo CE ground bounce!
                                            (0.54f32, 0.78f32)
                                        } else if impact_spd > 0.35 {
                                            // Secondary smaller hop before roll!
                                            (0.34f32, 0.74f32)
                                        } else {
                                            // Rolling smoothly along floor!
                                            (0.0f32, 0.78f32)
                                        };
                                        p.vel[0] = vt_x * fric - vn_x * bounce_e;
                                        p.vel[1] = vt_y * fric - vn_y * bounce_e;
                                        p.vel[2] = vt_z * fric - vn_z * bounce_e;
                                        if !p.bounced {
                                            p.bounced = true;
                                            p.fuse_ticks = p.fuse_ticks.min(36);
                                        }
                                        if impact_spd > 0.55 {
                                            let vol = (impact_spd * 0.22).clamp(0.45, 0.92);
                                            self.audio_queue.push_3d(pack_format::SoundId::FragBounce, hit.point, vol);
                                            // Subtle ground bounce dust/spark puffs so impacts read cleanly on PSP!
                                            let bpt = [
                                                hit.point[0] + n[0] * 0.03,
                                                hit.point[1] + n[1] * 0.03,
                                                hit.point[2] + n[2] * 0.03,
                                            ];
                                            self.spawn_particle(bpt, [n[0] * 0.9 + 0.45, n[1] * 0.9 - 0.35, n[2] * 1.1 + 0.4], 0xD0A8_D0E4, 0.068, 8);
                                            self.spawn_particle(bpt, [n[0] * 0.9 - 0.45, n[1] * 0.9 + 0.35, n[2] * 1.0 + 0.3], 0xB898_BCC8, 0.060, 7);
                                            self.spawn_particle(bpt, [n[0] * 1.2, n[1] * 1.2, n[2] * 1.4 + 0.5], 0xE8B8_E8FF, 0.048, 5);
                                        }
                                        if bounce_e == 0.0 {
                                            // Advance remaining rolling fraction safely along floor tangent
                                            if rem_dt > 1e-4 {
                                                let rstep = [p.vel[0] * rem_dt, p.vel[1] * rem_dt, p.vel[2] * rem_dt];
                                                let rlen = sqrtf_approx(rstep[0] * rstep[0] + rstep[1] * rstep[1] + rstep[2] * rstep[2]);
                                                if rlen > 1e-5 {
                                                    let rdir = [rstep[0] / rlen, rstep[1] / rlen, rstep[2] / rlen];
                                                    if self.raycast_all(p.pos, rdir, rlen + GREN_R, col).is_none() {
                                                        p.pos[0] += rstep[0];
                                                        p.pos[1] += rstep[1];
                                                        p.pos[2] += rstep[2];
                                                    }
                                                }
                                            }
                                            break;
                                        }
                                    }
                                } else {
                                    p.pos = [p.pos[0] + step[0], p.pos[1] + step[1], p.pos[2] + step[2]];
                                    break;
                                }
                            }
                            // Sphere-radius floor clearance check for shallow grazing trajectories (prevents sinking < GREN_R before ray hits!)
                            if !is_plasma {
                                let probe_orig = [p.pos[0], p.pos[1], p.pos[2] + GREN_R];
                                if let Some(fh) = self.raycast_all(probe_orig, [0.0, 0.0, -1.0], GREN_R * 2.05, col) {
                                    let floor_z = fh.point[2];
                                    if fh.normal[2].abs() >= 0.55 && p.pos[2] < floor_z + GREN_R {
                                        p.pos[2] = floor_z + GREN_R;
                                        if p.vel[2] < 0.0 {
                                            let impact_spd = -p.vel[2];
                                            let (bounce_e, fric) = if impact_spd > 0.90 {
                                                (0.54f32, 0.78f32)
                                            } else if impact_spd > 0.35 {
                                                (0.34f32, 0.74f32)
                                            } else {
                                                (0.0f32, 0.80f32)
                                            };
                                            p.vel[0] *= fric;
                                            p.vel[1] *= fric;
                                            p.vel[2] = impact_spd * bounce_e;
                                            if !p.bounced {
                                                p.bounced = true;
                                                p.fuse_ticks = p.fuse_ticks.min(36);
                                            }
                                            if impact_spd > 0.55 {
                                                let vol = (impact_spd * 0.22).clamp(0.45, 0.92);
                                                self.audio_queue.push_3d(pack_format::SoundId::FragBounce, fh.point, vol);
                                                let bpt = [fh.point[0], fh.point[1], floor_z + 0.03];
                                                self.spawn_particle(bpt, [0.45, -0.35, 1.3], 0xD0A8_D0E4, 0.068, 8);
                                                self.spawn_particle(bpt, [-0.45, 0.35, 1.1], 0xB898_BCC8, 0.060, 7);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if p.fuse_ticks > 0 {
                    p.fuse_ticks -= 1;
                    self.projectiles[i] = p;
                } else {
                    // Exact retail Xbox Halo CE (`bloodgulch.map` `.jpt!` + OpenCE `damage.c:2580-2603`):
                    // - Plasma Grenade: tighter `2.00 wu` cutoff (`0.50 wu` core) + guaranteed `260` direct stick kill!
                    // - Frag Grenade: `2.50 wu` cutoff (`0.45 wu` lethal underfoot core), smoothly dropping to `0.0`
                    //   at `cutoff_r` (no artificial 15% damage floor past the edge!).
                    let (core_r, blast_r) = if is_plasma { (0.50f32, 2.00f32) } else { (0.50f32, 2.50f32) };
                    let base_dmg = 155.0f32;
                    for bi in 0..MAX_BIPEDS {
                        if !self.bipeds[bi].active || self.is_blocked_friendly_fire(owner_idx, bi) {
                            continue;
                        }
                        if self.bipeds[bi].health <= 0.0 {
                            if self.ai[bi].flood_feign_ticks > 0 {
                                let bp = self.bipeds[bi].pos;
                                let (dx, dy, dz) = (bp[0] - p.pos[0], bp[1] - p.pos[1], bp[2] - p.pos[2]);
                                if dx * dx + dy * dy + dz * dz < blast_r * blast_r {
                                    self.mutilate_feigning_flood_corpse(owner_idx, bi, bp, col);
                                }
                            }
                            continue;
                        }
                        let dx = self.bipeds[bi].pos[0] - p.pos[0];
                        let dy = self.bipeds[bi].pos[1] - p.pos[1];
                        let dz = (self.bipeds[bi].pos[2] + 0.35) - p.pos[2];
                        let direct_stick = is_plasma && p.stuck_biped == bi as i16;
                        let d2 = dx * dx + dy * dy + dz * dz;
                        if !direct_stick && d2 >= blast_r * blast_r {
                            continue;
                        }
                        let d = sqrtf_approx(d2);
                        let blast_blocked = !direct_stick && d > 0.35 && {
                            let bo = [p.pos[0], p.pos[1], p.pos[2] + 0.14];
                            let bx = self.bipeds[bi].pos[0] - bo[0];
                            let by = self.bipeds[bi].pos[1] - bo[1];
                            let bz = (self.bipeds[bi].pos[2] + 0.42) - bo[2];
                            let bd = sqrtf_approx(bx * bx + by * by + bz * bz).max(0.05);
                            self.raycast_all_blocked(bo, [bx / bd, by / bd, bz / bd], (bd - 0.22).max(0.05), col)
                        };
                        if !blast_blocked && (direct_stick || d < blast_r) {
                            let falloff = if direct_stick || d <= core_r {
                                1.0
                            } else {
                                let t = ((blast_r - d) / (blast_r - core_r)).clamp(0.0, 1.0);
                                t * (0.60 + 0.40 * t)
                            };
                            let is_camp = (!duel
                                && !pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id))
                                || self.firefight.active;
                            let owner_is_enemy_ai = owner_idx < MAX_BIPEDS
                                && !self.bipeds[owner_idx].is_player
                                && self.ai[owner_idx].enabled;
                            let ai_grenade_scale = if is_camp && owner_is_enemy_ai {
                                if owner_team == self.bipeds[bi].team {
                                    // Campaign / Firefight friendly-fire AI grenades never squad-wipe teammates or allies!
                                    0.12f32
                                } else if self.bipeds[bi].is_player {
                                    match self.difficulty {
                                        pack_format::campaign::Difficulty::Easy => 0.35f32,
                                        pack_format::campaign::Difficulty::Normal => 0.56f32,
                                        pack_format::campaign::Difficulty::Heroic => 0.85f32,
                                        pack_format::campaign::Difficulty::Legendary => 1.05f32,
                                    }
                                } else if self.bipeds[bi].team == ai::TEAM_HUMAN {
                                    match self.difficulty {
                                        pack_format::campaign::Difficulty::Easy => 0.38f32,
                                        pack_format::campaign::Difficulty::Normal => 0.52f32,
                                        pack_format::campaign::Difficulty::Heroic => 0.82f32,
                                        pack_format::campaign::Difficulty::Legendary => 1.00f32,
                                    }
                                } else {
                                    1.0f32
                                }
                            } else {
                                1.0f32
                            };
                            let dmg = if direct_stick {
                                if is_camp && owner_is_enemy_ai && owner_team == self.bipeds[bi].team {
                                    32.0
                                } else {
                                    260.0
                                }
                            } else {
                                base_dmg * falloff * ai_grenade_scale
                            };
                            let ps = self.bipeds[bi].shield;
                            let ph = self.bipeds[bi].health;
                            self.bipeds[bi].last_hit_flags = if direct_stick {
                                halo_net::play::KILL_FLAG_STICKY
                            } else {
                                0
                            };
                            self.bipeds[bi].apply_damage_ext(dmg, owner_idx == self.player_index);
                            let inv_d = if d > 0.05 { 1.0 / d } else { 0.0 };
                            let imp = 4.6 * falloff;
                            self.bipeds[bi].vel[0] += dx * inv_d * imp;
                            self.bipeds[bi].vel[1] += dy * inv_d * imp;
                            self.bipeds[bi].vel[2] += (dz * inv_d + 0.48) * imp;
                            self.bipeds[bi].on_ground = false;
                            if ph > 0.0 && self.bipeds[bi].health <= 0.0 {
                                self.ai[bi].flood_perma_kill = true;
                                let gpow = if direct_stick { 1.25 } else if is_plasma { 1.12 } else { 1.05 };
                                self.launch_explosive_death(bi, p.pos, falloff, gpow);
                            }
                            self.emit_damage_audio(bi, ps, ph);
                            contact(owner_idx, bi);
                            if owner_idx == self.player_index && bi != self.player_index {
                                self.last_shot_hit = true;
                                self.trigger_hitmarker(ps > 0.0 && self.bipeds[bi].shield <= 0.0);
                            }
                            if ph > 0.0 && self.bipeds[bi].health <= 0.0 {
                                self.record_kill_and_blood(owner_idx, bi, col);
                            } else if self.bipeds[bi].shield <= 0.0 {
                                self.spawn_blood_splatter_for(
                                    bi,
                                    [self.bipeds[bi].pos[0], self.bipeds[bi].pos[1], self.bipeds[bi].pos[2] + 0.42],
                                    false,
                                    col,
                                );
                            }
                        }
                    }
                    let stuck_vi = if is_plasma && p.stuck_biped <= -10 {
                        Some((-(p.stuck_biped + 10)) as usize)
                    } else {
                        None
                    };
                    let veh_blast_r = blast_r * 1.35 + 0.85;
                    for vi in 0..vehicle::MAX_VEHICLES {
                        if !self.vehicles[vi].active { continue; }
                        self.vehicles[vi].apply_explosion_impulse(p.pos, 6.2, 4.4, blast_r * 1.35);
                        let com = self.vehicles[vi].com_world();
                        let dx = com[0] - p.pos[0];
                        let dy = com[1] - p.pos[1];
                        let dz = com[2] - p.pos[2];
                        let d = sqrtf_approx(dx * dx + dy * dy + dz * dz);
                        let direct_veh = stuck_vi == Some(vi);
                        if direct_veh || d < veh_blast_r {
                            let falloff = if direct_veh || d <= 1.85 {
                                1.0
                            } else {
                                ((veh_blast_r - d) / (veh_blast_r - 1.85)).clamp(0.0, 1.0)
                            };
                            let g_dmg = if is_plasma { 260.0 } else { 195.0 } * falloff;
                            self.damage_vehicle(vi, g_dmg, owner_idx, p.pos, true, col);
                            contact(owner_idx, usize::MAX);
                        }
                    }
                    let sprobe = [p.pos[0], p.pos[1], p.pos[2] + 0.35];
                    if let Some(sh) = self.raycast_all(sprobe, [0.0, 0.0, -1.0], 2.5, col) {
                        self.add_blood_or_scorch_decal(sh.point, sh.normal, DECAL_SCORCH, 0.65);
                    }
                    {
                        let pp = self.bipeds[self.player_index].pos;
                        let pdx = pp[0] - p.pos[0];
                        let pdy = pp[1] - p.pos[1];
                        let pdz = pp[2] - p.pos[2];
                        let pd = sqrtf_approx(pdx * pdx + pdy * pdy + pdz * pdz);
                        if pd < 6.0 {
                            self.hs_vm.add_explosion_shake((1.0 - pd / 6.0) * 0.85);
                        }
                    }
                    self.shatter_glass_at_col(p.pos, blast_r * 1.25, col);
                    self.emit_sound(p.pos, 42.0, owner_team);
                    self.impact(&mut effects, ImpactKind::Blast, p.pos, [0.; 3]);
                    if is_plasma {
                        for k in 0..8 {
                            let ang = (k as f32) * (core::f32::consts::TAU / 8.0);
                            let (sa, ca) = sim_sin_cos(ang);
                            self.spawn_particle(p.pos, [ca * 2.8, sa * 2.8, 2.3], 0xFFFF_D840, 0.22, 14);
                        }
                    }
                    self.projectiles[i].active = false;
                }
            } else {
                // Iconic Halo CE M41 SPNKr Rocket exhaust contrail & fiery thruster sparks!
                if p.kind == ProjectileKind::Rocket {
                    if (self.tick_count & 1) == 0 {
                        self.spawn_particle(p.pos, [0.0, 0.0, 0.22], 0xB8DC_DCDC, 0.095, 14);
                        self.spawn_particle(p.pos, [-p.vel[0] * 0.08, -p.vel[1] * 0.08, 0.08], 0xF028_98FF, 0.075, 4);
                    }
                }
                // Ballistic mortar arc + radioactive-green vapor trail for Hunter Fuel Rod Cannon!
                if p.kind == ProjectileKind::FuelRod {
                    p.vel[2] -= 3.6 * DT;
                    if (self.tick_count & 3) == 0 {
                        self.spawn_particle(p.pos, [0.0, 0.0, 0.14], 0xA830_FF50, 0.055, 5);
                    }
                }
                // Homing steering for Covenant Needler crystals & Jackal Overcharged EMP Plasma Pistol bolts!
                if matches!(p.kind, ProjectileKind::Needle | ProjectileKind::OverchargedPlasma) {
                    let is_emp_bolt = p.kind == ProjectileKind::OverchargedPlasma;
                    let spd = sqrtf_approx(p.vel[0] * p.vel[0] + p.vel[1] * p.vel[1] + p.vel[2] * p.vel[2]).max(1.0);
                    let cur_dir = [p.vel[0] / spd, p.vel[1] / spd, p.vel[2] / spd];
                    let mut best_home: Option<([f32; 3], f32)> = None;
                    let owner_veh = if owner_idx < MAX_BIPEDS {
                        self.biped_vehicle(owner_idx).map(|(vi, _)| vi)
                    } else {
                        None
                    };
                    for (bi, tb) in self.bipeds.iter().enumerate() {
                        if bi == owner_idx || !tb.active || tb.health <= 0.0 || tb.team == owner_team {
                            continue;
                        }
                        if owner_veh.is_some()
                            && self.biped_vehicle(bi).map(|(vi, _)| vi) == owner_veh
                        {
                            continue;
                        }
                        let tc = [tb.pos[0], tb.pos[1], tb.pos[2] + 0.44];
                        let dx = tc[0] - p.pos[0];
                        let dy = tc[1] - p.pos[1];
                        let dz = tc[2] - p.pos[2];
                        let d2 = dx * dx + dy * dy + dz * dz;
                        if d2 > 20.0 * 20.0 || d2 < 0.02 {
                            continue;
                        }
                        let inv_d = 1.0 / sqrtf_approx(d2);
                        let td = [dx * inv_d, dy * inv_d, dz * inv_d];
                        let dot = td[0] * cur_dir[0] + td[1] * cur_dir[1] + td[2] * cur_dir[2];
                        if dot > (if is_emp_bolt { 0.72 } else { 0.62 }) && best_home.map_or(true, |(_, bd)| dot > bd) {
                            best_home = Some((td, dot));
                        }
                    }
                    if let Some((td, _)) = best_home {
                        let base_turn = if duel || owner_idx == self.player_index {
                            0.095f32
                        } else {
                            match self.difficulty {
                                pack_format::campaign::Difficulty::Easy => 0.032f32,
                                pack_format::campaign::Difficulty::Normal => 0.045f32,
                                pack_format::campaign::Difficulty::Heroic => 0.062f32,
                                pack_format::campaign::Difficulty::Legendary => 0.080f32,
                            }
                        };
                        let turn = if is_emp_bolt { base_turn * 0.85 } else { base_turn };
                        let nx = cur_dir[0] + (td[0] - cur_dir[0]) * turn;
                        let ny = cur_dir[1] + (td[1] - cur_dir[1]) * turn;
                        let nz = cur_dir[2] + (td[2] - cur_dir[2]) * turn;
                        let nl = sqrtf_approx(nx * nx + ny * ny + nz * nz).max(1e-4);
                        p.vel = [nx / nl * spd, ny / nl * spd, nz / nl * spd];
                    }
                    if (self.tick_count & 3) == 0 && is_emp_bolt {
                        self.spawn_particle(p.pos, [0.0, 0.0, 0.08], 0xA040_FF68, 0.042, 4);
                    } else if (self.tick_count & 7) == 0 && !is_emp_bolt {
                        self.spawn_particle(p.pos, [0.0, 0.0, 0.08], 0x80FF_58FF, 0.018, 2);
                    }
                }
                // PlasmaBolt, Bullet, or Homing Needle: trajectory with world & biped impact detection
                let step = [p.vel[0] * DT, p.vel[1] * DT, p.vel[2] * DT];
                let step_len = sqrtf_approx(step[0] * step[0] + step[1] * step[1] + step[2] * step[2]);
                let mut hit_something = false;
                if step_len > 1e-5 {
                    let dir = [step[0] / step_len, step[1] / step_len, step[2] / step_len];
                    let owner_veh = if owner_idx < MAX_BIPEDS {
                        self.biped_vehicle(owner_idx).map(|(vi, _)| vi)
                    } else {
                        None
                    };
                    let world_hit = self.raycast_all_ignoring_vehicle(p.pos, dir, step_len + 0.04, col, owner_veh);
                    let max_bt = world_hit.map_or(step_len + 0.04, |h| h.t);

                    // Check opposing bipeds along segment using exact vertical capsule + strict cover occlusion
                    // so bullets/plasma/rockets hitting the front of a building wall, rock, or tree NEVER wall-bang!
                    let mut hit_b: Option<(usize, f32)> = None;
                    let pb_end_x = p.pos[0] + dir[0] * max_bt;
                    let pb_end_y = p.pos[1] + dir[1] * max_bt;
                    let pb_x_lo = p.pos[0].min(pb_end_x) - 0.65;
                    let pb_x_hi = p.pos[0].max(pb_end_x) + 0.65;
                    let pb_y_lo = p.pos[1].min(pb_end_y) - 0.65;
                    let pb_y_hi = p.pos[1].max(pb_end_y) + 0.65;
                    let allow_proj_ff = self.allows_mp_friendly_fire();
                    for (bi, tb) in self.bipeds.iter().enumerate() {
                        if bi == owner_idx || !tb.active || tb.health <= 0.0 || (tb.team == owner_team && !allow_proj_ff) {
                            continue;
                        }
                        if owner_veh.is_some()
                            && self.biped_vehicle(bi).map(|(vi, _)| vi) == owner_veh
                        {
                            continue;
                        }
                        if tb.pos[0] < pb_x_lo || tb.pos[0] > pb_x_hi || tb.pos[1] < pb_y_lo || tb.pos[1] > pb_y_hi {
                            continue;
                        }
                        let (z_lo, z_hi, base_hr, _, _, _) = tb.hit_capsule();
                        let ai_shooting_player = tb.is_player
                            && owner_idx < MAX_BIPEDS
                            && !self.bipeds[owner_idx].is_player
                            && self.ai[owner_idx].enabled;
                        let hit_r = if (!duel || self.firefight.active) && ai_shooting_player {
                            base_hr.min(0.24)
                        } else {
                            base_hr.max(0.32)
                        };
                        let z0 = tb.pos[2] + z_lo;
                        let seg_len = (z_hi - z_lo).max(0.01);
                        let wx = p.pos[0] - tb.pos[0];
                        let wy = p.pos[1] - tb.pos[1];
                        let wz = p.pos[2] - z0;
                        let b_dot = dir[2];
                        let d_w = dir[0] * wx + dir[1] * wy + dir[2] * wz;
                        let denom = 1.0 - b_dot * b_dot;
                        let s_seg = if denom > 1e-5 {
                            ((wz - b_dot * d_w) / denom).clamp(0.0, seg_len)
                        } else if b_dot < 0.0 {
                            seg_len
                        } else {
                            0.0
                        };
                        let qx = tb.pos[0] - p.pos[0];
                        let qy = tb.pos[1] - p.pos[1];
                        let qz = (z0 + s_seg) - p.pos[2];
                        let proj = qx * dir[0] + qy * dir[1] + qz * dir[2];
                        if proj < -hit_r || proj > max_bt + hit_r {
                            continue;
                        }
                        let perp_sq = (qx * qx + qy * qy + qz * qz) - proj * proj;
                        let hr2 = hit_r * hit_r;
                        if perp_sq <= hr2 {
                            let half_chord = sqrtf_approx((hr2 - perp_sq).max(0.0));
                            let entry_t = (proj - half_chord).max(0.0);
                            // Reject if solid building/rock/tree sits in front of the biped's capsule axis!
                            let behind_cover = world_hit.is_some() && proj > max_bt;
                            if !behind_cover
                                && entry_t < max_bt
                                && hit_b.map_or(true, |(_, bt)| entry_t < bt)
                            {
                                hit_b = Some((bi, entry_t));
                            }
                        }
                    }

                    let mut rocket_veh_hit: Option<(usize, [f32; 3])> = None;
                    if matches!(p.kind, ProjectileKind::Rocket | ProjectileKind::FuelRod) {
                        if let Some((vi, vh)) = self.raycast_vehicle(p.pos, dir, max_bt + 0.04, owner_veh) {
                            if vh.t <= max_bt + 0.02 {
                                rocket_veh_hit = Some((vi, vh.point));
                            }
                        }
                        if rocket_veh_hit.is_none() && world_hit.is_none() {
                            let next_p = [p.pos[0] + step[0], p.pos[1] + step[1], p.pos[2] + step[2]];
                            for (vi, v) in self.vehicles.iter().enumerate() {
                                if !v.active || owner_veh == Some(vi) || v.seats.contains(&(p.owner_biped as i16)) {
                                    continue;
                                }
                                let vx = next_p[0] - v.pos[0];
                                let vy = next_p[1] - v.pos[1];
                                let vz = next_p[2] - (v.pos[2] + 0.55);
                                let hr = if v.kind == vehicle::VehicleKind::Scorpion { 1.85 } else { 1.55 };
                                if vx * vx + vy * vy + vz * vz <= hr * hr {
                                    rocket_veh_hit = Some((vi, next_p));
                                    break;
                                }
                            }
                        }
                    }

                    let rocket_detonate = if p.kind == ProjectileKind::Rocket {
                        if let Some((_bi, ht)) = hit_b {
                            Some([p.pos[0] + dir[0] * ht, p.pos[1] + dir[1] * ht, p.pos[2] + dir[2] * ht])
                        } else if let Some((_vi, vp)) = rocket_veh_hit {
                            Some(vp)
                        } else if let Some(wh) = world_hit {
                            // Pull detonation origin 0.08 wu off the impact plane along surface normal so
                            // explosion splash occlusion rays start cleanly on this side of thin walls/rocks!
                            Some([
                                wh.point[0] + wh.normal[0] * 0.08,
                                wh.point[1] + wh.normal[1] * 0.08,
                                wh.point[2] + wh.normal[2] * 0.08,
                            ])
                        } else if p.fuse_ticks == 0 {
                            Some(p.pos)
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    let fuel_rod_detonate = if p.kind == ProjectileKind::FuelRod {
                        if let Some((_bi, ht)) = hit_b {
                            Some([p.pos[0] + dir[0] * ht, p.pos[1] + dir[1] * ht, p.pos[2] + dir[2] * ht])
                        } else if let Some((_vi, vp)) = rocket_veh_hit {
                            Some(vp)
                        } else {
                            world_hit.map(|wh| [
                                wh.point[0] + wh.normal[0] * 0.08,
                                wh.point[1] + wh.normal[1] * 0.08,
                                wh.point[2] + wh.normal[2] * 0.08,
                            ])
                        }
                    } else {
                        None
                    };

                    if let Some(ep) = rocket_detonate {
                        // Authentic Halo CE M41 SPNKr Rocket Launcher explosion (`rocket launcher\explosion.jpt!`:
                        // 1.45 wu full-damage inner lethal core -> 4.20 wu outer blast, 340 peak dmg -> lethal up to ~2.95 wu)!
                        let blast_r = 4.20f32;
                        let core_r = 1.45f32;
                        for bi in 0..MAX_BIPEDS {
                            if !self.bipeds[bi].active || self.is_blocked_friendly_fire(owner_idx, bi) {
                                continue;
                            }
                            if self.bipeds[bi].health <= 0.0 {
                                if self.ai[bi].flood_feign_ticks > 0 {
                                    let bp = self.bipeds[bi].pos;
                                    let (dx, dy, dz) = (bp[0] - ep[0], bp[1] - ep[1], bp[2] - ep[2]);
                                    if dx * dx + dy * dy + dz * dz < blast_r * blast_r {
                                        self.mutilate_feigning_flood_corpse(owner_idx, bi, bp, col);
                                    }
                                }
                                continue;
                            }
                            let bp = self.bipeds[bi].pos;
                            let dx = bp[0] - ep[0];
                            let dy = bp[1] - ep[1];
                            let dz = (bp[2] + 0.42) - ep[2];
                            let d2 = dx * dx + dy * dy + dz * dz;
                            if d2 >= blast_r * blast_r {
                                continue;
                            }
                            let d = sqrtf_approx(d2);
                            let rl_blocked = d > 0.45 && {
                                let bo = [ep[0], ep[1], ep[2] + 0.28];
                                let bx = bp[0] - bo[0];
                                let by = bp[1] - bo[1];
                                let bz = (bp[2] + 0.46) - bo[2];
                                let bd = sqrtf_approx(bx * bx + by * by + bz * bz).max(0.05);
                                self.raycast_all_blocked(bo, [bx / bd, by / bd, bz / bd], (bd - 0.28).max(0.05), col)
                            };
                            if !rl_blocked {
                                let falloff = if d <= core_r {
                                    1.0
                                } else {
                                    ((blast_r - d) / (blast_r - core_r)).clamp(0.0, 1.0)
                                };
                                let owner_is_ai = owner_idx < MAX_BIPEDS
                                    && !self.bipeds[owner_idx].is_player
                                    && self.ai[owner_idx].enabled;
                                let dmg = if bi == owner_idx {
                                    240.0 * falloff
                                } else if self.bipeds[bi].is_player && owner_is_ai && (!duel || self.firefight.active) {
                                    230.0 * falloff * self.enemy_damage_multiplier()
                                } else {
                                    340.0 * falloff
                                };
                                let ps = self.bipeds[bi].shield;
                                let ph = self.bipeds[bi].health;
                                self.bipeds[bi].apply_damage_ext(dmg, owner_idx == self.player_index);
                                contact(owner_idx, bi);
                                let inv_d = 1.0 / d.max(0.15);
                                self.bipeds[bi].vel[0] += (dx * inv_d) * 5.8 * falloff;
                                self.bipeds[bi].vel[1] += (dy * inv_d) * 5.8 * falloff;
                                self.bipeds[bi].vel[2] += 3.2 * falloff;
                                self.bipeds[bi].on_ground = false;
                                self.bipeds[bi].wake();
                                if bi == self.player_index {
                                    self.last_damage_dir = [-dx * inv_d, -dy * inv_d];
                                    self.last_damage_ticks = 28;
                                } else {
                                    self.notify_ai_damaged(bi, owner_idx, dmg, ps);
                                }
                                if ph > 0.0 && self.bipeds[bi].health <= 0.0 {
                                    self.ai[bi].flood_perma_kill = true;
                                    self.launch_explosive_death(bi, ep, falloff, 1.35);
                                }
                                self.emit_damage_audio(bi, ps, ph);
                                if ph > 0.0 && self.bipeds[bi].health <= 0.0 {
                                    self.record_kill_and_blood(owner_idx, bi, col);
                                }
                            }
                        }
                        let veh_blast_r = 5.4f32;
                        let direct_vi = rocket_veh_hit.map(|(vi, _)| vi);
                        for vi in 0..vehicle::MAX_VEHICLES {
                            if !self.vehicles[vi].active {
                                continue;
                            }
                            self.vehicles[vi].apply_explosion_impulse(ep, 8.2, 5.6, veh_blast_r);
                            let com = self.vehicles[vi].com_world();
                            let dx = com[0] - ep[0];
                            let dy = com[1] - ep[1];
                            let dz = com[2] - ep[2];
                            let d = sqrtf_approx(dx * dx + dy * dy + dz * dz);
                            let is_direct = direct_vi == Some(vi);
                            if is_direct || d < 4.60 {
                                let falloff = if is_direct || d <= 1.65 {
                                    1.0
                                } else {
                                    ((4.60 - d) / (4.60 - 1.65)).clamp(0.0, 1.0)
                                };
                                self.damage_vehicle(vi, 340.0 * falloff, owner_idx, ep, true, col);
                                contact(owner_idx, usize::MAX);
                            }
                        }
                        if let Some(sh) = self.raycast_all([ep[0], ep[1], ep[2] + 0.45], [0.0, 0.0, -1.0], 2.8, col) {
                            self.add_blood_or_scorch_decal(sh.point, sh.normal, DECAL_SCORCH, 0.95);
                        }
                        {
                            let pp = self.bipeds[self.player_index].pos;
                            let (pdx, pdy, pdz) = (pp[0] - ep[0], pp[1] - ep[1], pp[2] - ep[2]);
                            let pd = sqrtf_approx(pdx * pdx + pdy * pdy + pdz * pdz);
                            if pd < 13.0 {
                                self.hs_vm.add_explosion_shake((1.0 - pd / 13.0) * 1.55);
                            }
                        }
                        self.shatter_glass_at_col(ep, blast_r * 1.25, col);
                        self.emit_sound(ep, 52.0, owner_team);
                        self.impact(&mut effects, ImpactKind::Blast, ep, [0.; 3]);
                        hit_something = true;
                    } else if let Some(ep) = fuel_rod_detonate {
                        // Authentic Halo CE Hunter Fuel Rod Cannon explosive radioactive-green plasma mortar!
                        let blast_r = 2.65f32;
                        let max_player_dmg = 56.0 * self.enemy_damage_multiplier();
                        for bi in 0..MAX_BIPEDS {
                            if !self.bipeds[bi].active || self.is_blocked_friendly_fire(owner_idx, bi) {
                                continue;
                            }
                            if self.bipeds[bi].health <= 0.0 {
                                if self.ai[bi].flood_feign_ticks > 0 {
                                    let bp = self.bipeds[bi].pos;
                                    let (dx, dy, dz) = (bp[0] - ep[0], bp[1] - ep[1], bp[2] - ep[2]);
                                    if dx * dx + dy * dy + dz * dz < blast_r * blast_r {
                                        self.mutilate_feigning_flood_corpse(owner_idx, bi, bp, col);
                                    }
                                }
                                continue;
                            }
                            let bp = self.bipeds[bi].pos;
                            let dx = bp[0] - ep[0];
                            let dy = bp[1] - ep[1];
                            let dz = (bp[2] + 0.40) - ep[2];
                            let d2 = dx * dx + dy * dy + dz * dz;
                            if d2 >= blast_r * blast_r {
                                continue;
                            }
                            let d = sqrtf_approx(d2);
                            let fr_blocked = d > 0.35 && {
                                let bo = [ep[0], ep[1], ep[2] + 0.14];
                                let bx = bp[0] - bo[0];
                                let by = bp[1] - bo[1];
                                let bz = (bp[2] + 0.42) - bo[2];
                                let bd = sqrtf_approx(bx * bx + by * by + bz * bz).max(0.05);
                                self.raycast_all_blocked(bo, [bx / bd, by / bd, bz / bd], (bd - 0.22).max(0.05), col)
                            };
                            if !fr_blocked {
                                let falloff = 1.0 - (d / blast_r);
                                let dmg = if self.bipeds[bi].is_player {
                                    max_player_dmg * falloff
                                } else {
                                    78.0 * falloff
                                };
                                let ps = self.bipeds[bi].shield;
                                let ph = self.bipeds[bi].health;
                                self.bipeds[bi].apply_damage_ext(dmg, owner_idx == self.player_index);
                                let inv_d = 1.0 / d.max(0.15);
                                self.bipeds[bi].vel[0] += (dx * inv_d) * 3.8 * falloff;
                                self.bipeds[bi].vel[1] += (dy * inv_d) * 3.8 * falloff;
                                self.bipeds[bi].vel[2] += 1.9 * falloff;
                                self.bipeds[bi].wake();
                                if bi == self.player_index {
                                    self.last_damage_dir = [-dx * inv_d, -dy * inv_d];
                                    self.last_damage_ticks = 26;
                                } else {
                                    self.notify_ai_damaged(bi, owner_idx, dmg, ps);
                                }
                                if ph > 0.0 && self.bipeds[bi].health <= 0.0 {
                                    self.ai[bi].flood_perma_kill = true;
                                    self.launch_explosive_death(bi, ep, falloff, 1.08);
                                }
                                self.emit_damage_audio(bi, ps, ph);
                                if ph > 0.0 && self.bipeds[bi].health <= 0.0 {
                                    self.record_kill_and_blood(owner_idx, bi, col);
                                }
                            }
                        }
                        let direct_vi = rocket_veh_hit.map(|(vi, _)| vi);
                        for vi in 0..vehicle::MAX_VEHICLES {
                            if !self.vehicles[vi].active {
                                continue;
                            }
                            self.vehicles[vi].apply_explosion_impulse(ep, 4.5, 2.8, 3.8);
                            let com = self.vehicles[vi].com_world();
                            let dx = com[0] - ep[0];
                            let dy = com[1] - ep[1];
                            let dz = com[2] - ep[2];
                            let d = sqrtf_approx(dx * dx + dy * dy + dz * dz);
                            let is_direct = direct_vi == Some(vi);
                            if is_direct || d < 3.80 {
                                let falloff = if is_direct || d <= 1.40 {
                                    1.0
                                } else {
                                    ((3.80 - d) / (3.80 - 1.40)).clamp(0.0, 1.0)
                                };
                                self.damage_vehicle(vi, 140.0 * falloff, owner_idx, ep, true, col);
                                contact(owner_idx, usize::MAX);
                            }
                        }
                        if let Some(sh) = self.raycast_all([ep[0], ep[1], ep[2] + 0.35], [0.0, 0.0, -1.0], 2.0, col) {
                            self.add_blood_or_scorch_decal(sh.point, sh.normal, DECAL_SCORCH, 0.58);
                        }
                        {
                            let pp = self.bipeds[self.player_index].pos;
                            let (pdx, pdy, pdz) = (pp[0] - ep[0], pp[1] - ep[1], pp[2] - ep[2]); let pd = sqrtf_approx(pdx * pdx + pdy * pdy + pdz * pdz);
                            if pd < 8.5 {
                                self.hs_vm.add_explosion_shake((1.0 - pd / 8.5) * 0.95);
                            }
                        }
                        self.emit_sound(ep, 36.0, owner_team);
                        self.audio_queue.push_3d(pack_format::SoundId::FragExplode, ep, 0.95);
                        for k in 0..8 {
                            let ang = (k as f32) * (core::f32::consts::TAU / 8.0);
                            let (sa, ca) = sim_sin_cos(ang);
                            self.spawn_particle(ep, [ca * 2.4, sa * 2.4, 2.0], 0xFF38_FF58, 0.17, 14);
                        }
                        hit_something = true;
                    } else if let Some((bi, ht)) = hit_b {
                        let is_needle = p.kind == ProjectileKind::Needle;
                        let is_emp = p.kind == ProjectileKind::OverchargedPlasma;
                        let mut jackal_blocked = false;
                        if self.ai[bi].actor_kind == ai::ACTOR_JACKAL
                            && !is_emp
                            && self.bipeds[bi].shield > 0.0
                            && self.bipeds[bi].flinch_ticks == 0
                        {
                            let (jsy, jcy) = sim_sin_cos(self.bipeds[bi].yaw);
                            let fdot = jcy * (-dir[0]) + jsy * (-dir[1]);
                            if fdot > 0.40 {
                                jackal_blocked = true;
                            }
                        }
                        let shooter_wk = if owner_idx < MAX_BIPEDS { self.ai[owner_idx].weapon_kind } else { 0 };
                        let owner_is_enemy_ai = owner_idx < MAX_BIPEDS
                            && !self.bipeds[owner_idx].is_player
                            && self.ai[owner_idx].enabled;
                        let target_is_player = self.bipeds[bi].is_player;
                        let is_camp_ai = !duel
                            && !pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id)
                            && owner_is_enemy_ai;
                        let camp_player_scale = if is_camp_ai {
                            match self.difficulty {
                                pack_format::campaign::Difficulty::Easy => 0.72f32,
                                pack_format::campaign::Difficulty::Normal => 0.64f32,
                                pack_format::campaign::Difficulty::Heroic => 0.90f32,
                                pack_format::campaign::Difficulty::Legendary => 1.00f32,
                            }
                        } else {
                            1.0f32
                        };
                        let dmg = if is_emp {
                            if target_is_player && owner_is_enemy_ai {
                                8.0 * self.enemy_damage_multiplier() * camp_player_scale
                            } else {
                                18.0
                            }
                        } else if is_needle {
                            if (!duel || self.firefight.active) && target_is_player && owner_is_enemy_ai {
                                2.6 * self.enemy_damage_multiplier() * camp_player_scale
                            } else if is_camp_ai && self.bipeds[bi].team == ai::TEAM_HUMAN {
                                3.6
                            } else {
                                6.5
                            }
                        } else if target_is_player && owner_is_enemy_ai {
                            let is_flood_shooter =
                                owner_idx < MAX_BIPEDS && ai::is_flood_actor(self.ai[owner_idx].actor_kind);
                            let base = match shooter_wk {
                                4 => 18.0, // Sniper Rifle
                                7 if is_flood_shooter => 1.3, // Flood Shotgun pellet (5 pellets/blast)
                                1 => 3.2,  // M6D Pistol
                                _ if p.kind == ProjectileKind::PlasmaBolt => 3.0,
                                _ => 2.5,  // Assault Rifle
                            };
                            let flood_scale = if is_flood_shooter { 0.52 } else { 1.0 };
                            base * self.enemy_damage_multiplier() * camp_player_scale * flood_scale
                        } else if effects.is_some()
                            && !owner_is_enemy_ai
                            && matches!(p.kind, ProjectileKind::Bullet | ProjectileKind::PlasmaBolt)
                        {
                            // Authoritative MP vehicle weapons: Warthog LAAG Chaingun (12.0) & Ghost Plasma (10.0).
                            if p.kind == ProjectileKind::PlasmaBolt { 10.0 } else { 12.0 }
                        } else if is_camp_ai && self.bipeds[bi].team == ai::TEAM_HUMAN {
                            // Campaign Covenant vs Marines: keep beach/corridor Marines alive and fighting alongside Chief!
                            let m_scale = match self.difficulty {
                                pack_format::campaign::Difficulty::Easy => 0.65f32,
                                pack_format::campaign::Difficulty::Normal => 0.85f32,
                                pack_format::campaign::Difficulty::Heroic => 1.15f32,
                                pack_format::campaign::Difficulty::Legendary => 1.35f32,
                            };
                            let base = match shooter_wk {
                                4 => 22.0,
                                1 => 8.5,
                                2 | 3 => 5.6, // Plasma Rifle / Pistol
                                _ => 5.8,
                            };
                            base * m_scale
                        } else if owner_idx != self.player_index {
                            // Weapon-authentic bot-vs-bot / AI-vs-AI damage so firefights produce brisk realistic kills!
                            match shooter_wk {
                                4 => 34.0, // Sniper Rifle: balanced high-impact shots between bots
                                1 => 15.0, // M6D Pistol
                                2 | 3 => 11.5, // Plasma Rifle / Pistol
                                _ => 9.5,  // Assault Rifle
                            }
                        } else if p.kind == ProjectileKind::PlasmaBolt {
                            10.0
                        } else {
                            8.0
                        };
                        let ps = self.bipeds[bi].shield;
                        let ph = self.bipeds[bi].health;
                        if is_emp {
                            // Authentic Halo CE Overcharged Plasma Pistol EMP: instantly strips shields!
                            if self.bipeds[bi].max_shield > 0.0 {
                                self.bipeds[bi].shield = 0.0;
                                self.bipeds[bi].shield_delay_ticks = 180;
                                self.bipeds[bi].shield_depleted_ticks = 52;
                            }
                            if self.ai[bi].actor_kind == ai::ACTOR_JACKAL {
                                self.bipeds[bi].flinch_ticks = 30;
                            }
                            self.bipeds[bi].apply_damage_ext(dmg, owner_idx == self.player_index);
                        } else if jackal_blocked {
                            let sh_chip = if p.kind == ProjectileKind::PlasmaBolt { dmg * 1.5 } else { dmg * 0.30 };
                            self.bipeds[bi].shield = (self.bipeds[bi].shield - sh_chip).max(0.0);
                            self.bipeds[bi].shield_delay_ticks = 180;
                            self.bipeds[bi].hit_flash_ticks = 14;
                            if self.bipeds[bi].shield <= 0.0 {
                                self.bipeds[bi].shield_depleted_ticks = 48;
                                self.bipeds[bi].flinch_ticks = 28;
                            }
                        } else {
                            let from_player = owner_idx == self.player_index;
                            if self.ai[bi].actor_kind == ai::ACTOR_JACKAL {
                                self.bipeds[bi].apply_health_damage_ext(dmg, from_player);
                                self.bipeds[bi].flinch_ticks = self.bipeds[bi].flinch_ticks.max(22);
                            } else {
                                self.bipeds[bi].apply_damage_ext(dmg, from_player);
                            }
                            if matches!(p.kind, ProjectileKind::PlasmaBolt | ProjectileKind::OverchargedPlasma) {
                                // Retail Halo CE Plasma Bolt stun (`units.c:5586`, 0.15s = 5 ticks)
                                self.bipeds[bi].stun_ticks = self.bipeds[bi].stun_ticks.max(5);
                            }
                            if is_needle {
                                contact(owner_idx, bi);
                                self.bipeds[bi].stuck_needles = self.bipeds[bi].stuck_needles.saturating_add(1).min(12);
                                self.bipeds[bi].needle_fuse_ticks = if self.bipeds[bi].stuck_needles >= 7 { 38 } else { 44 };
                                self.bipeds[bi].needle_owner = p.owner_biped;
                            } else if effects.is_some()
                                && matches!(p.kind, ProjectileKind::Bullet | ProjectileKind::PlasmaBolt)
                            {
                                contact(owner_idx, bi);
                            }
                        }
                        if bi == self.player_index {
                            let sx = self.bipeds[owner_idx].pos[0] - self.bipeds[bi].pos[0];
                            let sy = self.bipeds[owner_idx].pos[1] - self.bipeds[bi].pos[1];
                            let sl = sqrtf_approx(sx * sx + sy * sy).max(1e-4);
                            self.last_damage_dir = [sx / sl, sy / sl];
                            self.last_damage_ticks = 24;
                        } else {
                            self.notify_ai_damaged(bi, owner_idx, dmg, ps);
                        }
                        self.emit_damage_audio(bi, ps, ph);
                        let hp = [p.pos[0] + dir[0] * ht, p.pos[1] + dir[1] * ht, p.pos[2] + dir[2] * ht];
                        if ph > 0.0 && self.bipeds[bi].health <= 0.0 {
                            self.record_kill_and_blood(owner_idx, bi, col);
                        } else if self.bipeds[bi].shield <= 0.0 {
                            self.spawn_blood_splatter_for(bi, hp, false, col);
                        }
                        if is_needle {
                            self.impact(&mut effects, ImpactKind::NeedleHit, hp, [0.; 3]);
                        } else {
                            let plasma = p.kind == ProjectileKind::PlasmaBolt;
                            let sound = if plasma || is_emp { pack_format::SoundId::PlasmaRifleHit }
                                        else { pack_format::SoundId::BulletImpact };
                            self.audio_queue.push_3d(sound, hp, if is_emp { 0.95 } else { 0.75 });
                            let spark = if is_emp { 0xFF40_FF68 } else if plasma { 0xFFFF_F040 } else { 0xFF60_C0FF };
                            self.spawn_particle(hp, [0.0, 0.0, 0.7], spark, if is_emp { 0.12 } else { 0.055 }, if is_emp { 10 } else { 6 });
                        }
                        hit_something = true;
                    } else if let Some(wh) = world_hit {
                        if let Some((vi, vh)) = self.raycast_vehicle(p.pos, dir, max_bt + 0.05, owner_veh) {
                            let shooter_wk = if owner_idx < MAX_BIPEDS { self.ai[owner_idx].weapon_kind } else { 0 };
                            let v_dmg = match p.kind {
                                ProjectileKind::OverchargedPlasma => 45.0,
                                ProjectileKind::Bullet if owner_idx != self.player_index && shooter_wk == 4 => 42.0,
                                ProjectileKind::Bullet => 12.0,
                                ProjectileKind::PlasmaBolt => 11.0,
                                ProjectileKind::Needle => 8.0,
                                _ => 0.0,
                            };
                            if v_dmg > 0.0 {
                                self.damage_vehicle(vi, v_dmg, owner_idx, vh.point, false, col);
                                contact(owner_idx, usize::MAX);
                            }
                        } else if p.kind == ProjectileKind::Needle {
                            self.impact(&mut effects, ImpactKind::NeedleSurface, wh.point, wh.normal);
                        } else {
                            let is_plasma_p = matches!(p.kind, ProjectileKind::PlasmaBolt | ProjectileKind::OverchargedPlasma);
                            let spark = if p.kind == ProjectileKind::OverchargedPlasma { 0xFF40_FF68 }
                                else if p.kind == ProjectileKind::PlasmaBolt { 0xFFFF_D030 } else { 0xFFE0_E0E0 };
                            self.spawn_particle(wh.point, wh.normal.map(|n| n*0.8), spark, 0.05, 5);
                            if is_plasma_p {
                                let rad = if p.kind == ProjectileKind::OverchargedPlasma { 0.17 } else { 0.11 };
                                self.add_decal_kind(wh.point, wh.normal, DECAL_PLASMA_BURN, rad);
                            } else {
                                self.add_decal(wh.point, wh.normal);
                            }
                        }
                        hit_something = true;
                    } else {
                        p.pos = [p.pos[0] + step[0], p.pos[1] + step[1], p.pos[2] + step[2]];
                    }
                }
                if hit_something || p.fuse_ticks == 0 {
                    self.projectiles[i].active = false;
                } else {
                    p.fuse_ticks -= 1;
                    self.projectiles[i] = p;
                }
            }
        }

        self.step_particles();
        self.step_blood_decals();
        // Phase 10D: Step animated doors/machines, dynamic door collision, and pickups/weapon swap!
        self.step_machines();
        self.resolve_door_collisions(col);
        self.resolve_vehicle_collisions();
        self.resolve_biped_collisions(col);
        if let Some(cv) = offline {
            self.step_pickups(cv.use_action, col);
            let safe_now = self.is_safe_to_save();
            self.script_vm.step_safe_checkpoint(safe_now);
        }
        if (self.tick_count & 15) == 0 {
            self.gc_corpses();
        }
        self.step_local_viewmodel();
        self.tick_count = self.tick_count.wrapping_add(1);
        contacts
    }

    fn step_local_viewmodel(&mut self) {
        let p = &self.bipeds[self.player_index];
        let cur_w = p.weapons[p.active_weapon as usize].kind;
        let moving = p.on_ground && (p.vel[0] * p.vel[0] + p.vel[1] * p.vel[1]) > 0.15;
        self.fp_weapon.step(cur_w, moving);
    }
}

impl World {
    /// 1:1 Halo CE parity helper:
    /// 1. Snaps walking cutscene bipeds (e.g. Captain Keyes walking UP the bridge stairs from
    ///    `z = -0.40` to `z = 0.00`, Sgt. Johnson pacing the hangar) onto the actual BSP floor.
    /// 2. Keeps AI bipeds loaded into a Covenant Spirit Dropship (`vehicle_load_magic`) locked
    ///    to the dropship's live world position until `vehicle_unload`.

    /// Apply the active `MpVariant` (Classic / Shotty Snipers / Rockets / Pistols Only / SWAT)
    /// loadout, shields, grenades, and bot `weapon_kind` to biped `idx`.
    pub fn apply_mp_variant_loadout(&mut self, idx: usize, _is_bg: bool) {
        use pack_format::campaign::MpVariant;
        if idx >= MAX_BIPEDS {
            return;
        }
        let variant = self.mp_config.variant;
        let is_bot = idx != self.player_index && self.ai[idx].enabled;
        let base_shield = self.gameplay.max_shield.max(75.0);
        let b = &mut self.bipeds[idx];
        match variant {
            MpVariant::Classic => {
                b.max_shield = base_shield;
                b.shield = base_shield;
            }
            MpVariant::ShottySnipers => {
                b.max_shield = base_shield;
                b.shield = base_shield;
                b.grenades = 2;
                b.plasma_grenades = 2;
                b.selected_grenade = 0;
                if is_bot && (idx & 1) == 1 {
                    b.weapons[0] = WeaponSlot { kind: WeaponKind::Shotgun, mag_ammo: 12, reserve_ammo: 36 };
                    b.weapons[1] = WeaponSlot { kind: WeaponKind::SniperRifle, mag_ammo: 4, reserve_ammo: 20 };
                } else {
                    b.weapons[0] = WeaponSlot { kind: WeaponKind::SniperRifle, mag_ammo: 4, reserve_ammo: 20 };
                    b.weapons[1] = WeaponSlot { kind: WeaponKind::Shotgun, mag_ammo: 12, reserve_ammo: 36 };
                }
                b.active_weapon = 0;
                b.zoom_level = 0;
                b.scoped = false;
            }
            MpVariant::Rockets => {
                b.max_shield = base_shield;
                b.shield = base_shield;
                b.grenades = 2;
                b.plasma_grenades = 2;
                b.selected_grenade = 0;
                b.weapons[0] = WeaponSlot { kind: WeaponKind::RocketLauncher, mag_ammo: 2, reserve_ammo: 8 };
                b.weapons[1] = WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 60 };
                b.active_weapon = 0;
                b.zoom_level = 0;
                b.scoped = false;
            }
            MpVariant::PistolsOnly => {
                b.max_shield = base_shield;
                b.shield = base_shield;
                b.grenades = 2;
                b.plasma_grenades = 2;
                b.selected_grenade = 0;
                b.weapons[0] = WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 108 };
                b.weapons[1] = WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 108 };
                b.active_weapon = 0;
                b.zoom_level = 0;
                b.scoped = false;
            }
            MpVariant::Swat => {
                b.max_shield = 0.0;
                b.shield = 0.0;
                b.overshield_charge_ticks = 0;
                b.shield_delay_ticks = 0;
                b.shield_depleted_ticks = 0;
                b.grenades = 0;
                b.plasma_grenades = 0;
                b.selected_grenade = 0;
                b.weapons[0] = WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 108 };
                b.weapons[1] = WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 108 };
                b.active_weapon = 0;
                b.zoom_level = 0;
                b.scoped = false;
            }
        }
        let primary = self.bipeds[idx].weapons[self.bipeds[idx].active_weapon as usize].kind;
        if is_bot {
            self.ai[idx].weapon_kind = match primary {
                WeaponKind::AssaultRifle => 0,
                WeaponKind::Pistol => 1,
                WeaponKind::PlasmaRifle => 2,
                WeaponKind::PlasmaPistol => 3,
                WeaponKind::SniperRifle => 4,
                WeaponKind::Needler => 5,
                WeaponKind::RocketLauncher => 6,
                WeaponKind::Shotgun => 7,
            };
        }
        if idx == self.player_index {
            self.fp_weapon = fp_weapon::FpWeaponController::new(primary);
        }
    }

    /// Filter floor pickups for the active `MpVariant` (Local Practice).
    pub fn apply_mp_variant_pickups(&mut self) {
        use pack_format::prop_pack::{
            EQIP_SUB_ACTIVE_CAMO, EQIP_SUB_FRAG_GRENADE, EQIP_SUB_OVERSHIELD,
            EQIP_SUB_PLASMA_GRENADE,
        };
        let variant = self.mp_config.variant;
        if !variant.strip_weapon_pickups() && !variant.no_grenades() && !variant.no_shields() {
            return;
        }
        for pk in &mut self.pickups {
            if !pk.active {
                continue;
            }
            let drop_it = if pk.is_weapon {
                variant.strip_weapon_pickups()
            } else {
                (variant.no_grenades()
                    && matches!(pk.subtype, EQIP_SUB_FRAG_GRENADE | EQIP_SUB_PLASMA_GRENADE))
                    || (variant.no_shields()
                        && matches!(pk.subtype, EQIP_SUB_OVERSHIELD | EQIP_SUB_ACTIVE_CAMO))
            };
            if drop_it {
                pk.active = false;
                pk.respawn_ticks = 0;
                pk.bsp_mask = 0;
            }
        }
    }

    fn apply_mp_variant_to_all_active(&mut self, is_bg: bool) {
        for idx in 0..MAX_BIPEDS {
            if self.bipeds[idx].active {
                self.apply_mp_variant_loadout(idx, is_bg);
            }
        }
        self.apply_mp_variant_pickups();
        self.init_mp_objective();
    }

    /// Mix external entropy (e.g. PSP hardware microsecond clock + frame counter)
    /// into `self.rng_state` before a Local Practice match or rematch so spawns
    /// vary cleanly from match to match.
    pub fn seed_mp_rng(&mut self, entropy: u32) {
        let mut s = self.rng_state ^ entropy.wrapping_mul(0x9E37_79B9);
        s ^= s >> 16;
        s = s.wrapping_mul(0x85EB_CA6B);
        s ^= s >> 13;
        s = s.wrapping_mul(0xC2B2_AE35);
        s ^= s >> 16;
        if s == 0 {
            s = 0x1357_9BDF;
        }
        self.rng_state = s;
    }

    #[inline]
    fn next_mp_rand(&mut self) -> u32 {
        let hi = blam_seed_random(&mut self.rng_state) as u32;
        let lo = blam_seed_random(&mut self.rng_state) as u32;
        (hi << 16) | lo
    }

    /// Unified, retail-verified `(Red-side, Blue-side)` multiplayer spawn pools
    /// `(position, yaw, bot_weapon_kind)` for all 6 MP maps.
    /// Every Red entry is strictly on Red Base's side (`spawn_team_side == 0`),
    /// every Blue entry is strictly on Blue Base's side (`spawn_team_side == 1`),
    /// and every pool has >= 9 distinct solid-floor points (supports Player + up to 8 bots per team).
    pub(crate) fn mp_map_spawn_pools(
        mission_id: u8,
    ) -> (&'static [([f32; 3], f32, u8)], &'static [([f32; 3], f32, u8)]) {
        const BG_RED: [([f32; 3], f32, u8); 10] = [
            ([95.0, -157.5, 1.75], 2.15, 0),
            ([98.49, -157.64, 1.78], 2.15, 0),
            ([91.89, -157.78, 1.75], 2.15, 1),
            ([84.2, -144.0, 0.50], 2.15, 0),
            ([78.5, -135.5, 0.61], 2.15, 1),
            ([89.0, -150.0, 0.97], 2.15, 4),
            ([86.5, -138.0, 1.36], 2.10, 2),
            ([91.8, -152.0, 0.50], 2.15, 0),
            ([82.0, -151.0, 0.50], 2.05, 1),
            ([98.5, -147.0, 0.50], 2.25, 2),
        ];
        const BG_BLUE: [([f32; 3], f32, u8); 10] = [
            ([50.0, -96.5, 0.50], -1.00, 0),
            ([43.91, -80.68, 1.78], -1.05, 0),
            ([41.54, -82.79, 1.75], -1.00, 1),
            ([38.13, -82.84, 1.75], -1.00, 2),
            ([54.0, -96.0, 0.50], -0.95, 0),
            ([60.5, -108.0, 2.26], -0.95, 1),
            ([49.5, -90.0, 0.50], -1.00, 4),
            ([56.0, -102.0, 0.50], -0.95, 2),
            ([46.5, -88.0, 0.50], -0.95, 0),
            ([39.59, -89.48, 0.50], -0.87, 1),
        ];
        const BC_RED: [([f32; 3], f32, u8); 9] = [
            ([22.50, 13.71, -0.17], core::f32::consts::PI, 0),
            ([22.41, 16.84, -0.17], -1.56, 0),
            ([22.36, 10.67, -0.17], 1.55, 1),
            ([29.92, 16.89, -0.17], 3.13, 2),
            ([30.03, 10.61, -0.17], -3.12, 0),
            ([24.97, 17.00, -0.17], -1.55, 1),
            ([25.54, 8.19, -0.17], -1.62, 0),
            ([22.14, 20.37, -0.17], -1.56, 2),
            ([24.83, 10.47, -0.17], 1.63, 0),
        ];
        const BC_BLUE: [([f32; 3], f32, u8); 9] = [
            ([6.70, 15.43, -0.17], 0.00, 0),
            ([3.03, 10.55, -0.10], 1.63, 1),
            ([3.04, 17.07, -0.10], -1.52, 2),
            ([5.76, 17.05, -0.10], -1.58, 0),
            ([5.74, 10.53, -0.10], 1.59, 1),
            ([-2.09, 16.87, -0.10], 0.00, 0),
            ([2.35, 19.38, -0.17], 1.57, 2),
            ([1.97, 9.50, -0.17], -1.52, 0),
            ([7.21, 7.15, -0.17], 1.569, 1),
        ];
        const HH_RED: [([f32; 3], f32, u8); 9] = [
            ([14.54, 9.36, -3.36], -1.09, 0),
            ([13.92, 10.98, -3.36], -1.09, 0),
            ([16.05, 8.08, -3.36], -1.64, 1),
            ([16.96, 8.11, -3.36], -1.53, 4),
            ([22.92, 11.58, -7.01], -1.58, 2),
            ([26.06, 11.57, -7.01], -1.57, 0),
            ([6.83, 9.56, -6.43], -1.57, 1),
            ([6.79, 3.06, -6.43], 0.00, 5),
            ([10.84, 2.19, -7.95], -1.03, 0),
        ];
        const HH_BLUE: [([f32; 3], f32, u8); 9] = [
            ([28.53, -14.10, -2.79], 2.16, 0),
            ([27.87, -15.56, -2.79], 2.19, 0),
            ([30.62, -11.87, -3.91], 1.61, 1),
            ([31.30, -15.61, -1.87], 2.28, 4),
            ([27.90, -13.04, -3.91], 2.02, 2),
            ([21.86, -19.46, -7.01], 1.58, 0),
            ([18.90, -19.51, -7.01], 1.57, 1),
            ([32.49, -12.97, -3.91], 1.66, 5),
            ([31.10, -7.02, -7.95], 2.27, 0),
        ];
        const CO_RED: [([f32; 3], f32, u8); 9] = [
            ([6.46, 1.23, 2.38], -0.785, 0),
            ([5.84, -3.57, 2.38], 1.306, 0),
            ([10.87, -4.46, 2.38], 2.401, 1),
            ([9.93, 1.26, 3.54], 1.514, 4),
            ([10.02, 5.19, 3.54], -1.571, 2),
            ([8.92, 0.35, 0.00], -2.356, 0),
            ([10.51, 5.21, 0.00], 2.569, 7),
            ([-0.58, -3.78, 0.00], 0.785, 1),
            ([1.76, 1.81, 0.00], -1.571, 5),
        ];
        const CO_BLUE: [([f32; 3], f32, u8); 10] = [
            ([-1.79, 12.55, 0.75], -0.785, 0),
            ([0.44, 12.59, 0.75], -1.575, 0),
            ([3.86, 12.40, 0.75], 3.104, 1),
            ([5.83, 12.58, 1.95], -1.596, 2),
            ([-6.71, 10.04, 0.00], -1.571, 7),
            ([-3.57, 6.34, 0.00], -3.142, 0),
            ([-4.96, -0.47, 2.78], 0.000, 5),
            ([-1.83, 5.35, 0.75], 1.472, 1),
            ([-4.99, 2.09, 1.22], 1.571, 0),
            ([-1.83, 4.08, 0.75], 0.000, 1),
        ];
        // Retail Wizard: Red Flag is NW [-9.25, +9.33], Blue Flag is SE [+9.18, -9.18].
        const WZ_RED: [([f32; 3], f32, u8); 9] = [
            ([-5.62, 8.34, -4.50], -2.322, 0),
            ([-6.77, 2.03, -4.50], -1.586, 1),
            ([0.05, 10.99, -4.50], -1.619, 5),
            ([-10.95, 0.00, -4.50], 0.000, 2),
            ([1.84, 6.48, -4.50], -3.115, 7),
            ([-1.93, 2.21, -4.50], 0.634, 0),
            ([-8.55, -5.42, -4.50], -0.785, 1),
            ([-6.80, 5.69, -2.75], -0.772, 0),
            ([-5.69, 6.80, -2.75], -0.785, 4),
        ];
        const WZ_BLUE: [([f32; 3], f32, u8); 9] = [
            ([5.07, -8.96, -4.50], 0.777, 0),
            ([6.52, -2.27, -4.50], 1.573, 1),
            ([-0.01, -10.95, -4.50], 1.562, 5),
            ([10.99, -0.02, -4.50], 3.111, 2),
            ([-1.58, -6.52, -4.50], -0.022, 7),
            ([1.79, -2.33, -4.50], -2.426, 0),
            ([8.36, 5.63, -4.50], 2.374, 1),
            ([2.28, 1.96, -4.50], -0.908, 0),
            ([6.89, -5.58, -2.75], 2.407, 4),
        ];
        // Retail Damnation: Red Base is South/Top [9.69, -13.34, 6.80], Blue Base is North/Hydro [-12.18, 14.98, -0.20].
        const DM_RED: [([f32; 3], f32, u8); 10] = [
            ([10.85, -13.40, 6.70], 1.581, 0),
            ([9.51, -12.32, 6.70], 1.526, 1),
            ([2.57, -8.09, 6.70], 0.000, 0),
            ([4.19, -8.21, 6.70], -3.135, 2),
            ([9.53, -11.86, 4.50], 2.226, 4),
            ([5.12, -11.76, 4.50], 0.568, 1),
            ([11.24, -7.46, 4.50], -2.371, 7),
            ([5.55, -7.41, 4.50], -0.773, 0),
            ([4.32, -6.31, 3.40], 2.079, 5),
            ([8.64, -2.30, 3.40], 1.554, 0),
        ];
        const DM_BLUE: [([f32; 3], f32, u8); 10] = [
            ([-12.72, 11.82, -0.40], 0.000, 0),
            ([-12.44, 9.61, -0.40], 0.821, 1),
            ([-8.92, 11.73, -0.40], 3.115, 0),
            ([-2.84, 12.51, 1.20], 0.000, 7),
            ([-3.72, 12.59, 3.40], 0.000, 2),
            ([-7.80, 7.90, 3.40], 0.000, 4),
            ([3.42, 15.11, 3.40], -1.666, 1),
            ([-2.33, 7.48, 3.40], 0.000, 0),
            ([-0.11, 5.95, 1.20], 0.000, 5),
            ([1.12, 7.45, 3.40], 0.095, 0),
        ];
        // Retail Sidewinder: Red Base West [-32.04, -42.07, -3.70], Blue Base East [30.35, -46.11, -3.70].
        const SW_RED: [([f32; 3], f32, u8); 10] = [
            ([-31.72, -33.12, 0.56], 1.527, 0),
            ([-31.26, -38.97, -3.84], 1.610, 1),
            ([-32.85, -38.80, -3.84], 1.606, 0),
            ([-31.02, -33.03, -3.84], 1.751, 4),
            ([-26.80, -35.04, -3.84], 0.735, 2),
            ([-36.03, -31.45, -3.84], 1.493, 1),
            ([-29.85, -28.04, -3.84], 0.707, 5),
            ([-34.00, -28.26, -3.83], 1.629, 7),
            ([-11.78, -30.97, -3.84], -1.609, 0),
            ([-52.88, 25.30, 0.16], -0.476, 4),
        ];
        const SW_BLUE: [([f32; 3], f32, u8); 10] = [
            ([30.24, -36.76, 0.56], 1.563, 0),
            ([31.04, -42.95, -3.84], 1.544, 1),
            ([29.64, -42.97, -3.84], 1.643, 0),
            ([31.62, -36.93, -3.84], 1.635, 4),
            ([33.88, -34.44, -3.84], 1.035, 2),
            ([26.76, -33.40, -3.84], 2.145, 1),
            ([30.82, -32.45, -3.82], 1.436, 5),
            ([27.60, -32.16, -3.78], 1.867, 7),
            ([11.05, -33.31, -3.84], 3.101, 0),
            ([52.59, 25.33, 0.16], -2.717, 4),
        ];
        match mission_id {
            pack_format::campaign::BLOOD_GULCH_MISSION_ID => (&BG_RED, &BG_BLUE),
            pack_format::campaign::BATTLE_CREEK_MISSION_ID => (&BC_RED, &BC_BLUE),
            pack_format::campaign::HANG_EM_HIGH_MISSION_ID => (&HH_RED, &HH_BLUE),
            pack_format::campaign::CHILL_OUT_MISSION_ID => (&CO_RED, &CO_BLUE),
            pack_format::campaign::WIZARD_MISSION_ID => (&WZ_RED, &WZ_BLUE),
            pack_format::campaign::SIDEWINDER_MISSION_ID => (&SW_RED, &SW_BLUE),
            _ => (&DM_RED, &DM_BLUE),
        }
    }

    /// Unified Local Practice match-start spawner for all 6 MP maps:
    /// - **Team modes (`TeamSlayer`, `CaptureTheFlag`):** Fisher-Yates shuffles each side's retail pool so
    ///   Red player & Red bots ALWAYS spawn strictly on Red side and Blue player & Blue bots ALWAYS spawn strictly on Blue side,
    ///   with varied positions every match.
    /// - **FFA modes (`SlayerFfa`, `KingOfTheHill`):** Combines ALL retail spawns across the entire map,
    ///   picks a random start for Player 0, and places every FFA bot via greedy farthest-point spread with
    ///   randomized tie-breaking so every match starts diverse and well spread out.
    fn place_mp_match_spawns(&mut self, mission_id: u8) -> usize {
        for i in 0..MAX_BIPEDS {
            if i != self.player_index {
                self.bipeds[i] = Biped::EMPTY;
                self.ai[i] = ai::AiState::EMPTY;
            }
        }
        for v in &mut self.vehicles {
            *v = vehicle::Vehicle::EMPTY;
        }
        self.mp_kills = 0;
        self.mp_deaths = 0;
        self.mp_scores = [0; 2];
        self.mp_winner = -1;
        self.mp_round_end_ticks = 0;
        self.mp_bot_respawn = [0; MAX_BIPEDS];
        self.reset_mp_hud_and_announce();
        self.last_damage_ticks = 0;
        self.fp_weapon.unarmed = false;

        let is_bg = mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        let is_sw = mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID;
        let is_big_veh = is_bg || is_sw;
        let (red_pool, blue_pool) = Self::mp_map_spawn_pools(mission_id);
        let cfg = self.mp_config;
        let is_ffa = !cfg.mode.is_team();
        let p_team = if is_ffa { 0 } else { cfg.player_team.min(1) };
        let p_color = if p_team == 0 { cfg.team1_color } else { cfg.team2_color };

        let mut red_ord = [0usize; 12];
        let mut blue_ord = [0usize; 12];
        for i in 0..red_pool.len() {
            red_ord[i] = i;
        }
        for i in 0..blue_pool.len() {
            blue_ord[i] = i;
        }
        // Fisher-Yates shuffle both team pools using live `self.rng_state`
        for i in (1..red_pool.len()).rev() {
            let j = (self.next_mp_rand() as usize) % (i + 1);
            red_ord.swap(i, j);
        }
        for i in (1..blue_pool.len()).rev() {
            let j = (self.next_mp_rand() as usize) % (i + 1);
            blue_ord.swap(i, j);
        }

        // Unified full-map pool for FFA spread placement
        let mut all_pool = [([0.0f32; 3], 0.0f32, 0u8); 24];
        let mut all_len = 0usize;
        for &e in red_pool {
            if all_len < all_pool.len() {
                all_pool[all_len] = e;
                all_len += 1;
            }
        }
        for &e in blue_pool {
            if all_len < all_pool.len() {
                all_pool[all_len] = e;
                all_len += 1;
            }
        }
        let mut ffa_used = [false; 24];
        let mut placed_pos = [[0.0f32; 3]; 24];
        let mut placed_cnt = 0usize;

        let mut red_cursor = 0usize;
        let mut blue_cursor = 0usize;
        let (p_pos, p_yaw) = if is_ffa {
            let pi_slot = (self.next_mp_rand() as usize) % all_len;
            ffa_used[pi_slot] = true;
            placed_pos[0] = all_pool[pi_slot].0;
            placed_cnt = 1;
            (all_pool[pi_slot].0, all_pool[pi_slot].1)
        } else if p_team == 0 {
            let e = red_pool[red_ord[0]];
            red_cursor = 1;
            (e.0, e.1)
        } else {
            let e = blue_pool[blue_ord[0]];
            blue_cursor = 1;
            (e.0, e.1)
        };

        let pi = self.player_index;
        {
            let p = &mut self.bipeds[pi];
            p.pos = p_pos;
            p.yaw = p_yaw;
            p.pitch = 0.0;
            p.vel = [0.0; 3];
            p.team = p_team;
            p.armor_color = p_color;
            p.helmet = cfg.player_helmet % (pack_format::campaign::HELMET_COUNT as u8);
            p.armor_parts = cfg.player_armor;
            p.visor_color = cfg.player_visor % (pack_format::campaign::VISOR_COLOR_COUNT as u8);
            p.name_id = 0;
            p.kills = 0;
            p.deaths = 0;
            p.health = p.max_health;
            p.shield = p.max_shield;
            p.grenades = 2;
            p.plasma_grenades = 2;
            p.selected_grenade = 0;
            p.active_weapon = 0;
            p.weapons[0] = WeaponSlot { kind: WeaponKind::AssaultRifle, mag_ammo: 60, reserve_ammo: 540 };
            p.weapons[1] = if is_big_veh {
                WeaponSlot { kind: WeaponKind::SniperRifle, mag_ammo: 4, reserve_ammo: 20 }
            } else {
                WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 108 }
            };
            p.zoom_level = 0;
            p.scoped = false;
        }
        self.spawn_pos = p_pos;
        self.spawn_facing = p_yaw;
        self.configure_mp_teleporters(mission_id);
        if is_big_veh {
            self.spawn_mp_vehicles_for_map(mission_id);
        }

        let mut count = 0usize;
        let mut next_name: u8 = 1;
        let t1_n = (cfg.team1_bots as usize).min(8);
        let t2_n = (cfg.team2_bots as usize).min(8);

        if is_ffa {
            let total_bots = (t1_n + t2_n).min(all_len.saturating_sub(1));
            for _ in 0..total_bots {
                // Greedy farthest-point spread across the entire map with randomized top-tier selection
                let mut best_min_d2 = -1.0f32;
                let mut cand_min_d2 = [0.0f32; 24];
                for ci in 0..all_len {
                    if ffa_used[ci] {
                        continue;
                    }
                    let cp = all_pool[ci].0;
                    let mut min_d2 = f32::INFINITY;
                    for &pp in &placed_pos[..placed_cnt] {
                        let dx = cp[0] - pp[0];
                        let dy = cp[1] - pp[1];
                        let dz = cp[2] - pp[2];
                        let d2 = dx * dx + dy * dy + dz * dz;
                        if d2 < min_d2 {
                            min_d2 = d2;
                        }
                    }
                    cand_min_d2[ci] = min_d2;
                    if min_d2 > best_min_d2 {
                        best_min_d2 = min_d2;
                    }
                }
                let threshold = best_min_d2 * 0.45;
                let mut top = [0usize; 24];
                let mut top_n = 0usize;
                for ci in 0..all_len {
                    if !ffa_used[ci] && cand_min_d2[ci] >= threshold {
                        top[top_n] = ci;
                        top_n += 1;
                    }
                }
                if top_n == 0 {
                    break;
                }
                let chosen = top[(self.next_mp_rand() as usize) % top_n];
                ffa_used[chosen] = true;
                let (pos, yaw, wk) = all_pool[chosen];
                if placed_cnt < placed_pos.len() {
                    placed_pos[placed_cnt] = pos;
                    placed_cnt += 1;
                }
                let bteam = (count + 1) as u8;
                let col = ((count + 1) % pack_format::campaign::MP_COLOR_COUNT) as u8;
                if let Ok(bi) = self.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, bteam, wk, pos, yaw, 0, 0) {
                    self.bipeds[bi].armor_color = col;
                    self.bipeds[bi].name_id = next_name;
                    next_name = next_name.saturating_add(1);
                    self.bipeds[bi].kills = 0;
                    self.bipeds[bi].deaths = 0;
                    self.ai[bi].alert_ticks = 0;
                    self.ai[bi].last_known_pos = pos;
                    self.ai[bi].patrol_wp = (1 + ((self.next_mp_rand() as usize) % 6)) as u8;
                    count += 1;
                }
            }
        } else {
            // Team modes: strictly Red side for Team 0, strictly Blue side for Team 1
            for _ in 0..t1_n {
                let idx = red_ord[red_cursor % red_pool.len()];
                red_cursor += 1;
                let (pos, yaw, wk) = red_pool[idx];
                if let Ok(bi) = self.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 0, wk, pos, yaw, 0, 0) {
                    self.bipeds[bi].armor_color = cfg.team1_color;
                    self.bipeds[bi].name_id = next_name;
                    next_name = next_name.saturating_add(1);
                    self.bipeds[bi].kills = 0;
                    self.bipeds[bi].deaths = 0;
                    self.ai[bi].alert_ticks = 0;
                    self.ai[bi].last_known_pos = pos;
                    self.ai[bi].patrol_wp = (1 + ((self.next_mp_rand() as usize) % 6)) as u8;
                    count += 1;
                }
            }
            for _ in 0..t2_n {
                let idx = blue_ord[blue_cursor % blue_pool.len()];
                blue_cursor += 1;
                let (pos, yaw, wk) = blue_pool[idx];
                if let Ok(bi) = self.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 1, wk, pos, yaw, 0, 0) {
                    self.bipeds[bi].armor_color = cfg.team2_color;
                    self.bipeds[bi].name_id = next_name;
                    next_name = next_name.saturating_add(1);
                    self.bipeds[bi].kills = 0;
                    self.bipeds[bi].deaths = 0;
                    self.ai[bi].alert_ticks = 0;
                    self.ai[bi].last_known_pos = pos;
                    self.ai[bi].patrol_wp = (1 + ((self.next_mp_rand() as usize) % 6)) as u8;
                    count += 1;
                }
            }
        }
        self.apply_mp_variant_to_all_active(is_bg);
        count
    }

    /// Blood Gulch Multiplayer Slayer vs. Spartan Combat Bots (`bloodgulch.map`, mission_id == 10).
    pub fn spawn_bloodgulch_bots(&mut self) -> usize {
        self.place_mp_match_spawns(pack_format::campaign::BLOOD_GULCH_MISSION_ID)
    }

    /// Battle Creek Multiplayer Slayer vs. Spartan Combat Bots (`beavercreek.map`, mission_id == 11).
    pub fn spawn_battlecreek_bots(&mut self) -> usize {
        self.place_mp_match_spawns(pack_format::campaign::BATTLE_CREEK_MISSION_ID)
    }

    /// Hang 'Em High Multiplayer Slayer vs. Spartan Combat Bots (`hangemhigh.map`, mission_id == 12).
    pub fn spawn_hangemhigh_bots(&mut self) -> usize {
        self.place_mp_match_spawns(pack_format::campaign::HANG_EM_HIGH_MISSION_ID)
    }

    /// Configure retail Halo CE multiplayer teleporters for the active map (`Blood Gulch`, `Battle Creek`, `Chill Out`).
    /// Shared by both Local Practice (`spawn_*_bots`) and Online Multiplayer (`Duel::new_arena`).
    pub fn configure_mp_teleporters(&mut self, mission_id: u8) {
        self.teleporters = [Teleporter::EMPTY; MAX_TELEPORTERS];
        self.teleporter_count = 0;
        if mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
            self.teleporters[0] = Teleporter {
                active: true,
                from_pos: [95.58, -155.45, 1.81],
                from_yaw: 1.587,
                to_pos: [82.83, -114.53, 0.70],
                to_yaw: 3.092,
            };
            self.teleporters[1] = Teleporter {
                active: true,
                from_pos: [40.06, -82.92, 1.81],
                from_yaw: -1.577,
                to_pos: [43.80, -126.23, 0.24],
                to_yaw: -0.163,
            };
            self.teleporter_count = 2;
        } else if mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
            self.teleporters[0] = Teleporter {
                active: true,
                from_pos: [31.24, 13.81, -0.22],
                from_yaw: core::f32::consts::PI,
                to_pos: [-3.12, 13.68, -0.22],
                to_yaw: 0.0,
            };
            self.teleporters[1] = Teleporter {
                active: true,
                from_pos: [-3.09, 13.68, -0.22],
                from_yaw: 0.0,
                to_pos: [31.27, 13.81, -0.22],
                to_yaw: core::f32::consts::PI,
            };
            self.teleporter_count = 2;
        } else if mission_id == pack_format::campaign::CHILL_OUT_MISSION_ID {
            // Exact retail `chillout.map` `scnr.netgame_flags` (3 iconic one-way Covenant teleporters!)
            self.teleporters[0] = Teleporter {
                active: true,
                from_pos: [1.46, -4.20, 0.00],
                from_yaw: -1.571,
                to_pos: [7.28, 0.90, 2.38],
                to_yaw: -1.571,
            };
            self.teleporters[1] = Teleporter {
                active: true,
                from_pos: [12.15, 2.64, 3.54],
                from_yaw: -0.011,
                to_pos: [-4.81, 7.96, 0.50],
                to_yaw: -3.142,
            };
            self.teleporters[2] = Teleporter {
                active: true,
                from_pos: [11.17, 8.02, 0.00],
                from_yaw: 0.000,
                to_pos: [-1.38, -0.43, 2.78],
                to_yaw: 0.000,
            };
            self.teleporter_count = 3;
        } else if mission_id == pack_format::campaign::WIZARD_MISSION_ID {
            // Exact retail `wizard.map` `scnr.netgame_flags` (4 iconic symmetrical side teleporters!)
            self.teleporters[0] = Teleporter {
                active: true,
                from_pos: [12.02, -0.05, -4.42],
                from_yaw: 0.000,
                to_pos: [-12.06, 0.01, -4.42],
                to_yaw: 0.006,
            };
            self.teleporters[1] = Teleporter {
                active: true,
                from_pos: [-12.06, 0.00, -4.42],
                from_yaw: 3.131,
                to_pos: [12.02, -0.05, -4.42],
                to_yaw: 3.106,
            };
            self.teleporters[2] = Teleporter {
                active: true,
                from_pos: [-0.02, -12.11, -4.42],
                from_yaw: -1.582,
                to_pos: [-0.02, 12.24, -4.42],
                to_yaw: -1.548,
            };
            self.teleporters[3] = Teleporter {
                active: true,
                from_pos: [-0.02, 12.26, -4.42],
                from_yaw: 1.530,
                to_pos: [-0.03, -12.11, -4.42],
                to_yaw: 1.562,
            };
            self.teleporter_count = 4;
        } else if mission_id == pack_format::campaign::DAMNATION_MISSION_ID {
            // Exact retail `damnation.map` `scnr.netgame_flags` (Lower Blue Room <-> Top Balcony!)
            self.teleporters[0] = Teleporter {
                active: true,
                from_pos: [-1.90, 9.00, 1.20],
                from_yaw: -1.551,
                to_pos: [-0.62, 8.52, 8.20],
                to_yaw: -1.569,
            };
            self.teleporters[1] = Teleporter {
                active: true,
                from_pos: [-0.61, 8.53, 8.20],
                from_yaw: 1.550,
                to_pos: [-1.90, 9.02, 1.20],
                to_yaw: 1.529,
            };
            self.teleporter_count = 2;
        } else if mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID {
            // Exact retail `sidewinder.map` `scnr.netgame_flags` (2 one-way base exits + 2 north cross-canyon pads!)
            self.teleporters[0] = Teleporter {
                active: true,
                from_pos: [-33.95, -34.22, 0.56],
                from_yaw: 1.571,
                to_pos: [-51.47, 24.37, 0.12],
                to_yaw: 1.140,
            };
            self.teleporters[1] = Teleporter {
                active: true,
                from_pos: [-41.22, 46.38, 0.16],
                from_yaw: -1.180,
                to_pos: [41.05, 46.27, 0.16],
                to_yaw: -1.180,
            };
            self.teleporters[2] = Teleporter {
                active: true,
                from_pos: [41.04, 46.25, 0.16],
                from_yaw: -2.090,
                to_pos: [-41.22, 46.38, 0.16],
                to_yaw: -2.090,
            };
            self.teleporters[3] = Teleporter {
                active: true,
                from_pos: [32.22, -38.21, 0.56],
                from_yaw: 1.571,
                to_pos: [51.12, 24.58, 0.12],
                to_yaw: 2.020,
            };
            self.teleporter_count = 4;
        }
    }

    /// Chill Out Multiplayer Slayer vs. Spartan Combat Bots (`chillout.map`, mission_id == 13).
    pub fn spawn_chillout_bots(&mut self) -> usize {
        self.place_mp_match_spawns(pack_format::campaign::CHILL_OUT_MISSION_ID)
    }

    /// Wizard Multiplayer Slayer vs. Spartan Combat Bots (`wizard.map`, mission_id == 14).
    pub fn spawn_wizard_bots(&mut self) -> usize {
        self.place_mp_match_spawns(pack_format::campaign::WIZARD_MISSION_ID)
    }

    /// Damnation Multiplayer Slayer vs. Spartan Combat Bots (`damnation.map`, mission_id == 15).
    pub fn spawn_damnation_bots(&mut self) -> usize {
        self.place_mp_match_spawns(pack_format::campaign::DAMNATION_MISSION_ID)
    }

    /// Sidewinder Multiplayer Slayer vs. Spartan Combat Bots (`sidewinder.map`, mission_id == 16).
    pub fn spawn_sidewinder_bots(&mut self) -> usize {
        self.place_mp_match_spawns(pack_format::campaign::SIDEWINDER_MISSION_ID)
    }

    /// Halo 2-style reticle hover player-name tracker:
    /// detects any live MP teammate or enemy directly under the player's crosshair (on foot or in a vehicle),
    /// respects full BSP/prop/vehicle cover occlusion, snaps in crisply, holds briefly when glancing away,
    /// and fades smoothly to 0.0 once the player looks away.
    pub(crate) fn step_reticle_hover_name(&mut self, col: CollisionWorld<'_>) {
        let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id);
        if !is_mp {
            self.reticle_hover_hold_ticks = 0;
            self.reticle_hover_alpha = 0.0;
            return;
        }
        let pi = self.player_index;
        let p = self.bipeds[pi];
        if !p.active || p.health <= 0.0 {
            self.reticle_hover_hold_ticks = 0;
            self.reticle_hover_alpha = (self.reticle_hover_alpha - 0.12).max(0.0);
            return;
        }

        let (sy, cy) = sim_sin_cos(p.yaw);
        let (sp, cp) = sim_sin_cos(p.pitch);
        let aim_dir = [cy * cp, sy * cp, sp];
        let player_veh = self.biped_vehicle(pi).map(|(vi, _)| vi);
        let (eye, min_t) = if let Some(pvi) = player_veh {
            let v = &self.vehicles[pvi];
            let chase_up = match v.model_id() {
                7 => 1.30f32,
                16 => 1.10f32,
                _ => 1.38f32,
            };
            ([v.pos[0], v.pos[1], v.pos[2] + chase_up], 1.20f32)
        } else {
            (p.eye_pos(), 0.20f32)
        };
        let los_origin = if player_veh.is_some() {
            [eye[0] + aim_dir[0] * 0.85, eye[1] + aim_dir[1] * 0.85, eye[2] + aim_dir[2] * 0.85]
        } else {
            eye
        };
        let zoom_mag = match p.zoom_level {
            2 => 5.0f32,
            1 => 2.0f32,
            _ => 1.0f32,
        };
        let ally_max_range = if p.zoom_level > 0 { 120.0f32 } else { 65.0f32 };
        let enemy_max_range = if p.zoom_level > 0 { 110.0f32 } else { 45.0f32 };

        let mut best: Option<(u8, u8, bool, f32)> = None; // (biped_idx, name_id, is_friendly, angular_score)
        for ti in 0..MAX_BIPEDS {
            if ti == pi {
                continue;
            }
            let tb = self.bipeds[ti];
            if !tb.active || tb.health <= 0.0 {
                continue;
            }
            let tb_veh = self.biped_vehicle(ti).map(|(vi, _)| vi);
            if player_veh.is_some() && tb_veh == player_veh {
                continue;
            }
            let is_friendly = tb.team == p.team;
            if !is_friendly && tb.active_camo_ticks > 0 && tb.fire_anim_ticks == 0 {
                continue;
            }
            let max_range = if is_friendly { ally_max_range } else { enemy_max_range };
            let (_, z_max, base_hr, _, chest_off, _) = tb.hit_capsule();
            let dx = tb.pos[0] - eye[0];
            let dy = tb.pos[1] - eye[1];
            let dz_mid = (tb.pos[2] + chest_off) - eye[2];
            let t = dx * aim_dir[0] + dy * aim_dir[1] + dz_mid * aim_dir[2];
            if t <= min_t || t > max_range {
                continue;
            }
            let rx = eye[0] + aim_dir[0] * t;
            let ry = eye[1] + aim_dir[1] * t;
            let rz = eye[2] + aim_dir[2] * t;
            let cz = rz.clamp(tb.pos[2] + 0.05, tb.pos[2] + z_max + 0.08);
            let ex = rx - tb.pos[0];
            let ey = ry - tb.pos[1];
            let ez = rz - cz;
            let perp = sqrtf_approx(ex * ex + ey * ey + ez * ez);
            let veh_bonus = if tb_veh.is_some() { 0.32f32 } else { 0.0f32 };
            let hover_r = base_hr * 0.90 + 0.08 + veh_bonus + t * (0.011 / zoom_mag);
            if perp > hover_r {
                continue;
            }
            let score = perp / (t + 0.5);
            if let Some((_, _, _, best_score)) = best {
                if score >= best_score {
                    continue;
                }
            }
            // Full line-of-sight occlusion check (ignore target's own vehicle if seated inside one)
            let lx = tb.pos[0] - los_origin[0];
            let ly = tb.pos[1] - los_origin[1];
            let lz = cz - los_origin[2];
            let ldist = sqrtf_approx(lx * lx + ly * ly + lz * lz);
            if ldist > 0.35 {
                let ldir = [lx / ldist, ly / ldist, lz / ldist];
                if self.raycast_all_blocked_ignoring_vehicle(
                    los_origin,
                    ldir,
                    (ldist - 0.30).max(0.05),
                    col,
                    tb_veh,
                ) {
                    continue;
                }
            }
            best = Some((ti as u8, tb.name_id, is_friendly, score));
        }

        if let Some((bidx, nid, is_friendly, _)) = best {
            let switched = self.reticle_hover_alpha > 0.02
                && (self.reticle_hover_biped_idx != bidx || self.reticle_hover_friendly != is_friendly);
            self.reticle_hover_biped_idx = bidx;
            self.reticle_hover_name_id = nid;
            self.reticle_hover_friendly = is_friendly;
            self.reticle_hover_hold_ticks = 14; // ~0.47s Halo 2 lingering hold before fade-out
            if switched {
                self.reticle_hover_alpha = 0.65; // crisp transition onto newly hovered player
            } else {
                self.reticle_hover_alpha = (self.reticle_hover_alpha + 0.35).min(1.0);
            }
        } else if self.reticle_hover_hold_ticks > 0 {
            self.reticle_hover_hold_ticks -= 1;
        } else if self.reticle_hover_alpha > 0.0 {
            self.reticle_hover_alpha = (self.reticle_hover_alpha - 0.05).max(0.0);
            if self.reticle_hover_alpha <= 0.0 {
                self.reticle_hover_biped_idx = u8::MAX;
            }
        }
    }

    /// Exact OpenCE `game_engine.c:4026-4230` (`game_engine_update_teleporter`) for player & AI bots.
    fn step_teleporters(&mut self, col: CollisionWorld<'_>) {
        let tc = (self.teleporter_count as usize).min(MAX_TELEPORTERS);
        if tc == 0 {
            return;
        }
        let pi = self.player_index;
        for bi in 0..MAX_BIPEDS {
            if !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
                continue;
            }
            let bpos = self.bipeds[bi].pos;
            let lock = self.bipeds[bi].teleporter_lock;
            if lock > 0 {
                let li = (lock - 1) as usize;
                if li >= tc || !self.teleporters[li].active {
                    self.bipeds[bi].teleporter_lock = 0;
                } else {
                    let fp = self.teleporters[li].from_pos;
                    let dx = bpos[0] - fp[0];
                    let dy = bpos[1] - fp[1];
                    let dz = bpos[2] - fp[2];
                    if dx * dx + dy * dy + dz * dz > 1.35 * 1.35 {
                        self.bipeds[bi].teleporter_lock = 0;
                    }
                }
            }
            let cur_lock = self.bipeds[bi].teleporter_lock;
            for ti in 0..tc {
                let tp = self.teleporters[ti];
                if !tp.active || cur_lock == (ti + 1) as u8 {
                    continue;
                }
                let dx = bpos[0] - tp.from_pos[0];
                let dy = bpos[1] - tp.from_pos[1];
                let dz = bpos[2] - tp.from_pos[2];
                if dx * dx + dy * dy <= 0.88 * 0.88 && dz.abs() <= 1.35 {
                    let mut dst = tp.to_pos;
                    if !col.tris.is_empty() {
                        if let Some(fh) = collision::raycast_world(
                            [dst[0], dst[1], dst[2] + 0.90],
                            [0.0, 0.0, -1.0],
                            3.0,
                            col.without_props(),
                        ) {
                            if fh.normal[2].abs() >= 0.55 {
                                dst[2] = fh.point[2] + 0.04;
                            }
                        }
                    }
                    let dyaw = tp.to_yaw - tp.from_yaw;
                    let (sd, cd) = sim_sin_cos(dyaw);
                    let old_v = self.bipeds[bi].vel;
                    let new_vx = old_v[0] * cd - old_v[1] * sd;
                    let new_vy = old_v[0] * sd + old_v[1] * cd;

                    let mut new_lock: u8 = 0;
                    for oi in 0..tc {
                        if !self.teleporters[oi].active { continue; }
                        let ox = dst[0] - self.teleporters[oi].from_pos[0];
                        let oy = dst[1] - self.teleporters[oi].from_pos[1];
                        let oz = dst[2] - self.teleporters[oi].from_pos[2];
                        if ox * ox + oy * oy + oz * oz <= 1.35 * 1.35 {
                            new_lock = (oi + 1) as u8;
                            break;
                        }
                    }
                    {
                        let b = &mut self.bipeds[bi];
                        b.pos = dst;
                        b.vel = [new_vx, new_vy, 0.0];
                        b.yaw += dyaw;
                        b.on_ground = true;
                        b.teleporter_lock = new_lock;
                        b.wake();
                    }
                    if bi == pi {
                        self.teleport_flash_ticks = 26;
                        self.audio_queue.push_2d(pack_format::SoundId::TeleporterActivate, 0.95);
                    } else {
                        self.audio_queue.push_3d(pack_format::SoundId::TeleporterActivate, dst, 0.80);
                    }
                    for k in 0..6 {
                        let ang = (k as f32) * (core::f32::consts::TAU / 6.0);
                        let (sa, ca) = sim_sin_cos(ang);
                        self.spawn_particle([tp.from_pos[0], tp.from_pos[1], tp.from_pos[2] + 0.5], [ca * 1.6, sa * 1.6, 1.3], 0xE858_FF58, 0.14, 12);
                        self.spawn_particle([dst[0], dst[1], dst[2] + 0.5], [ca * 1.8, sa * 1.8, 1.5], 0xF078_FF78, 0.16, 14);
                    }
                    break;
                }
            }
        }
    }

    /// Push one client-local Warmup chat line (`sender: text`). Keeps only the newest
    /// `MAX_CHAT_TOASTS` lines; each lives `CHAT_TOAST_TICKS` (5 s). Zero wire cost.
    pub fn push_chat_toast(&mut self, sender: &str, text: &str) {
        let toast = ChatToast::new(sender, text);
        let n = (self.chat_toast_count as usize).min(MAX_CHAT_TOASTS);
        if n == MAX_CHAT_TOASTS {
            self.chat_toast_ring.copy_within(1.., 0);
            self.chat_toast_ring[MAX_CHAT_TOASTS - 1] = toast;
        } else {
            self.chat_toast_ring[n] = toast;
            self.chat_toast_count = (n + 1) as u8;
        }
    }

    /// Age every toast by one tick and drop expired ones. Called automatically once per sim /
    /// replica frame (`step_announcer_and_mp_hud` + guest `begin_guest_frame`); UI need not call it.
    pub fn step_chat_toasts(&mut self) {
        let n = (self.chat_toast_count as usize).min(MAX_CHAT_TOASTS);
        let mut kept = 0usize;
        for i in 0..n {
            let mut t = self.chat_toast_ring[i];
            t.ttl_ticks = t.ttl_ticks.saturating_sub(1);
            if t.ttl_ticks > 0 {
                self.chat_toast_ring[kept] = t;
                kept += 1;
            }
        }
        for slot in &mut self.chat_toast_ring[kept..] {
            *slot = ChatToast::EMPTY;
        }
        self.chat_toast_count = kept as u8;
    }

    /// Live toasts, oldest first (at most `MAX_CHAT_TOASTS`).
    pub fn chat_toasts(&self) -> &[ChatToast] {
        &self.chat_toast_ring[..(self.chat_toast_count as usize).min(MAX_CHAT_TOASTS)]
    }

    /// Zero-reload Warmup -> Live reset (world half). Cleanly clears everything a finished
    /// warmup could have left behind without reloading the map: team/FFA scores, per-seat
    /// kills / deaths / streaks / medals / accolade telemetry, objective state (flags home,
    /// hill timers, `ctf_scores`), pickups & respawn timers, vehicles (occupants ejected first,
    /// then back on their spawn pads), projectiles / grenades, visual bolts, particles, decals,
    /// notices, kill feed and spectate state. Leaves `is_warmup = false`, `mp_winner = -1`,
    /// `tick_count = 0`. Seat poses / health / ammo are re-seeded by `Duel::reset_for_live`.
    pub fn reset_mp_for_live(&mut self) {
        self.reset_mp_for_live_with_col(None);
    }

    pub(crate) fn reset_mp_for_live_with_col(&mut self, col: Option<CollisionWorld<'_>>) {
        // Eject occupants BEFORE touching the vehicles so nobody is left seated in a
        // respawned hull (and nobody is teleported along with a reset pad).
        for bi in 0..MAX_BIPEDS {
            if self.biped_vehicle(bi).is_some() {
                match col {
                    Some(c) => {
                        self.exit_vehicle_with_col(bi, c);
                    }
                    None => {
                        self.exit_vehicle(bi);
                    }
                }
            }
        }
        for vi in 0..MAX_VEHICLES {
            let v = &self.vehicles[vi];
            if v.active || v.respawn_ticks > 0 || v.spawn_pos != [0.0; 3] {
                self.respawn_vehicle_slot(vi);
            }
        }
        for p in &mut self.projectiles {
            *p = Projectile::EMPTY;
        }
        self.visual_bolts = [VisualBolt::EMPTY; MAX_VISUAL_BOLTS];
        self.visual_bolt_cursor = 0;
        for pt in &mut self.particles {
            *pt = Particle::EMPTY;
        }
        self.particle_cursor = 0;
        for d in &mut self.decals {
            *d = Decal::EMPTY;
        }
        self.decal_cursor = 0;
        for bd in &mut self.blood_decals {
            *bd = Decal::EMPTY;
        }
        self.blood_decal_cursor = 0;
        self.broken_glass = [u32::MAX; 48];
        self.broken_glass_count = 0;
        // Pickups: dynamic drops vanish, map pickups return to ready on their spawn pads.
        for pk in &mut self.pickups {
            if pk.is_dynamic_drop {
                *pk = props::SimPickup::EMPTY;
            } else if pk.bsp_mask != 0 && pk.model_index != u16::MAX {
                pk.active = true;
                pk.pos = pk.spawn_pos;
                pk.respawn_ticks = 0;
            }
        }
        self.pickup_hud = props::PickupHudState::EMPTY;
        // Per-seat scoreboard / career telemetry.
        for b in &mut self.bipeds {
            b.kills = 0;
            b.deaths = 0;
            b.current_spree = 0;
            b.best_spree = 0;
            b.headshot_kills = 0;
            b.grenade_kills = 0;
            b.melee_kills = 0;
            b.splatter_kills = 0;
            b.weapon_kills = [0; 8];
            b.last_hit_flags = 0;
            b.last_kill_flags = 0;
        }
        self.mp_scores = [0; 2];
        self.mp_kills = 0;
        self.mp_deaths = 0;
        self.mp_winner = -1;
        self.mp_round_end_ticks = 0;
        self.mp_round_number = 1;
        self.mp_bot_respawn = [0; MAX_BIPEDS];
        self.mp_notice_kind = 0;
        self.mp_notice_seat = 0;
        self.mp_notice_ticks = 0;
        self.enemy_kills_count = 0;
        self.mp_objective.reset_for_map(self.script_vm.mission_id);
        if !self.mp_config.mode.hill_moves() {
            self.mp_objective.hill_move_ticks = 0;
        }
        self.reset_mp_hud_and_announce();
        self.spectate_target = None;
        self.death_cam_ticks = 0;
        self.respawn_timer = 0;
        self.pending_death_revert = false;
        self.last_damage_ticks = 0;
        self.last_shot_hit = false;
        self.hitmarker_ticks = 0;
        self.hitmarker_kind = HITMARKER_NONE;
        self.hitmarker_audio_pending = HITMARKER_NONE;
        self.teleport_flash_ticks = 0;
        self.hs_vm.shake_intensity = 0.0;
        self.mp_round_restarted = true;
        self.is_warmup = false;
        self.tick_count = 0;
    }

    pub fn restart_mp_round(&mut self) {
        let mid = self.script_vm.mission_id;
        let is_bg = mid == pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        let is_bc = mid == pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        let is_hh = mid == pack_format::campaign::HANG_EM_HIGH_MISSION_ID;
        let is_co = mid == pack_format::campaign::CHILL_OUT_MISSION_ID;
        let is_wz = mid == pack_format::campaign::WIZARD_MISSION_ID;
        let is_dm = mid == pack_format::campaign::DAMNATION_MISSION_ID;
        let is_sw = mid == pack_format::campaign::SIDEWINDER_MISSION_ID;
        if !is_bg && !is_bc && !is_hh && !is_co && !is_wz && !is_dm && !is_sw {
            return;
        }
        for p in &mut self.projectiles {
            *p = Projectile::EMPTY;
        }
        for pt in &mut self.particles {
            *pt = Particle::EMPTY;
        }
        for d in &mut self.decals {
            *d = Decal::EMPTY;
        }
        for bd in &mut self.blood_decals {
            *bd = Decal::EMPTY;
        }
        self.blood_decal_cursor = 0;
        self.broken_glass_count = 0;
        self.death_cam_ticks = 0;
        self.spectate_target = None;
        self.respawn_timer = 0;
        self.pending_death_revert = false;
        self.last_damage_ticks = 0;
        self.pickup_hud = props::PickupHudState::EMPTY;
        self.hs_vm.shake_intensity = 0.0;

        // Baseline pickup reset in sim; renderer also refreshes swapped slots cleanly from resident PROP_PACK.
        for pk in &mut self.pickups {
            if pk.is_dynamic_drop {
                pk.active = false;
                pk.respawn_ticks = 0;
            } else if pk.bsp_mask != 0 && pk.model_index != u16::MAX {
                pk.active = true;
                pk.pos = pk.spawn_pos;
                pk.respawn_ticks = 0;
                pk.grounded = false;
            }
        }

        let pi = self.player_index;
        {
            let p = &mut self.bipeds[pi];
            p.active = true;
            p.death_flying = false;
            p.death_bounced = false;
            p.death_ticks = 0;
            p.anim_clip = 0;
            p.fire_cooldown = 0;
            p.fire_anim_ticks = 0;
            p.reload_timer = 0;
            p.shotgun_reload_stage = 0;
            p.shotgun_reload_was_empty = false;
            p.weapon_bloom = 0.0;
            p.melee_cooldown = 0;
            p.melee_hit_delay = 0;
            p.melee_hit_is_flag = false;
            p.plasma_heat = 0.0;
            p.plasma_overheated = false;
            p.plasma_charge = 0.0;
            p.stuck_needles = 0;
            p.needle_fuse_ticks = 0;
            p.hit_flash_ticks = 0;
            p.shield_delay_ticks = 0;
            p.shield_depleted_ticks = 0;
            p.flinch_ticks = 0;
            p.crouching = false;
            p.on_ground = true;
        }
        self.fp_weapon.set_unarmed(false, WeaponKind::AssaultRifle);
        // Mix round + match clock entropy so every rematch produces fresh varied spawns!
        let round_ent = self.tick_count
            ^ (self.mp_round_number as u32).wrapping_mul(0x9E37_79B9)
            ^ (self.mp_kills as u32).wrapping_mul(0x85EB_CA6B);
        self.seed_mp_rng(round_ent);

        if is_bg {
            let _ = self.spawn_bloodgulch_bots();
        } else if is_bc {
            let _ = self.spawn_battlecreek_bots();
        } else if is_hh {
            let _ = self.spawn_hangemhigh_bots();
        } else if is_co {
            let _ = self.spawn_chillout_bots();
        } else if is_wz {
            let _ = self.spawn_wizard_bots();
        } else if is_sw {
            let _ = self.spawn_sidewinder_bots();
        } else {
            let _ = self.spawn_damnation_bots();
        }
        self.mp_round_end_ticks = 0;
        self.mp_round_number = self.mp_round_number.saturating_add(1).max(2);
        self.mp_round_restarted = true;
    }

    pub fn step_multiplayer_slayer(&mut self) {
        self.step_multiplayer_slayer_with_col(None);
    }

    #[inline(never)]
    pub fn step_multiplayer_slayer_with_col(&mut self, col: Option<CollisionWorld<'_>>) {
        self.mp_round_restarted = false;
        let mid = self.script_vm.mission_id;
        let is_bg = mid == pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        let is_bc = mid == pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        let is_hh = mid == pack_format::campaign::HANG_EM_HIGH_MISSION_ID;
        let is_co = mid == pack_format::campaign::CHILL_OUT_MISSION_ID;
        let is_wz = mid == pack_format::campaign::WIZARD_MISSION_ID;
        let is_dm = mid == pack_format::campaign::DAMNATION_MISSION_ID;
        let is_sw = mid == pack_format::campaign::SIDEWINDER_MISSION_ID;
        if !is_bg && !is_bc && !is_hh && !is_co && !is_wz && !is_dm && !is_sw {
            return;
        }
        if self.mp_winner >= 0 {
            if self.mp_round_end_ticks > 1 {
                self.mp_round_end_ticks -= 1;
            } else {
                self.restart_mp_round();
            }
            return;
        }
        self.step_mp_objective(MAX_BIPEDS, u64::MAX, col);
        if self.mp_winner >= 0 {
            return;
        }
        // Use the full unified retail-verified Red & Blue pools (9-10 spawns per side, 18-20 across the whole map in FFA!)
        let (red_pool, blue_pool) = Self::mp_map_spawn_pools(mid);
        let snap_spawn = |mut sp: [f32; 3], fallback: [f32; 3]| -> [f32; 3] {
            if let Some(c) = col {
                if let Some(hit) = collision::raycast_world([sp[0], sp[1], sp[2] + 0.85], [0.0, 0.0, -1.0], 3.0, c) {
                    if hit.normal[2].abs() >= 0.55 {
                        sp[2] = hit.point[2] + 0.04;
                        return sp;
                    }
                }
                if let Some(fh) = collision::raycast_world([fallback[0], fallback[1], fallback[2] + 0.85], [0.0, 0.0, -1.0], 3.0, c) {
                    if fh.normal[2].abs() >= 0.55 {
                        return [fallback[0], fallback[1], fh.point[2] + 0.04];
                    }
                }
                return fallback;
            }
            sp
        };

        let mut all_sp = [([0.0f32; 3], 0.0f32, 0u8); 24];
        let mut all_len = 0usize;
        for &e in red_pool {
            if all_len < all_sp.len() {
                all_sp[all_len] = e;
                all_len += 1;
            }
        }
        for &e in blue_pool {
            if all_len < all_sp.len() {
                all_sp[all_len] = e;
                all_len += 1;
            }
        }
        let is_team_mode = self.mp_config.mode.is_team();
        let pick_safe_local_spawn = |world: &mut World, who: usize, team: u8| -> ([f32; 3], f32) {
            let candidates: &[([f32; 3], f32, u8)] = if !is_team_mode {
                &all_sp[..all_len]
            } else if (team & 1) == 1 {
                blue_pool
            } else {
                red_pool
            };
            let mut others = [[0.0f32; 3]; MAX_BIPEDS];
            let mut other_cnt = 0usize;
            let mut hostiles = [[0.0f32; 3]; MAX_BIPEDS];
            let mut hostile_cnt = 0usize;
            for j in 0..MAX_BIPEDS {
                if j == who || !world.bipeds[j].active || world.bipeds[j].health <= 0.0 {
                    continue;
                }
                others[other_cnt] = world.bipeds[j].pos;
                other_cnt += 1;
                if !is_team_mode || world.bipeds[j].team != team {
                    hostiles[hostile_cnt] = world.bipeds[j].pos;
                    hostile_cnt += 1;
                }
            }
            let mut scores = [-1.0f32; 24];
            let mut best_score = -1.0f32;
            for (ci, &(raw_sp, _, _)) in candidates.iter().enumerate() {
                let sp = snap_spawn(raw_sp, candidates[0].0);
                let mut min_d = f32::INFINITY;
                for &o in &others[..other_cnt] {
                    let dx = o[0] - sp[0];
                    let dy = o[1] - sp[1];
                    let dz = o[2] - sp[2];
                    let d = sqrtf_approx(dx * dx + dy * dy + dz * dz);
                    if d < min_d {
                        min_d = d;
                    }
                }
                let dist_r = if other_cnt == 0 { 1.0 } else { ((min_d - 2.0) / 5.0).clamp(0.02, 1.0) };
                let haz = multiplayer::spawn_hazard_weight(sp, world, &hostiles[..hostile_cnt], col);
                let score = dist_r * haz;
                scores[ci] = score;
                if score > best_score {
                    best_score = score;
                }
            }
            // Pick uniformly at random among the safest top-tier spots so respawns never camp one static corner!
            let threshold = (best_score * 0.88).max(best_score - 0.05);
            let mut top = [0usize; 24];
            let mut top_n = 0usize;
            for ci in 0..candidates.len() {
                if scores[ci] >= threshold {
                    top[top_n] = ci;
                    top_n += 1;
                }
            }
            let best_i = if top_n > 0 {
                top[(world.next_mp_rand() as usize) % top_n]
            } else {
                (world.next_mp_rand() as usize) % candidates.len()
            };
            (candidates[best_i].0, candidates[best_i].1)
        };

        let pi = self.player_index;
        if self.bipeds[pi].health <= 0.0 && self.death_cam_ticks == 1 {
            self.mp_deaths = self.mp_deaths.saturating_add(1);
        }
        if self.bipeds[pi].health <= 0.0 && self.death_cam_ticks >= 90 {
            for v in &mut self.vehicles {
                for seat in &mut v.seats {
                    if *seat == pi as i16 {
                        *seat = -1;
                    }
                }
            }
            let pteam = self.bipeds[pi].team;
            let (raw_sp, syaw) = pick_safe_local_spawn(self, pi, pteam);
            let p_fb = if !is_team_mode {
                raw_sp
            } else if (pteam & 1) == 0 {
                red_pool[0].0
            } else {
                blue_pool[0].0
            };
            let sp = snap_spawn(raw_sp, p_fb);
            let p = &mut self.bipeds[pi];
            p.pos = sp;
            p.vel = [0.0; 3];
            p.on_ground = true;
            p.crouching = false;
            p.yaw = syaw;
            p.pitch = 0.0;
            p.health = p.max_health;
            p.shield = p.max_shield;
            p.overshield_charge_ticks = 0;
            p.active_camo_ticks = 0;
            p.death_flying = false;
            p.death_bounced = false;
            p.death_ticks = 0;
            p.anim_clip = 0;
            p.fire_cooldown = 0;
            p.reload_timer = 0;
            p.shotgun_reload_stage = 0;
            p.shotgun_reload_was_empty = false;
            p.weapon_bloom = 0.0;
            p.plasma_heat = 0.0;
            p.plasma_overheated = false;
            p.plasma_charge = 0.0;
            p.stuck_needles = 0;
            p.grenades = 2;
            p.plasma_grenades = 2;
            p.selected_grenade = 0;
            p.weapons[0] = WeaponSlot { kind: WeaponKind::AssaultRifle, mag_ammo: 60, reserve_ammo: 540 };
            p.weapons[1] = if is_bg {
                WeaponSlot { kind: WeaponKind::SniperRifle, mag_ammo: 4, reserve_ammo: 20 }
            } else {
                WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 108 }
            };
            p.active_weapon = 0;
            p.zoom_level = 0;
            p.scoped = false;
            self.apply_mp_variant_loadout(pi, is_bg);
            self.death_cam_ticks = 0;
            self.spectate_target = None;
            self.respawn_timer = 0;
            self.last_damage_ticks = 0;
            self.pending_death_revert = false;
            self.audio_queue.shield_low_timer = 0;
            self.audio_queue.push_2d(pack_format::SoundId::PlayerRespawn, 0.92);
        }

        for bi in 0..MAX_BIPEDS {
            if bi == pi || self.bipeds[bi].is_player {
                continue;
            }
            if !self.bipeds[bi].active && self.mp_bot_respawn[bi] == 0 {
                continue;
            }
            if self.bipeds[bi].active && self.bipeds[bi].health <= 0.0 {
                if self.mp_bot_respawn[bi] == 0 {
                    self.mp_bot_respawn[bi] = 90;
                }
            }
            if self.mp_bot_respawn[bi] > 0 {
                self.mp_bot_respawn[bi] -= 1;
                if self.mp_bot_respawn[bi] == 0 {
                    let team = self.bipeds[bi].team;
                    let (raw_sp, yaw) = pick_safe_local_spawn(self, bi, team);
                    let b_fb = if !is_team_mode {
                        raw_sp
                    } else if (team & 1) == 0 {
                        red_pool[0].0
                    } else {
                        blue_pool[0].0
                    };
                    let sp = snap_spawn(raw_sp, b_fb);
                    let b = &mut self.bipeds[bi];
                    b.active = true;
                    b.death_flying = false;
                    b.death_bounced = false;
                    b.pos = sp;
                    b.vel = [0.0; 3];
                    b.yaw = yaw;
                    b.health = b.max_health.max(75.0);
                    b.shield = b.max_shield.max(75.0);
                    b.overshield_charge_ticks = 0;
                    b.active_camo_ticks = 0;
                    b.death_ticks = 0;
                    b.anim_clip = 0;
                    b.anim_phase = 0.0;
                    b.grenades = 2;
                    // Reset bot weapons on respawn to standard AR + Pistol loadout (never keep picked-up power weapons across lives!).
                    let spawn_wk: u8 = if (bi & 1) == 0 { 0 } else { 1 };
                    b.weapons[0] = if spawn_wk == 1 {
                        WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 108 }
                    } else {
                        WeaponSlot { kind: WeaponKind::AssaultRifle, mag_ammo: 60, reserve_ammo: 300 }
                    };
                    b.weapons[1] = if spawn_wk == 1 {
                        WeaponSlot { kind: WeaponKind::AssaultRifle, mag_ammo: 60, reserve_ammo: 300 }
                    } else {
                        WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 108 }
                    };
                    b.active_weapon = 0;
                    b.wake();
                    self.ai[bi].enabled = true;
                    self.ai[bi].weapon_kind = spawn_wk;
                    self.ai[bi].burst_rem = 0;
                    self.ai[bi].fire_cd = 18;
                    self.ai[bi].home_pos = sp;
                    self.ai[bi].last_known_pos = sp;
                    self.ai[bi].target_idx = -1;
                    self.ai[bi].seen_target = false;
                    self.ai[bi].alert_ticks = 0;
                    self.ai[bi].patrol_wp = (1 + ((bi + (self.tick_count as usize)) % 5)) as u8;
                    self.apply_mp_variant_loadout(bi, is_bg);
                }
            }
        }
        self.validate_spectate_target();
    }

    /// True if `idx` is a living teammate that the dead local player may spectate in team MP.
    pub fn can_spectate_biped(&self, idx: usize) -> bool {
        if !pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id)
            || !self.mp_config.mode.is_team()
        {
            return false;
        }
        let pi = self.player_index;
        if idx >= MAX_BIPEDS || idx == pi {
            return false;
        }
        let local = &self.bipeds[pi];
        if local.active && local.health > 0.0 && self.death_cam_ticks == 0 {
            return false;
        }
        let b = &self.bipeds[idx];
        b.active && b.health > 0.0 && b.team == local.team
    }

    /// True if at least one living teammate is available to spectate while dead in team MP.
    pub fn has_spectate_candidates(&self) -> bool {
        (0..MAX_BIPEDS).any(|i| self.can_spectate_biped(i))
    }

    fn find_adjacent_spectate_target(&self, from: Option<usize>, dir: i32) -> Option<usize> {
        let step = if dir < 0 { MAX_BIPEDS - 1 } else { 1 };
        let start = match from {
            Some(cur) if cur < MAX_BIPEDS => (cur + step) % MAX_BIPEDS,
            _ if dir < 0 => MAX_BIPEDS - 1,
            _ => 0,
        };
        for off in 0..MAX_BIPEDS {
            let idx = (start + off * step) % MAX_BIPEDS;
            if self.can_spectate_biped(idx) {
                return Some(idx);
            }
        }
        None
    }

    /// Reconcile `spectate_target`: clear on respawn / non-MP / FFA, and auto-advance
    /// to the next living teammate if the currently spectated teammate dies or disconnects.
    pub fn validate_spectate_target(&mut self) -> Option<usize> {
        let local_alive = self.bipeds[self.player_index].active
            && self.bipeds[self.player_index].health > 0.0
            && self.death_cam_ticks == 0;
        if local_alive
            || !pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id)
            || !self.mp_config.mode.is_team()
        {
            self.spectate_target = None;
            return None;
        }
        if let Some(cur) = self.spectate_target {
            if !self.can_spectate_biped(cur) {
                self.spectate_target = self.find_adjacent_spectate_target(Some(cur), 1);
            }
        }
        self.spectate_target
    }

    /// Edge-triggered client-local death-cam spectating (`[L]` prev / `[R]` next) across living
    /// teammates during the MP respawn countdown.
    pub fn update_death_spectate(&mut self, prev_edge: bool, next_edge: bool) -> Option<usize> {
        let local_dead = self.death_cam_ticks > 0
            || (self.bipeds[self.player_index].active && self.bipeds[self.player_index].health <= 0.0);
        if !local_dead
            || !pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id)
            || !self.mp_config.mode.is_team()
        {
            self.spectate_target = None;
            return None;
        }
        if prev_edge && !next_edge {
            self.spectate_target = self.find_adjacent_spectate_target(self.spectate_target, -1);
        } else if next_edge && !prev_edge {
            self.spectate_target = self.find_adjacent_spectate_target(self.spectate_target, 1);
        } else {
            return self.validate_spectate_target();
        }
        self.spectate_target
    }

    #[inline]
    pub fn step_bloodgulch_slayer(&mut self) {
        self.step_multiplayer_slayer();
    }

    pub fn snap_hs_bipeds_and_riders(
        &mut self,
        col_world: &collision::CollisionWorld<'_>,
        script_bytes: &[u8],
        placements: &[pack_format::prop_pack::PackPropPlacement],
    ) {
        if !self.hs_vm.loaded {
            return;
        }
        let obj_types = pack_format::script_pack::parse_script_header(script_bytes)
            .map(|h| pack_format::script_pack::script_obj_types(script_bytes, h))
            .unwrap_or(&[]);

        // 1. Floor-snap walking cutscene bipeds onto BSP collision
        if !col_world.tris.is_empty() {
            for o in &mut self.hs_vm.obj_overrides {
                if o.name_idx == u16::MAX || o.attached_to != u16::MAX {
                    continue;
                }
                let ot = obj_types.get(o.name_idx as usize).copied().unwrap_or(0);
                // A transport can descend under inertia with no horizontal stick input.
                // The motion flag only tracks the pilot's stick, not actual velocity.
                let active_aircraft_descent = ot == 1 && !o.hover_locked
                    && ((o.plane_init && o.rec_anim_idx != u16::MAX) || (o.rec_hover_on_end && o.vel[2] < 0.0));
                if !o.is_moving && !active_aircraft_descent {
                    continue;
                }
                if ot == 1 {
                    // Keep the existing clearance above level collision (matches OpenCE mass-point ground
                    // contact for Spirit/Pelican dropships descending onto uneven LZ terrain).
                    let cur_pos = if o.has_pos {
                        o.pos
                    } else if let Some(pl) = placements.iter().find(|p| p.name_index == o.name_idx as i16) {
                        [pl.pos[0] + o.rec_delta[0], pl.pos[1] + o.rec_delta[1], pl.pos[2] + o.rec_delta[2]]
                    } else {
                        continue;
                    };
                    let origin = [cur_pos[0], cur_pos[1], cur_pos[2] + 6.0];
                    let occupied_descent = !o.plane_init && o.rec_hover_on_end && o.vel[2] < 0.0
                        && self.bipeds.iter().any(|b| b.active && b.riding_obj_name_idx == o.name_idx as i16);
                    if let Some(hit) = collision::raycast_world(origin, [0.0, 0.0, -1.0], 26.0, *col_world) {
                        let min_z = (origin[2] - hit.t) + if o.plane_init { 1.0 } else { 1.8 };
                        if cur_pos[2] < min_z {
                            if o.has_pos {
                                o.pos[2] = min_z;
                            } else {
                                o.pos = [cur_pos[0], cur_pos[1], min_z];
                                o.has_pos = true;
                                o.rec_delta = [0.0; 3];
                            }
                            if o.vel[2] < 0.0 {
                                o.vel[2] = 0.0;
                            }
                        }
                    } else if occupied_descent {
                        if o.has_pos {
                            o.pos[2] -= o.vel[2];
                        } else {
                            o.rec_delta[2] -= o.vel[2];
                        }
                        o.vel[2] = 0.0;
                    }
                    continue;
                }
                let cur_pos = if o.has_pos {
                    o.pos
                } else if let Some(pl) = placements.iter().find(|p| p.name_index == o.name_idx as i16) {
                    [pl.pos[0] + o.rec_delta[0], pl.pos[1] + o.rec_delta[1], pl.pos[2] + o.rec_delta[2]]
                } else {
                    continue;
                };
                // Guard walking cutscene bipeds against clipping through solid interior BSP walls
                if o.has_pos {
                    let prev_xy = [cur_pos[0] - o.vel[0], cur_pos[1] - o.vel[1], cur_pos[2]];
                    if o.vel[0] * o.vel[0] + o.vel[1] * o.vel[1] > 1e-6
                        && check_wall_segment(prev_xy, cur_pos, col_world.without_props()).is_some()
                    {
                        o.pos[0] = prev_xy[0];
                        o.pos[1] = prev_xy[1];
                        o.vel[0] = 0.0;
                        o.vel[1] = 0.0;
                    }
                }
                // Raycast downward from waist height (`z + 0.55`) up to `1.4 wu` down
                let origin = [cur_pos[0], cur_pos[1], cur_pos[2] + 0.55];
                if let Some(hit) = collision::raycast_world(origin, [0.0, 0.0, -1.0], 1.4, *col_world) {
                    let floor_z = origin[2] - hit.t;
                    if (floor_z - cur_pos[2]).abs() <= 0.65 {
                        // Smooth step up/down stairs (`<= 0.08 wu/tick`)
                        let nz = cur_pos[2] + (floor_z - cur_pos[2]).clamp(-0.08, 0.08);
                        if o.has_pos {
                            o.pos[2] = nz;
                        } else {
                            o.pos = [cur_pos[0], cur_pos[1], nz];
                            o.has_pos = true;
                            o.rec_delta = [0.0; 3];
                        }
                    }
                }
            }
        }

        // 2. Keep AI bipeds riding in scripted dropships locked to authentic Bungie Pelican/Dropship seat markers,
        //    and snap newly-unloaded AI bipeds cleanly onto the BSP floor if below terrain!
        // Exact retail `vehicles\pelican\pelican.mode` `p-rider*` troop-bay benches (starboard opposite Chief first!)
        // Retail Pelican troop bay: +X = cockpit/nose, -X = open rear ramp (`cargo = -1.66`).
        // Place Marines along the starboard/port benches aft of Chief (+0.51, +0.57) facing inward by the open ramp!
        // Retail Pelican troop bay: +X = forward cabin, -X = open rear ramp.
        // Place Marines cleanly along the interior forward/side benches (+0.15..+1.55, y = +-0.82)
        // with a per-vehicle seat counter so Echo 419 & Bravo 022 never collide AND the open rear ramp
        // stays 100% clear (unobstructed ocean & Bravo 022 view, 1:1 with retail Halo CE)!
        const PELICAN_SEATS: [([f32; 3], f32); 6] = [
            ([-0.08, -0.84, 0.34],  1.57), // starboard interior doorway bulkhead (framed neatly at far-left edge like Xbox CE!)
            ([ 0.42, -0.82, 0.44],  1.57), // starboard mid bench inside troop bay
            ([ 0.92, -0.82, 0.44],  1.57), // starboard forward bench inside troop bay
            ([ 1.42, -0.82, 0.44],  1.57), // starboard front bench inside troop bay
            ([ 0.95,  0.76, 0.44], -1.57), // port forward bench beside Chief
            ([ 1.45,  0.76, 0.44], -1.57), // port front bench
        ];
        let mut veh_seat_counts: [(i16, u8); 4] = [(-1, 0); 4];
        for bi in 0..MAX_BIPEDS {
            if bi == self.player_index || !self.bipeds[bi].active {
                continue;
            }
            let ridx = self.bipeds[bi].riding_obj_name_idx;
            if ridx >= 0 {
                if let Some((dp, dyaw)) = self.hs_vm.resolve_obj_world_pose(ridx as u16, placements) {
                    let mut seat_ord = 0usize;
                    for slot in &mut veh_seat_counts {
                        if slot.0 == ridx {
                            seat_ord = slot.1 as usize;
                            slot.1 = slot.1.saturating_add(1);
                            break;
                        } else if slot.0 < 0 {
                            slot.0 = ridx;
                            slot.1 = 1;
                            seat_ord = 0;
                            break;
                        }
                    }
                    let (so, yaw_off) = PELICAN_SEATS[seat_ord % PELICAN_SEATS.len()];
                    // Transform passenger seat through aircraft live banked 3D basis `(plane_fwd, pleft, plane_up)`
                    // so Marines stay solidly planted on Echo 419s bay deck during steep coastal banks!
                    let (wx, wy, wz) = if let Some(ov) = self.hs_vm.get_obj_override(ridx as u16).filter(|o| o.plane_init) {
                        let pf = ov.plane_fwd;
                        let pu = ov.plane_up;
                        let pl = [
                            pu[1] * pf[2] - pu[2] * pf[1],
                            pu[2] * pf[0] - pu[0] * pf[2],
                            pu[0] * pf[1] - pu[1] * pf[0],
                        ];
                        (
                            dp[0] + pf[0] * so[0] + pl[0] * so[1] + pu[0] * so[2],
                            dp[1] + pf[1] * so[0] + pl[1] * so[1] + pu[1] * so[2],
                            dp[2] + pf[2] * so[0] + pl[2] * so[1] + pu[2] * so[2],
                        )
                    } else {
                        let (sy, cy) = sim_sin_cos(dyaw);
                        (
                            dp[0] + cy * so[0] - sy * so[1],
                            dp[1] + sy * so[0] + cy * so[1],
                            dp[2] + so[2],
                        )
                    };
                    let b = &mut self.bipeds[bi];
                    b.pos = [wx, wy, wz];
                    b.yaw = dyaw + yaw_off;
                    b.vel = [0.0; 3];
                }
            } else if !col_world.tris.is_empty() && !self.bipeds[bi].on_ground {
                let bp = self.bipeds[bi].pos;
                // Cast downward from waist height (+0.45) first so indoor NPCs NEVER teleport onto ceilings above them!
                let waist = [bp[0], bp[1], bp[2] + 0.45];
                if let Some(hit) = collision::raycast_world(waist, [0.0, 0.0, -1.0], 2.5, *col_world) {
                    let fz = waist[2] - hit.t;
                    if (fz - bp[2]).abs() <= 0.45 && bp[2] < fz + 0.02 {
                        self.bipeds[bi].pos[2] = fz + 0.02;
                        self.bipeds[bi].vel[2] = 0.0;
                        self.bipeds[bi].on_ground = true;
                    }
                } else {
                    // Truly below outdoor terrain (no floor beneath waist): rescue upward onto terrain surface.
                    let origin = [bp[0], bp[1], bp[2] + 6.0];
                    if let Some(hit) = collision::raycast_world(origin, [0.0, 0.0, -1.0], 10.0, *col_world) {
                        let fz = origin[2] - hit.t;
                        if bp[2] < fz - 0.1 {
                            self.bipeds[bi].pos[2] = fz + 0.05;
                            self.bipeds[bi].vel[2] = 0.0;
                            self.bipeds[bi].on_ground = true;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collision::make_collision_tri;

    #[test]
    fn step_2_2_900_ticks_pool_full_and_sleeping_parity() {
        // Pool size must stay well below 4 MB
        assert!(core::mem::size_of::<World>() < 4 * 1024 * 1024);

        // Pool full returns Err without crash
        let mut w_full = World::new([0.0, 0.0, 0.0], 0.0);
        for i in 1..MAX_BIPEDS {
            assert_eq!(w_full.spawn_biped([i as f32, 0.0, 0.0], 0.0), Ok(i));
        }
        assert_eq!(w_full.spawn_biped([99.0, 0.0, 0.0], 0.0), Err(PoolFull));

        // Sleeping ON vs Sleeping OFF must match world_state_hash at every 30th tick for 900 ticks!
        let floor = [
            make_collision_tri([-50.0, -50.0, 0.0], [50.0, -50.0, 0.0], [50.0, 50.0, 0.0]),
            make_collision_tri([-50.0, -50.0, 0.0], [50.0, 50.0, 0.0], [-50.0, 50.0, 0.0]),
        ];
        let mut w_on = World::new([0.0, 0.0, 0.0], 0.0);
        w_on.sleeping_enabled = true;
        w_on.spawn_biped([5.0, 0.0, 0.0], 0.0).unwrap();

        let mut w_off = World::new([0.0, 0.0, 0.0], 0.0);
        w_off.sleeping_enabled = false;
        w_off.spawn_biped([5.0, 0.0, 0.0], 0.0).unwrap();

        for t in 1..=900 {
            let mut cv = ControlValues::default();
            if t % 60 < 20 { cv.move_forward = 1.0; }
            if t == 120 { cv.jump = true; }
            w_on.tick_controls(cv, &floor);
            w_off.tick_controls(cv, &floor);
            if t % 30 == 0 {
                assert_eq!(
                    w_on.world_state_hash(),
                    w_off.world_state_hash(),
                    "sleeping mismatch at tick {}",
                    t
                );
            }
        }
        assert_eq!(w_on.tick_count, 900);
    }



    #[test]
    fn step_3_11_decal_ring_buffer_caps_at_32_and_evicts_first() {
        let mut w = World::new([0.0; 3], 0.0);
        for i in 0..33u32 {
            w.add_decal([i as f32, 0.0, 0.0], [0.0, 0.0, 1.0]);
        }
        assert_eq!(w.active_decal_count(), 32);
        // Decal id 1 was overwritten by decal id 33
        assert!(!w.decals.iter().any(|d| d.active && d.id == 1));
        assert!(w.decals.iter().any(|d| d.active && d.id == 33));
    }

    #[test]
    fn step_3_7_patrol_biped_reaches_waypoint_without_passing_wall() {
        let geom = [
            make_collision_tri([-20.0, -20.0, 0.0], [20.0, -20.0, 0.0], [20.0, 20.0, 0.0]),
            make_collision_tri([-20.0, -20.0, 0.0], [20.0, 20.0, 0.0], [-20.0, 20.0, 0.0]),
            // Wall at x = 3.0
            make_collision_tri([3.0, -10.0, 0.0], [3.0, -10.0, 4.0], [3.0, 10.0, 4.0]),
            make_collision_tri([3.0, -10.0, 0.0], [3.0, 10.0, 4.0], [3.0, 10.0, 0.0]),
        ];
        let mut w = World::new([-5.0, 0.0, 0.0], 0.0);
        let ei = w.spawn_enemy(3, [0.0, 0.0, 0.0], 0.0, Some([2.0, 0.0, 0.0])).unwrap();
        let mut reached = false;
        for _ in 0..120 {
            w.tick_controls(ControlValues::default(), &geom);
            if (w.bipeds[ei].pos[0] - 2.0).abs() < 0.3 {
                reached = true;
            }
            assert!(w.bipeds[ei].pos[0] <= 3.0 - 0.2, "enemy passed wall!");
        }
        assert!(reached, "patrol enemy never reached waypoint");
    }

    #[test]
    fn step_2_8_and_2_9_firing_damage_and_aim_assist_override() {
        let floor = [
            make_collision_tri([-50.0, -50.0, 0.0], [50.0, -50.0, 0.0], [50.0, 50.0, 0.0]),
            make_collision_tri([-50.0, -50.0, 0.0], [50.0, 50.0, 0.0], [-50.0, 50.0, 0.0]),
        ];

        // Place target 6.0 wu ahead (inside AR 7.5 wu RRR), offset by 3.3 degrees (0.058 rad):
        // outside AR tag_aim_assist_rad (0.044 rad), inside psp_aim_assist_rad (0.068 rad)!
        let target_pos = [7.0, 0.43, 0.0]; // atan2(0.43, 7.0) = 0.061 rad (clear of 0.34 wu capsule!)

        let mut w_orig = World::new([0.0, 0.0, 0.0], 0.0);
        w_orig.psp_aim_assist_override = false;
        let t_orig = w_orig.spawn_biped(target_pos, 0.0).unwrap();

        let mut w_psp = World::new([0.0, 0.0, 0.0], 0.0);
        w_psp.psp_aim_assist_override = true;
        let t_psp = w_psp.spawn_biped(target_pos, 0.0).unwrap();

        let fire_cv = ControlValues { fire: true, ..Default::default() };
        w_orig.tick_controls(fire_cv, &floor);
        w_psp.tick_controls(fire_cv, &floor);

        // Original tag angle does NOT pull onto target at 4 deg; PSP override DOES and deals AR damage!
        assert!(!w_orig.aim_assist_active);
        assert_eq!(w_orig.bipeds[t_orig].shield, 75.0);

        assert!(w_psp.aim_assist_active);
        assert!(w_psp.last_shot_hit);
        assert!((w_psp.bipeds[t_psp].shield - (75.0 - WEAPON_AR.damage)).abs() < 1e-3);
        assert_eq!(w_psp.player().weapons[0].mag_ammo, 59);
    }

    #[test]
    fn ar_and_plasma_rifle_retail_shield_health_multipliers() {
        // Exact retail `bloodgulch.map`: MA5B AR = 10.0 base, 1.0x vs cyborg_shield, 1.0x vs cyborg_armor.
        let mut b = Biped::human([0.0, 0.0, 0.0], 0.0);
        b.shield = 75.0;
        b.health = 75.0;
        let d_sh = b.apply_split_damage(WEAPON_AR.damage, 1.0, 1.0);
        assert!((d_sh - 10.0).abs() < 1e-3);
        assert!((b.shield - 65.0).abs() < 1e-3);
        assert!((b.health - 75.0).abs() < 1e-3);
        b.shield = 0.0;
        let d_hp = b.apply_split_damage(WEAPON_AR.damage, 1.0, 1.0);
        assert!((d_hp - 10.0).abs() < 1e-3);
        assert!((b.health - 65.0).abs() < 1e-3);

        // Exact retail `bloodgulch.map`: Plasma Rifle = 13.0 base, 2.0x vs shield (26.0), 0.5x vs body (6.5), 2.0x MP HS (13.0).
        let mut p = Biped::human([0.0, 0.0, 0.0], 0.0);
        p.shield = 75.0;
        p.health = 75.0;
        let p_sh = p.apply_split_damage(WEAPON_PLASMA_RIFLE.damage, 2.0, 0.5);
        assert!((p_sh - 26.0).abs() < 1e-3);
        assert!((p.shield - 49.0).abs() < 1e-3);
        assert!((p.health - 75.0).abs() < 1e-3);
        // Shield-break bleed-through: 1 shield left absorbs 1/26th of the bolt, leaving ~6.25 body HP dmg!
        p.shield = 1.0;
        p.health = 75.0;
        p.apply_split_damage(WEAPON_PLASMA_RIFLE.damage, 2.0, 0.5);
        assert_eq!(p.shield, 0.0);
        assert!((p.health - (75.0 - 13.0 * (25.0 / 26.0) * 0.5)).abs() < 1e-3);
        // Unshielded body (0.5x = 6.5) vs MP headshot (0.5x * 2.0x = 13.0).
        p.health = 75.0;
        p.apply_split_damage(WEAPON_PLASMA_RIFLE.damage, 2.0, 0.5);
        assert!((p.health - 68.5).abs() < 1e-3);
        p.apply_split_damage(WEAPON_PLASMA_RIFLE.damage, 2.0, 0.5 * 2.0);
        assert!((p.health - 55.5).abs() < 1e-3);
    }

    #[test]
    fn mp_halo_ce_weapon_ttk_stun_crouch_jump_and_biped_collision_parity() {
        let floor = [
            make_collision_tri([-20.0, -20.0, 0.0], [20.0, -20.0, 0.0], [20.0, 20.0, 0.0]),
            make_collision_tri([-20.0, -20.0, 0.0], [20.0, 20.0, 0.0], [-20.0, 20.0, 0.0]),
        ];

        // 1. M6D Pistol iconic Halo CE 3-shot headshot kill (2 body + 1 head = dead!) & 5-shot body kill!
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.bipeds[0].active_weapon = 1; // M6D Pistol
        w.bipeds[0].weapons[1] = WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 108 };
        let ti = w.spawn_biped([6.0, 0.0, 0.0], core::f32::consts::PI).unwrap();
        w.bipeds[ti].shield = 75.0;
        w.bipeds[ti].health = 75.0;
        // Aim dead-on at target's head (eye=0.62, head_z=0.58)
        for shot in 1..=3 {
            w.bipeds[0].fire_cooldown = 0;
            w.bipeds[0].weapon_bloom = 0.0;
            w.bipeds[0].pitch = 0.0;
            w.tick_controls(ControlValues { fire: true, ..Default::default() }, &floor);
            if shot < 3 {
                assert!(w.bipeds[ti].health > 0.0, "Pistol should NOT kill in {} shots", shot);
            }
        }
        assert!(w.bipeds[ti].health <= 0.0, "Retail Halo CE M6D Pistol MUST 3-shot headshot kill! sh={} hp={}", w.bipeds[ti].shield, w.bipeds[ti].health);

        // 2. Plasma Rifle retail 26 shield dmg + Plasma Stun (stun_ticks > 0 slows movement!)
        let mut wp = World::new([0.0, 0.0, 0.0], 0.0);
        wp.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::PlasmaRifle, mag_ammo: 100, reserve_ammo: 0 };
        let tp = wp.spawn_biped([5.0, 0.0, 0.0], core::f32::consts::PI).unwrap();
        wp.bipeds[tp].shield = 75.0;
        wp.tick_controls(ControlValues { fire: true, ..Default::default() }, &floor);
        assert!(wp.bipeds[tp].shield <= 49.5, "Plasma Rifle must deal 26.0 shield dmg per bolt, got sh={}", wp.bipeds[tp].shield);
        assert!(wp.bipeds[tp].stun_ticks >= 4, "Plasma Rifle hit must apply Halo CE Plasma Stun!");

        // 3. Sniper Rifle retail 101.0 body shot bleedthrough (strips 75 shield + 26 HP -> 49 HP left!)
        let mut sb = Biped::human([0.0, 0.0, 0.0], 0.0);
        sb.apply_damage(WEAPON_SNIPER.damage);
        assert_eq!(sb.shield, 0.0);
        assert!((sb.health - 49.0).abs() < 1e-3, "Sniper body shot must deal 101.0 (26 HP bleedthrough), hp={}", sb.health);

        // 4. Mid-air Halo CE Crouch-Jump tucks feet up +0.22 wu ONCE per jump (zero double-tuck exploit!)
        let mut wc = World::new([0.0, 0.0, 0.0], 0.0);
        wc.bipeds[0].on_ground = false;
        wc.bipeds[0].pos = [0.0, 0.0, 1.0];
        let z0 = wc.bipeds[0].pos[2];
        wc.bipeds[0].apply_look(ControlValues { crouch: true, ..Default::default() }, false);
        let z1 = wc.bipeds[0].pos[2];
        assert!((z1 - (z0 + (PLAYER_HEIGHT_STAND - PLAYER_HEIGHT_CROUCH))).abs() < 1e-4, "Mid-air crouch must tuck feet +0.22 wu");
        wc.bipeds[0].apply_look(ControlValues { crouch: false, ..Default::default() }, false);
        wc.bipeds[0].apply_look(ControlValues { crouch: true, ..Default::default() }, false);
        assert!((wc.bipeds[0].pos[2] - z1).abs() < 1e-4, "Mid-air crouch spam must NEVER double-tuck!");

        // 5. Solid Biped-vs-Biped collision separates overlapping Spartans & supports head-standing!
        let mut wb = World::new([0.0, 0.0, 0.0], 0.0);
        let b2 = wb.spawn_biped([0.10, 0.0, 0.0], 0.0).unwrap();
        wb.tick_controls(ControlValues::default(), &floor);
        let sep = (wb.bipeds[b2].pos[0] - wb.bipeds[0].pos[0]).abs();
        assert!(sep > 0.25, "Overlapping Spartans must separate solidly instead of ghosting! sep={}", sep);

        // Head-standing: biped 0 landing on top of biped 2 stands cleanly on their head!
        wb.bipeds[0].pos = [wb.bipeds[b2].pos[0], wb.bipeds[b2].pos[1], PLAYER_HEIGHT_STAND - 0.02];
        wb.bipeds[0].vel = [0.0, 0.0, -0.5];
        wb.bipeds[0].on_ground = false;
        wb.tick_controls(ControlValues::default(), &floor);
        assert!(wb.bipeds[0].on_ground, "Standing on another Spartan's head must set on_ground!");
        assert!((wb.bipeds[0].pos[2] - PLAYER_HEIGHT_STAND).abs() < 0.08, "Head-stand Z must rest at standing height, got {}", wb.bipeds[0].pos[2]);
    }
}

#[cfg(test)]
mod phase4_ai_tests {
    use super::*;
    use crate::ai::{AiBehavior, AiTier, AiViewParams, MAX_30HZ_AI};
    use crate::collision::{make_collision_tri, CollisionWorld};
    use pack_format::{PackFiringPos, PackNavNode};

    #[test]
    fn step_4_3_perception_sight_los_and_hearing() {
        // Wall between x=0 and x=4 at x=2
        let wall = [
            make_collision_tri([2.0, -5.0, -1.0], [2.0, 5.0, -1.0], [2.0, 5.0, 4.0]),
            make_collision_tri([2.0, -5.0, -1.0], [2.0, 5.0, 4.0], [2.0, -5.0, 4.0]),
        ];
        let col = CollisionWorld::from_flat(&wall);

        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        // Elite at x=4 facing player (yaw=PI) — wall blocks sight!
        let ei = w.spawn_ai_actor(2, TEAM_COVENANT, 2, [4.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        let view = AiViewParams::from_player(&w);
        w.step_ai(col, &[], &[], view, false);
        assert!(!w.ai[ei].seen_target, "wall must block AI line of sight");
        assert!(!w.ai[ei].heard_target);

        // Player fires -> sound crosses wall -> AI hears it!
        w.emit_sound([0.0, 0.0, 0.6], 10.0, TEAM_HUMAN);
        w.step_ai(col, &[], &[], view, false);
        assert!(!w.ai[ei].seen_target);
        assert!(w.ai[ei].heard_target, "AI must hear gunfire through wall");
        assert!(w.ai[ei].alert_ticks > 0);

        // Without wall -> AI sees player directly!
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert!(w.ai[ei].seen_target, "AI must see player with clear LOS");
        assert_eq!(w.ai[ei].behavior, AiBehavior::Attack);
    }

    #[test]
    fn step_4_4_pathfinding_moves_ai_along_walkable_nodes_to_firing_pos() {
        // 3 connected walkable nodes from x=0 -> x=3 -> x=6
        let nodes = [
            PackNavNode { centroid: [0.0, 0.0, 0.0], surface_index: 0, pf_flags: 64, neighbor_count: 1, neighbors: [1, u16::MAX, u16::MAX, u16::MAX] },
            PackNavNode { centroid: [3.0, 0.0, 0.0], surface_index: 1, pf_flags: 64, neighbor_count: 2, neighbors: [0, 2, u16::MAX, u16::MAX] },
            PackNavNode { centroid: [6.0, 0.0, 0.0], surface_index: 2, pf_flags: 64, neighbor_count: 1, neighbors: [1, u16::MAX, u16::MAX, u16::MAX] },
        ];
        let fps = [PackFiringPos { pos: [6.0, 0.0, 0.0], group_index: 0, cluster_index: 0 }];
        let mut w = World::new([15.0, 0.0, 0.0], core::f32::consts::PI);
        let ei = w.spawn_ai_actor(2, TEAM_COVENANT, 2, [0.0, 0.0, 0.0], 0.0, 0, 1).unwrap();
        w.ai[ei].alert_ticks = 200; // alerted, target out of sight -> MoveToFiringPos

        let start_x = w.bipeds[ei].pos[0];
        let view = AiViewParams::from_player(&w);
        for _ in 0..30 {
            w.step_ai(CollisionWorld::EMPTY, &nodes, &fps, view, false);
            w.tick_controls(ControlValues::default(), &[]);
        }
        assert_eq!(w.ai[ei].chosen_fp, 0);
        assert!(w.bipeds[ei].pos[0] > start_x + 0.8, "AI should move along nav nodes toward firing position");
    }

    #[test]
    fn step_4_5_and_4_6_combat_shoot_cover_flee_and_grenades() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let elite = w.spawn_ai_actor(2, TEAM_COVENANT, 2, [4.5, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        let grunt = w.spawn_ai_actor(3, TEAM_COVENANT, 3, [5.0, 1.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        let marine = w.spawn_ai_actor(0, TEAM_HUMAN, 0, [0.8, -1.0, 0.0], 0.0, 0, 0).unwrap();
        w.ai[elite].grenade_cd = 0;

        let mut shots = 0usize;
        let mut grenades = 0usize;
        for _ in 0..120 {
            let view = AiViewParams::from_player(&w);
            let st = w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
            shots += st.shots_fired;
            grenades += st.grenades_thrown;
            w.tick_controls(ControlValues::default(), &[]);
        }
        assert!(shots > 0, "Combat AI must fire weapons");
        assert!(grenades > 0, "Elite AI must throw grenades at mid-range");
        assert!(w.ai[marine].target_idx == elite as i16 || w.ai[marine].target_idx == grunt as i16 || w.ai[marine].alert_ticks > 0);

        // Low shield triggers Elite TakeCover
        w.bipeds[elite].health = 75.0;
        w.bipeds[elite].shield = 5.0;
        let view = AiViewParams::from_player(&w);
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert_eq!(w.ai[elite].behavior, AiBehavior::TakeCover);

        // Low health triggers Grunt Flee
        w.bipeds[grunt].health = 10.0;
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert_eq!(w.ai[grunt].behavior, AiBehavior::Flee);
    }

    #[test]
    fn elite_duck_and_cover_90pct_and_berserk_parity() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let ei = w.spawn_ai_actor(2, TEAM_COVENANT, 2, [12.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.ai[ei].alert_ticks = 300;
        let view = AiViewParams::from_player(&w);
        // Drop shield to 20% -> must enter TakeCover
        w.bipeds[ei].shield = w.bipeds[ei].max_shield * 0.20;
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert_eq!(w.ai[ei].behavior, AiBehavior::TakeCover);
        // Recharge to 82% (< 90% OpenCE shield_fraction_emerge_attack) -> must STAY in TakeCover & crouch once evade finishes
        w.ai[ei].evade_ticks = 0;
        w.bipeds[ei].shield = w.bipeds[ei].max_shield * 0.82;
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert_eq!(w.ai[ei].behavior, AiBehavior::TakeCover);
        assert!(w.bipeds[ei].crouching, "Elite must crouch while cowering in TakeCover");
        // Recharge to 92% (>= 90%) -> emerges to Attack!
        w.bipeds[ei].shield = w.bipeds[ei].max_shield * 0.92;
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert_eq!(w.ai[ei].behavior, AiBehavior::Attack);
        // Shield pop at close range (< 6.5 wu) triggers Berserk charge!
        w.bipeds[ei].pos = [4.0, 0.0, 0.0];
        w.bipeds[ei].apply_damage(100.0);
        assert!(w.bipeds[ei].shield_depleted_ticks >= 48, "Shield pop must trigger electric plasma arcs");
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert!(w.bipeds[ei].berserk, "Close-range shield pop must trigger OpenCE Elite Berserk");
    }

    #[test]
    fn grunt_elite_death_panic_and_close_elite_rally_parity() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let gr = w.spawn_ai_actor(3, TEAM_COVENANT, 3, [10.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        let el1 = w.spawn_ai_actor(2, TEAM_COVENANT, 2, [12.0, 1.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.ai[gr].alert_ticks = 300;
        // Kill leading Elite -> Grunt panics & flees!
        w.bipeds[el1].health = 0.0;
        w.bipeds[el1].death_ticks = 10;
        let view = AiViewParams::from_player(&w);
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert_eq!(w.ai[gr].behavior, AiBehavior::Flee, "Grunt must panic & flee when nearby Elite dies");
        // Spawn a fresh living Elite close by (< 6.5 wu) -> rallies Grunt back into combat!
        let el2 = w.spawn_ai_actor(2, TEAM_COVENANT, 2, [11.5, -1.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.ai[el2].behavior = AiBehavior::Attack;
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert_eq!(w.ai[gr].behavior, AiBehavior::Attack, "Close living Elite must rally non-blind-panicked Grunt");
    }

    #[test]
    fn jackal_gauntlet_shield_directional_block_and_flank_stagger_parity() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let jk = w.spawn_ai_actor(4, TEAM_COVENANT, 3, [6.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        assert!(w.bipeds[jk].max_shield >= 75.0, "Jackal must spawn with physical energy gauntlet shield");
        let hp0 = w.bipeds[jk].health;
        let sh0 = w.bipeds[jk].shield;
        // Frontal AR shot hits gauntlet shield -> 0 HP damage, small shield chip
        let mut cv = ControlValues::default();
        cv.fire = true;
        w.bipeds[w.player_index].pitch = -0.04;
        w.tick_controls(cv, &[]);
        assert_eq!(w.bipeds[jk].health, hp0, "Frontal bullet must not damage Jackal HP while gauntlet shield is up");
        assert!(w.bipeds[jk].shield < sh0, "Frontal shot must chip Jackal energy shield");
        // Flanking shot from behind deals full HP damage & staggers Jackal open!
        w.bipeds[jk].yaw = 0.0; // Facing away from player
        w.bipeds[w.player_index].fire_cooldown = 0;
        w.tick_controls(cv, &[]);
        assert!(w.bipeds[jk].health < hp0, "Flank shot must bypass Jackal shield and damage HP");
        assert!(w.bipeds[jk].flinch_ticks > 0, "Unshielded hit must stagger/flinch Jackal open");
    }

    #[test]
    fn needler_homing_and_7_needle_pink_supercombine_parity() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let ei = w.spawn_ai_actor(2, TEAM_COVENANT, 2, [9.0, 1.2, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.bipeds[w.player_index].weapons[0] = WeaponSlot {
            kind: WeaponKind::Needler,
            mag_ammo: 20,
            reserve_ammo: 80,
        };
        w.bipeds[w.player_index].active_weapon = 0;
        // Fire 8 needles slightly off-axis (yaw = 0 while Elite is at y=+1.2): homing steers needles into Elite & triggers Supercombine!
        let mut cv = ControlValues::default();
        cv.fire = true;
        for t in 0..85 {
            cv.fire = t < 40;
            w.tick_controls(cv, &[]);
        }
        assert!(w.bipeds[ei].health <= 0.0, "7+ homing Needler crystals must trigger lethal Pink Supercombine explosion");
    }

    #[test]
    fn sergeant_johnson_actor_kind_and_model_parity() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let ji = w.spawn_ai_actor(ai::ACTOR_JOHNSON, TEAM_HUMAN, 0, [3.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
        assert_eq!(w.bipeds[ji].model_id, pack_format::ModelId::SergeantJohnson as u8);
        assert!(w.bipeds[ji].max_health >= 160.0);
        assert!(!w.bipeds[ji].has_alien_blood());
    }

    #[test]
    fn a30_long_range_vision_non_foliage_los_and_magic_sight() {
        // Enemy Grunt 28 wu away (previously blind beyond 15 wu!) behind a foliage prop must spot & engage!
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let ei = w.spawn_ai_actor(3, TEAM_COVENANT, 3, [28.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        let col = CollisionWorld::EMPTY;
        let view = AiViewParams::from_player(&w);
        w.step_ai(col, &[], &[], view, false);
        assert!(w.ai[ei].seen_target, "a30 Grunt at 28 wu must see player past foliage props");
        assert_eq!(w.ai[ei].behavior, AiBehavior::Attack);

        // MagicSeePlayers: actor 52 wu away facing away immediately acquires & tracks player!
        let e2 = w.spawn_ai_actor(2, TEAM_COVENANT, 2, [52.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
        w.bipeds[e2].encounter_idx = 1;
        let cmd = hs_vm::HsAiCmd { enc_idx: 1, squad_idx: -1, biped_idx: -1, kind: hs_vm::HsAiCmdKind::MagicSeePlayers };
        w.apply_ai_commands(&[cmd], groups::AiGroups::default(), &[], &[]);
        w.step_ai(col, &[], &[], view, false);
        assert!(w.ai[e2].magic_sight_player_ticks > 1700);
        assert_eq!(w.ai[e2].target_idx, w.player_index as i16);
        assert!(w.ai[e2].seen_target, "MagicSeePlayers actor at 52 wu must see player in 360 deg");
    }

    #[test]
    fn step_4_7_scheduler_900_ticks_strict_invariants() {
        // 36 AI spread across <15m (20 actors), 15..40m (8 actors), and >40m (8 actors)
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        for i in 0..20usize {
            let x = 1.5 + (i % 5) as f32 * 0.5;
            let y = -2.0 + (i / 5) as f32 * 0.8;
            w.spawn_ai_actor(2, TEAM_COVENANT, 2, [x, y, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        }
        for i in 0..8usize {
            // 25..35 m = 8.2..11.5 wu (behind player so NOT in view -> 10 Hz tier)
            let x = -8.5 - (i as f32) * 0.35;
            w.spawn_ai_actor(3, TEAM_COVENANT, 3, [x, 0.0, 0.0], 0.0, 0, 0).unwrap();
        }
        for i in 0..8usize {
            // 50..70 m = 16.4..23.0 wu (beyond 40 m -> 2 Hz tier)
            let x = -18.0 - (i as f32) * 0.8;
            w.spawn_ai_actor(3, TEAM_COVENANT, 3, [x, 0.0, 0.0], 0.0, 0, 0).unwrap();
        }

        // Track consecutive ticks since last update for stable 10 Hz (period 3) and 2 Hz (period 15) actors
        let mut last_tick_updated: [Option<u32>; MAX_BIPEDS] = [None; MAX_BIPEDS];
        let mut prev_tier: [Option<AiTier>; MAX_BIPEDS] = [None; MAX_BIPEDS];
        let mut violations_30hz = 0usize;
        let mut violations_rate = 0usize;

        for t in 0..900u32 {
            w.tick_count = t;
            let view = AiViewParams::from_player(&w);
            let st = w.step_ai(CollisionWorld::EMPTY, &[], &[], view, true);
            if st.group_30hz_size > MAX_30HZ_AI {
                violations_30hz += 1;
            }
            for i in 1..MAX_BIPEDS {
                if !w.bipeds[i].active || !w.ai[i].enabled {
                    continue;
                }
                let tier = w.ai[i].tier;
                let ran = match tier {
                    AiTier::Hz30 => true,
                    AiTier::Hz10 => (t % 3) as u8 == w.ai[i].phase_10hz,
                    AiTier::Hz2 => (t % 15) as u8 == w.ai[i].phase_2hz,
                };
                if prev_tier[i] == Some(tier) && ran {
                    if let Some(lt) = last_tick_updated[i] {
                        let delta = t - lt;
                        match tier {
                            AiTier::Hz10 if delta != 3 => violations_rate += 1,
                            AiTier::Hz2 if delta != 15 => violations_rate += 1,
                            _ => {}
                        }
                    }
                }
                if prev_tier[i] != Some(tier) {
                    last_tick_updated[i] = if ran { Some(t) } else { None };
                    prev_tier[i] = Some(tier);
                } else if ran {
                    last_tick_updated[i] = Some(t);
                }
            }
        }
        assert_eq!(violations_30hz, 0, "30 Hz group exceeded 16 AI on some tick");
        assert_eq!(violations_rate, 0, "10 Hz or 2 Hz actor broke its update cadence");
    }

    #[test]
    fn step_4_9_large_fight_scene_is_bit_deterministic() {
        let run = || {
            let mut w = World::new([-55.43, 0.80, 0.0], 0.0);
            let n = w.spawn_a10_large_fight();
            assert!(n >= 17, "large fight must spawn >= 17 AI");
            let mut hashes = [0u64; 6];
            for t in 0..180usize {
                let view = AiViewParams::from_player(&w);
                let st = w.step_ai(CollisionWorld::EMPTY, &[], &[], view, true);
                assert!(st.group_30hz_size <= MAX_30HZ_AI);
                w.tick_controls(ControlValues::default(), &[]);
                if (t + 1) % 30 == 0 {
                    hashes[t / 30] = w.world_state_hash();
                }
            }
            hashes
        };
        assert_eq!(run(), run(), "large-fight scene must be bit-for-bit deterministic");
    }
}

#[cfg(test)]
mod phase5_script_tests {
    use super::*;
    use crate::script::volume_test_point;
    use pack_format::{PackBspSwitch, PackCameraPoint, PackScriptEntry, PackTriggerVolume, SCRIPT_ACT_GAME_WON};

    #[test]
    fn step_5_6_oriented_trigger_volume_test() {
        let vol = PackTriggerVolume {
            name: [0; 28],
            name_hash: 0,
            forward: [1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            pos: [-38.0, -16.0, 0.0],
            extents: [2.0, 2.0, 1.5],
        };
        assert!(volume_test_point(&vol, [-37.0, -15.0, 0.5]));
        assert!(!volume_test_point(&vol, [-39.0, -15.0, 0.5]));
        assert!(!volume_test_point(&vol, [-37.0, -13.5, 0.5]));
    }

    #[test]
    fn step_5_7_switch_bsp_prefetch_and_trigger() {
        let vol = PackTriggerVolume {
            name: [0; 28],
            name_hash: 1,
            forward: [1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            pos: [-38.0, -16.0, 0.0],
            extents: [2.0, 2.0, 1.5],
        };
        let sw = PackBspSwitch {
            trigger_index: 0,
            from_bsp: 0,
            to_bsp: 1,
            load_radius_wu_x10: 80, // 8.0 wu
            load_start_pos: [-44.0, -15.0, 0.0],
            switch_pos: [-37.0, -15.0, 0.0],
        };
        let mut w = World::new([-45.0, -15.0, 0.0], 0.0);
        // Near load_start_pos -> requests prefetch of BSP 1 before reaching trigger!
        let r1 = w.step_scripts(false, &[vol], &[], &[sw], &[], &[], &[], &[], &[]);
        assert_eq!(r1.prefetch_bsp, Some(1));
        assert_eq!(r1.switch_to_bsp, None);

        // Step inside bsp0,1 trigger -> fires switch_bsp(1)!
        w.bipeds[0].pos = [-37.0, -15.0, 0.2];
        let r2 = w.step_scripts(false, &[vol], &[], &[sw], &[], &[], &[], &[], &[]);
        assert_eq!(r2.switch_to_bsp, Some(1));
        w.script_vm.complete_bsp_switch(1);
        assert_eq!(w.script_vm.current_bsp, 1);
    }

    #[test]
    fn step_5_9_cutscene_skip_matches_natural_end_state() {
        let cam = PackCameraPoint { name_hash: 42, pos: [1.0, 2.0, 3.0], orient: [0.0, 0.0, 0.0], _pad: 0 };
        let end_pos = [-50.0, 2.0, 0.0];

        // Run A: let cutscene finish naturally (60 ticks)
        let mut wa = World::new([-55.0, 0.0, 0.0], 0.0);
        wa.script_vm.start_cutscene(&cam, 60, Some(end_pos));
        for _ in 0..60 {
            wa.step_scripts(false, &[], &[cam], &[], &[], &[], &[], &[], &[]);
        }

        // Run B: press Start on tick 5 to skip immediately
        let mut wb = World::new([-55.0, 0.0, 0.0], 0.0);
        wb.script_vm.start_cutscene(&cam, 60, Some(end_pos));
        for t in 0..6 {
            wb.step_scripts(t == 5, &[], &[cam], &[], &[], &[], &[], &[], &[]);
        }

        assert!(!wa.script_vm.cutscene.active);
        assert!(!wb.script_vm.cutscene.active);
        assert_eq!(wa.player().pos, end_pos);
        assert_eq!(wb.player().pos, wa.player().pos);
        assert_eq!(wa.world_state_hash(), wb.world_state_hash());
    }

    #[test]
    fn step_5_10_mission_win_and_reset() {
        let rule = PackScriptEntry {
            name_hash: 99,
            script_type: 0,
            bsp_index: 0,
            trigger_index: -1,
            action_kind: SCRIPT_ACT_GAME_WON,
            arg0: 0,
            arg1: 0,
            arg2: 0,
            _pad: [0; 2],
        };
        let mut w = World::new([0.0; 3], 0.0);
        let r = w.step_scripts(false, &[], &[], &[], &[rule], &[], &[], &[], &[]);
        assert!(r.mission_won);
        assert!(w.script_vm.mission_won);
        w.script_vm.reset();
        assert!(!w.script_vm.mission_won);
    }
}

#[cfg(test)]
mod playability_qa_tests {
    use super::*;

    #[test]
    fn qa_pistol_only_scope_and_auto_reload_and_respawn() {
        let mut w = World::new([1.0, 2.0, 0.0], 0.5);
        // On AR (weapon 0), scope_zoom does NOT enable scope
        let mut cv = ControlValues::default();
        cv.scope_zoom = true;
        w.tick_controls(cv, &[]);
        assert!(!w.player().scoped, "MA5B AR must not scope");

        // Switch to Pistol (weapon 1) -> scope_zoom enables 2x scope!
        let mut sw = ControlValues::default();
        sw.change_weapon = true;
        w.tick_controls(sw, &[]);
        w.tick_controls(cv, &[]);
        assert!(w.player().scoped, "M6D Pistol must enable 2x scope");

        // Empty mag + press fire -> auto-reload triggers!
        w.bipeds[0].weapons[1].mag_ammo = 0;
        let mut fire = ControlValues::default();
        fire.fire = true;
        w.tick_controls(fire, &[]);
        assert!(w.player().reload_timer > 0, "Firing empty mag must auto-reload");

        // Kill player -> OpenCE 92-tick orbiting death cam then auto-revert/respawn at spawn_pos!
        w.bipeds[0].pos = [9.0, 9.0, 0.0];
        w.bipeds[0].health = 0.0;
        w.bipeds[0].shield = 0.0;
        for _ in 0..50 {
            w.tick_controls(ControlValues::default(), &[]);
        }
        assert!(w.death_cam_ticks >= 50 && !w.pending_death_revert, "Must stay in 92-tick orbiting death cam");
        for _ in 0..45 {
            w.tick_controls(ControlValues::default(), &[]);
        }
        assert!(w.pending_death_revert, "Death cam must trigger checkpoint revert at tick 92");
        assert_eq!(w.player().health, 75.0);
        assert_eq!(w.player().shield, 75.0);
        assert_eq!(w.player().pos, [1.0, 2.0, 0.0]);
    }
}

#[cfg(test)]
mod phase6_vehicle_tests {
    use super::*;
    use crate::ai::{TEAM_COVENANT, TEAM_HUMAN};
    use crate::vehicle::{SeatRole, VehicleKind};

    #[test]
    fn step_6_3_to_6_5_warthog_drive_seats_chaingun_and_ai_gunner() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let vi = w.spawn_vehicle(VehicleKind::Warthog, [1.5, 0.0, 0.0], 0.0).unwrap();
        // Spawn an allied Marine nearby + a Covenant Elite ahead
        let mi = w.spawn_ai_actor(0, TEAM_HUMAN, 0, [1.5, 2.0, 0.0], 0.0, 0, 0).unwrap();
        let _ei = w.spawn_ai_actor(2, TEAM_COVENANT, 2, [8.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();

        // Press Reload/Use to enter Warthog Driver seat
        let mut enter = ControlValues::default();
        enter.reload = true;
        w.tick_controls(enter, &[]);
        assert_eq!(w.biped_vehicle(0), Some((vi, SeatRole::Driver)));
        // Step 6.13: Allied Marine automatically boarded the Gunner turret seat!
        assert_eq!(w.biped_vehicle(mi), Some((vi, SeatRole::Gunner)));

        // Drive forward for 30 ticks -> Warthog accelerates and AI Marine fires chaingun!
        let start_x = w.vehicles[vi].pos[0];
        let mut drive = ControlValues::default();
        drive.move_forward = 1.0;
        for _ in 0..30 {
            w.tick_controls(drive, &[]);
        }
        assert!(w.vehicles[vi].pos[0] > start_x + 1.5, "Warthog must drive forward smoothly");

        // Switch seats (Driver -> Passenger since Marine occupies Gunner, then exit!)
        let mut sw = ControlValues::default();
        sw.change_weapon = true;
        w.tick_controls(sw, &[]);
        assert_eq!(w.biped_vehicle(0), Some((vi, SeatRole::Passenger)));
        w.tick_controls(enter, &[]);
        assert_eq!(w.biped_vehicle(0), None, "Use button exits Warthog");
    }

    #[test]
    fn step_6_10_and_6_16_banshee_flight_and_dropship_unload() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let bi = w.spawn_vehicle(VehicleKind::Banshee, [1.0, 0.0, 0.0], 0.0).unwrap();
        let pi = w.spawn_vehicle(VehicleKind::Pelican, [0.0, 10.0, 5.0], 0.0).unwrap();
        w.vehicles[pi].has_waypoint = true;
        w.vehicles[pi].waypoint = [0.0, 10.0, 4.8]; // close to unload point

        let mut enter = ControlValues::default();
        enter.reload = true;
        w.tick_controls(enter, &[]);
        assert_eq!(w.biped_vehicle(0), Some((bi, SeatRole::Driver)));

        // Pitch up and fly forward + fire twin plasma cannons
        w.bipeds[0].pitch = 0.35;
        let mut fly = ControlValues::default();
        fly.move_forward = 1.0;
        fly.fire = true;
        // Retail Blam! Banshee spools up at `accel = 0.008 wu/tick^2` (no Halo-2 boost surge).
        for _ in 0..55 {
            w.tick_controls(fly, &[]);
        }
        assert!(w.vehicles[bi].pos[0] > 4.0 && w.vehicles[bi].pos[2] > 1.0, "Banshee must climb & fly");
        assert!(w.vehicles[pi].unloaded_troops, "Pelican dropship must unload troops at waypoint");
    }
}

#[cfg(test)]
mod phase10c_fp_weapon_tests {
    use super::*;
    use crate::fp_weapon::FpAnimState;

    #[test]
    fn phase_10c_opence_fp_state_machine_and_rng_invariance() {
        let mut w = World::new([0.0, 0.0, 0.5], 0.0);
        assert_eq!(w.fp_weapon.state, FpAnimState::Ready);
        assert_eq!(w.fp_weapon.state_duration, 29);

        let rng_before = w.rng_state;
        for _ in 0..35 {
            w.fp_weapon.step(WeaponKind::AssaultRifle, false);
        }
        assert_eq!(w.rng_state, rng_before, "FP weapon update must NEVER mutate global RNG seed!");
        assert_eq!(w.fp_weapon.state, FpAnimState::Idle);

        w.fp_weapon.on_weapon_swap(WeaponKind::AssaultRifle, WeaponKind::Pistol);
        assert_eq!(w.fp_weapon.state, FpAnimState::PutAway);
        assert_eq!(w.fp_weapon.visual_weapon, WeaponKind::AssaultRifle);
        for _ in 0..11 {
            w.fp_weapon.step(WeaponKind::Pistol, false);
        }
        assert_eq!(w.fp_weapon.state, FpAnimState::Ready);
        assert_eq!(w.fp_weapon.visual_weapon, WeaponKind::Pistol);
        assert_eq!(w.fp_weapon.state_duration, 35);

        w.fp_weapon.on_reload(WeaponKind::AssaultRifle, true);
        assert_eq!(w.fp_weapon.state, FpAnimState::ReloadEmpty);
        assert_eq!(w.fp_weapon.state_duration, 87);

        w.fp_weapon.set_unarmed(true, WeaponKind::AssaultRifle);
        assert_eq!(w.fp_weapon.state, FpAnimState::Unarmed);
    }
}

impl World {
    /// Phase 10D: Load retail `props.hpak` gameplay globals, starting profile, machines/doors, and pickups.
    pub fn load_props_pack(&mut self, bytes: &[u8], apply_unarmed_profile: bool) -> (usize, usize) {
        use pack_format::prop_pack::*;
        let Some(hdr) = parse_prop_header(bytes) else {
            return (0, 0);
        };
        self.gameplay = hdr.gameplay;
        self.starting_profile = hdr.starting_profile;
        self.pickup_model_idx = hdr.pickup_model_idx;
        self.sniper_model_idx = u16::MAX;
        self.needler_model_idx = u16::MAX;
        self.rocket_model_idx = u16::MAX;
        self.overshield_model_idx = hdr.pickup_model_idx[5];
        self.plasma_grenade_model_idx = u16::MAX;
        for pl in prop_placements(bytes, hdr) {
            if pl.kind == PROP_KIND_WEAPON && pl.model_index != u16::MAX {
                if pl.subtype == WEAP_SUB_SNIPER && self.sniper_model_idx == u16::MAX {
                    self.sniper_model_idx = pl.model_index;
                } else if pl.subtype == WEAP_SUB_NEEDLER && self.needler_model_idx == u16::MAX {
                    self.needler_model_idx = pl.model_index;
                } else if pl.subtype == WEAP_SUB_ROCKET && self.rocket_model_idx == u16::MAX {
                    self.rocket_model_idx = pl.model_index;
                } else if pl.subtype == WEAP_SUB_SHOTGUN && self.shotgun_model_idx == u16::MAX {
                    self.shotgun_model_idx = pl.model_index;
                }
            } else if pl.kind == PROP_KIND_EQUIPMENT
                && pl.subtype == EQIP_SUB_OVERSHIELD
                && pl.model_index != u16::MAX
            {
                self.overshield_model_idx = pl.model_index;
            } else if pl.kind == PROP_KIND_EQUIPMENT
                && pl.subtype == EQIP_SUB_ACTIVE_CAMO
                && pl.model_index != u16::MAX
            {
                self.active_camo_model_idx = pl.model_index;
            } else if pl.kind == PROP_KIND_EQUIPMENT
                && (pl.subtype == EQIP_SUB_PLASMA_GRENADE
                    || (pl.subtype == EQIP_SUB_FRAG_GRENADE && pl.model_index != hdr.pickup_model_idx[6]))
                && pl.model_index != u16::MAX
                && self.plasma_grenade_model_idx == u16::MAX
            {
                self.plasma_grenade_model_idx = pl.model_index;
            }
        }
        self.machines = [props::SimMachine::EMPTY; props::MAX_MACHINES];
        self.pickups = [props::SimPickup::EMPTY; props::MAX_PICKUPS];
        self.pickup_hud = props::PickupHudState::EMPTY;

        {
            let pi = self.player_index;
            let p = &mut self.bipeds[pi];
            let mh = self.gameplay.max_health.max(10.0) * hdr.starting_profile.health_mod.max(0.5);
            let ms = self.gameplay.max_shield.max(10.0) * hdr.starting_profile.shield_mod.max(0.5);
            p.max_health = mh;
            p.health = mh;
            p.max_shield = ms;
            p.shield = ms;

            if hdr.starting_profile.primary_weapon != 0xFF {
                let wk1 = weapon_kind_from_sub(hdr.starting_profile.primary_weapon);
                p.weapons[0] = WeaponSlot {
                    kind: wk1,
                    mag_ammo: hdr.starting_profile.primary_mag,
                    reserve_ammo: hdr.starting_profile.primary_reserve,
                };
                if hdr.starting_profile.secondary_weapon != 0xFF {
                    let wk2 = weapon_kind_from_sub(hdr.starting_profile.secondary_weapon);
                    p.weapons[1] = WeaponSlot {
                        kind: wk2,
                        mag_ammo: hdr.starting_profile.secondary_mag,
                        reserve_ammo: hdr.starting_profile.secondary_reserve,
                    };
                }
                p.active_weapon = 0;
                if hdr.starting_profile.frag_grenades > 0 {
                    p.grenades = hdr.starting_profile.frag_grenades;
                }
                self.fp_weapon = fp_weapon::FpWeaponController::new(wk1);
            } else if apply_unarmed_profile {
                // Retail Halo CE `a10` Cryo Bay tutorial: 0 weapons, 0 ammo, 0 grenades until Bridge Pistol handoff!
                p.weapons[0].mag_ammo = 0;
                p.weapons[0].reserve_ammo = 0;
                p.weapons[1].mag_ammo = 0;
                p.weapons[1].reserve_ammo = 0;
                p.grenades = 0;
                self.fp_weapon.set_unarmed(true, WeaponKind::AssaultRifle);
            }
        }

        let placements = prop_placements(bytes, hdr);
        let mut m_cnt = 0usize;
        let mut p_cnt = 0usize;

        for (idx, pl) in placements.iter().enumerate() {
            if (pl.flags & PROP_FLAG_NOT_PLACED_AUTO) != 0 {
                continue;
            }
            if pl.kind == PROP_KIND_MACHINE && m_cnt < props::MAX_MACHINES {
                let starts_open = (pl.flags & PROP_FLAG_STARTS_OPEN) != 0;
                self.machines[m_cnt] = props::SimMachine {
                    active: true,
                    placement_idx: idx as u16,
                    model_index: pl.model_index,
                    name_index: pl.name_index,
                    bsp_mask: pl.bsp_mask,
                    subtype: pl.subtype,
                    flags: pl.flags,
                    pos: pl.pos,
                    rot: pl.rot,
                    radius: pl.radius.max(0.5),
                    open_pos: if starts_open { 1.0 } else { 0.0 },
                    target_pos: if starts_open { 1.0 } else { 0.0 },
                    power: if (pl.flags & PROP_FLAG_LOCKED_CLOSED) != 0 { 0.0 } else { 1.0 },
                    transition_ticks: pl.transition_ticks.max(12),
                    open_hold_ticks: pl.open_hold_ticks.max(45),
                    hold_timer: 0,
                    power_group: pl.power_group,
                    pos_group: pl.pos_group,
                    auto_operate: true,
                };
                m_cnt += 1;
            } else if (pl.kind == PROP_KIND_WEAPON || pl.kind == PROP_KIND_EQUIPMENT)
                && p_cnt < props::MAX_PICKUPS
            {
                let is_weapon = pl.kind == PROP_KIND_WEAPON;
                let (loaded, reserve) = props::initial_quantity(&self.gameplay, is_weapon, pl.subtype);
                self.pickups[p_cnt] = props::SimPickup {
                    active: true,
                    is_weapon,
                    subtype: pl.subtype,
                    model_index: pl.model_index,
                    bsp_mask: pl.bsp_mask,
                    pos: pl.pos,
                    spawn_pos: pl.pos,
                    yaw: pl.rot[0],
                    ammo_loaded: loaded,
                    ammo_reserve: reserve,
                    is_dynamic_drop: false,
                    respawn_ticks: 0,
                    grounded: false,
                };
                p_cnt += 1;
            }
        }
        // Ensure a clearly accessible center-map Overshield also spawns on Battle Creek & Blood Gulch
        // alongside the classic retail cave/ridge Overshield (grounded cleanly onto the BSP floor!).
        if self.overshield_model_idx != u16::MAX && p_cnt < props::MAX_PICKUPS {
            let extra_os = if self.script_vm.mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
                Some([14.40f32, 13.70, 0.35])
            } else if self.script_vm.mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
                Some([68.40f32, -118.20, 2.20])
            } else {
                None
            };
            if let Some(pos) = extra_os {
                let already_near = self.pickups[..p_cnt].iter().any(|pk| {
                    pk.active && !pk.is_weapon && pk.subtype == EQIP_SUB_OVERSHIELD
                        && (pk.pos[0] - pos[0]).abs() < 3.0 && (pk.pos[1] - pos[1]).abs() < 3.0
                });
                if !already_near {
                    self.pickups[p_cnt] = props::SimPickup {
                        active: true,
                        is_weapon: false,
                        subtype: EQIP_SUB_OVERSHIELD,
                        model_index: self.overshield_model_idx,
                        bsp_mask: 0xFFFF,
                        pos,
                        spawn_pos: pos,
                        yaw: 0.0,
                        ammo_loaded: 0,
                        ammo_reserve: 0,
                        is_dynamic_drop: false,
                        respawn_ticks: 0,
                        grounded: false,
                    };
                    p_cnt += 1;
                }
            }
        }
        (m_cnt, p_cnt)
    }

    /// HaloScript / engine binding: `device_set_position`.
    pub fn device_set_position(&mut self, name_index: i16, target: f32) {
        let t = target.clamp(0.0, 1.0);
        for m in &mut self.machines {
            if m.active && m.name_index == name_index {
                m.target_pos = t;
                if t > 0.5 {
                    m.flags &= !pack_format::prop_pack::PROP_FLAG_LOCKED_CLOSED;
                    m.power = 1.0;
                }
            }
        }
    }

    /// HaloScript / engine binding: `device_get_position`.
    pub fn device_get_position(&self, name_index: i16) -> f32 {
        for m in &self.machines {
            if m.active && m.name_index == name_index {
                return m.open_pos;
            }
        }
        0.0
    }

    /// HaloScript / engine binding: `device_set_power`.
    pub fn device_set_power(&mut self, name_index: i16, power: f32) {
        let pw = power.clamp(0.0, 1.0);
        for m in &mut self.machines {
            if m.active && m.name_index == name_index {
                m.power = pw;
                if pw > 0.01 {
                    m.flags &= !pack_format::prop_pack::PROP_FLAG_LOCKED_CLOSED;
                }
            }
        }
    }

    fn step_machines(&mut self) {
        use pack_format::prop_pack::{MACH_SUB_DOOR_AUTO, MACH_SUB_SHIELD_PAD};
        let bsp_bit = 1u16 << (self.script_vm.current_bsp.min(15) as u16);
        let ppos = self.bipeds[self.player_index].pos;
        let player_alive = self.bipeds[self.player_index].health > 0.0;
        let mut on_shield_pad = false;

        for m in &mut self.machines {
            if !m.active || (m.bsp_mask & bsp_bit) == 0 {
                continue;
            }
            if m.subtype == MACH_SUB_SHIELD_PAD && m.power > 0.05 && player_alive {
                let dx = ppos[0] - m.pos[0];
                let dy = ppos[1] - m.pos[1];
                let dz = ppos[2] - m.pos[2];
                if dx * dx + dy * dy <= 2.25 && dz.abs() < 2.0 {
                    on_shield_pad = true;
                }
            }
            if m.subtype == MACH_SUB_DOOR_AUTO && m.auto_operate && !m.is_locked() {
                let trig_r = (m.radius + 1.85).clamp(2.2, 4.2);
                let mut near = false;
                if player_alive {
                    let dx = ppos[0] - m.pos[0];
                    let dy = ppos[1] - m.pos[1];
                    let dz = ppos[2] - m.pos[2];
                    if dx * dx + dy * dy <= trig_r * trig_r && dz.abs() < 2.2 {
                        near = true;
                    }
                }
                if !near {
                    let ai_r2 = (trig_r * 0.9) * (trig_r * 0.9);
                    for bi in 0..MAX_BIPEDS {
                        if bi == self.player_index { continue; }
                        let b = &self.bipeds[bi];
                        if !b.active || b.health <= 0.0 { continue; }
                        let dx = b.pos[0] - m.pos[0];
                        let dy = b.pos[1] - m.pos[1];
                        let dz = b.pos[2] - m.pos[2];
                        if dx * dx + dy * dy <= ai_r2 && dz.abs() < 2.2 {
                            near = true;
                            break;
                        }
                    }
                }
                if near {
                    m.target_pos = 1.0;
                    m.hold_timer = m.open_hold_ticks;
                } else if m.hold_timer > 0 {
                    m.hold_timer -= 1;
                } else if !m.starts_open() {
                    m.target_pos = 0.0;
                }
            }
            let rate = 1.0 / (m.transition_ticks as f32).max(12.0);
            if m.open_pos < m.target_pos {
                m.open_pos = (m.open_pos + rate).min(m.target_pos);
            } else if m.open_pos > m.target_pos {
                m.open_pos = (m.open_pos - rate).max(m.target_pos);
            }
        }
        if on_shield_pad {
            let p = &mut self.bipeds[self.player_index];
            p.max_shield = self.gameplay.max_shield.max(75.0);
            p.shield = (p.shield + 2.5).min(p.max_shield);
            p.shield_delay_ticks = 0;
        }
        self.refresh_spatial_masks();
    }

    /// Rebuild 32-byte `blocking_door_mask` + 16-bit `active_veh_mask` once per tick so 75+ projectile
    /// and AI LOS raycasts never thrash PSP's 16 KB L1 D-cache scanning 256 inactive/open `SimMachine` slots!
    #[inline]
    pub fn refresh_spatial_masks(&mut self) {
        let cur_bsp = self.script_vm.current_bsp.min(15);
        let bsp_bit = 1u16 << (cur_bsp as u16);
        let mut dmask = [0u64; 4];
        for (mi, m) in self.machines.iter().enumerate() {
            if m.is_blocking() && (m.bsp_mask & bsp_bit) != 0 {
                dmask[mi >> 6] |= 1u64 << (mi & 63);
            }
        }
        let mut vmask = 0u16;
        for (vi, v) in self.vehicles.iter().enumerate() {
            if v.active {
                vmask |= 1u16 << vi;
            }
        }
        self.blocking_door_mask = dmask;
        self.active_veh_mask = vmask;
        self.blocking_door_bsp = cur_bsp;
        self.blocking_door_tick = self.tick_count;
    }

    #[inline]
    fn door_obb(&self, m: &props::SimMachine, prop_bytes: &[u8]) -> ([f32; 3], [f32; 3]) {
        use pack_format::prop_pack::{parse_prop_header, prop_models};
        if !prop_bytes.is_empty() && m.model_index != u16::MAX {
            if let Some(hdr) = parse_prop_header(prop_bytes) {
                if let Some(pm) = prop_models(prop_bytes, hdr).get(m.model_index as usize) {
                    return (
                        pm.center,
                        [pm.scale[0].max(0.10), pm.scale[1].max(0.10), pm.scale[2].max(0.35)],
                    );
                }
            }
        }
        ([0.0, 0.0, 0.60], [0.14, (m.radius * 0.72).clamp(0.45, 1.35), 0.65])
    }

    /// Combined world raycast across BSP + cooked static props/trees + active vehicles + closed doors.
    pub fn raycast_all(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_t: f32,
        col: CollisionWorld<'_>,
    ) -> Option<RayHit> {
        self.raycast_all_ignoring_vehicle(origin, dir, max_t, col, None)
    }

    /// Combined world raycast ignoring one optional vehicle slot (so riders/gunners don't shoot their own hull).
    pub fn raycast_all_ignoring_vehicle(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_t: f32,
        col: CollisionWorld<'_>,
        ignore_veh: Option<usize>,
    ) -> Option<RayHit> {
        let mut best_hit = raycast_world(origin, dir, max_t, col);
        let mut best_t = best_hit.map_or(max_t, |h| h.t);
        let bsp_bit = 1u16 << (self.script_vm.current_bsp.min(15) as u16);

        let end_x = origin[0] + dir[0] * best_t;
        let end_y = origin[1] + dir[1] * best_t;
        let rx_lo = origin[0].min(end_x);
        let rx_hi = origin[0].max(end_x);
        let ry_lo = origin[1].min(end_y);
        let ry_hi = origin[1].max(end_y);

        let masks_valid = self.blocking_door_tick == self.tick_count
            && self.blocking_door_bsp == self.script_vm.current_bsp.min(15);
        if masks_valid {
            for wi in 0..4 {
                let mut w = self.blocking_door_mask[wi];
                while w != 0 {
                    let bit = w.trailing_zeros() as usize;
                    w &= w - 1;
                    let m = &self.machines[(wi << 6) + bit];
                    let qr = m.radius + 1.8;
                    if m.pos[0] + qr < rx_lo || m.pos[0] - qr > rx_hi || m.pos[1] + qr < ry_lo || m.pos[1] - qr > ry_hi {
                        continue;
                    }
                    let (ctr, half) = self.door_obb(m, col.prop_bytes);
                    if let Some(h) = raycast_obb(origin, dir, best_t, m.pos, m.rot[0], ctr, half) {
                        best_t = h.t;
                        best_hit = Some(h);
                    }
                }
            }
            let mut vm = self.active_veh_mask;
            while vm != 0 {
                let vi = vm.trailing_zeros() as usize;
                vm &= vm - 1;
                if ignore_veh == Some(vi) {
                    continue;
                }
                let v = &self.vehicles[vi];
                const V_QR: f32 = 3.2;
                if v.pos[0] + V_QR < rx_lo || v.pos[0] - V_QR > rx_hi || v.pos[1] + V_QR < ry_lo || v.pos[1] - V_QR > ry_hi {
                    continue;
                }
                let (ctr, half) = v.collider_box();
                if let Some(h) = raycast_obb(origin, dir, best_t, v.pos, v.yaw, ctr, half) {
                    best_t = h.t;
                    best_hit = Some(h);
                }
            }
            return best_hit;
        }
        for m in &self.machines {
            if !m.is_blocking() || (m.bsp_mask & bsp_bit) == 0 {
                continue;
            }
            let qr = m.radius + 1.8;
            if m.pos[0] + qr < rx_lo || m.pos[0] - qr > rx_hi || m.pos[1] + qr < ry_lo || m.pos[1] - qr > ry_hi {
                continue;
            }
            let (ctr, half) = self.door_obb(m, col.prop_bytes);
            if let Some(h) = raycast_obb(origin, dir, best_t, m.pos, m.rot[0], ctr, half) {
                best_t = h.t;
                best_hit = Some(h);
            }
        }
        for (vi, v) in self.vehicles.iter().enumerate() {
            if !v.active || ignore_veh == Some(vi) {
                continue;
            }
            const V_QR: f32 = 3.2;
            if v.pos[0] + V_QR < rx_lo || v.pos[0] - V_QR > rx_hi || v.pos[1] + V_QR < ry_lo || v.pos[1] - V_QR > ry_hi {
                continue;
            }
            let (ctr, half) = v.collider_box();
            if let Some(h) = raycast_obb(origin, dir, best_t, v.pos, v.yaw, ctr, half) {
                best_t = h.t;
                best_hit = Some(h);
            }
        }
        best_hit
    }

    /// Raycast strictly against active vehicle OBBs (returning the closest hit vehicle index + `RayHit`).
    pub fn raycast_vehicle(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_t: f32,
        ignore_veh: Option<usize>,
    ) -> Option<(usize, RayHit)> {
        let mut best: Option<(usize, RayHit)> = None;
        let mut best_t = max_t;
        for (vi, v) in self.vehicles.iter().enumerate() {
            if !v.active || ignore_veh == Some(vi) {
                continue;
            }
            let (ctr, half) = v.collider_box();
            if let Some(h) = raycast_obb(origin, dir, best_t, v.pos, v.yaw, ctr, half) {
                best_t = h.t;
                best = Some((vi, h));
            }
        }
        best
    }

    /// Fast early-out cover/LOS occlusion across BSP buildings + solid rocks/trees + closed doors + vehicles.
    pub fn raycast_all_blocked(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_t: f32,
        col: CollisionWorld<'_>,
    ) -> bool {
        self.raycast_all_blocked_ignoring_vehicle(origin, dir, max_t, col, None)
    }

    pub fn raycast_all_blocked_ignoring_vehicle(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_t: f32,
        col: CollisionWorld<'_>,
        ignore_veh: Option<usize>,
    ) -> bool {
        if collision::raycast_blocked_world(origin, dir, max_t, col) {
            return true;
        }
        let bsp_bit = 1u16 << (self.script_vm.current_bsp.min(15) as u16);
        let end_x = origin[0] + dir[0] * max_t;
        let end_y = origin[1] + dir[1] * max_t;
        let rx_lo = origin[0].min(end_x);
        let rx_hi = origin[0].max(end_x);
        let ry_lo = origin[1].min(end_y);
        let ry_hi = origin[1].max(end_y);
        let masks_valid = self.blocking_door_tick == self.tick_count
            && self.blocking_door_bsp == self.script_vm.current_bsp.min(15);
        if masks_valid {
            for wi in 0..4 {
                let mut w = self.blocking_door_mask[wi];
                while w != 0 {
                    let bit = w.trailing_zeros() as usize;
                    w &= w - 1;
                    let m = &self.machines[(wi << 6) + bit];
                    let qr = m.radius + 1.8;
                    if m.pos[0] + qr < rx_lo || m.pos[0] - qr > rx_hi || m.pos[1] + qr < ry_lo || m.pos[1] - qr > ry_hi {
                        continue;
                    }
                    let (ctr, half) = self.door_obb(m, col.prop_bytes);
                    if raycast_obb(origin, dir, max_t, m.pos, m.rot[0], ctr, half).is_some() {
                        return true;
                    }
                }
            }
            let mut vm = self.active_veh_mask;
            while vm != 0 {
                let vi = vm.trailing_zeros() as usize;
                vm &= vm - 1;
                if ignore_veh == Some(vi) {
                    continue;
                }
                let v = &self.vehicles[vi];
                const V_QR: f32 = 3.2;
                if v.pos[0] + V_QR < rx_lo || v.pos[0] - V_QR > rx_hi || v.pos[1] + V_QR < ry_lo || v.pos[1] - V_QR > ry_hi {
                    continue;
                }
                let (ctr, half) = v.collider_box();
                if raycast_obb(origin, dir, max_t, v.pos, v.yaw, ctr, half).is_some() {
                    return true;
                }
            }
            return false;
        }
        for m in &self.machines {
            if !m.is_blocking() || (m.bsp_mask & bsp_bit) == 0 {
                continue;
            }
            let qr = m.radius + 1.8;
            if m.pos[0] + qr < rx_lo || m.pos[0] - qr > rx_hi || m.pos[1] + qr < ry_lo || m.pos[1] - qr > ry_hi {
                continue;
            }
            let (ctr, half) = self.door_obb(m, col.prop_bytes);
            if raycast_obb(origin, dir, max_t, m.pos, m.rot[0], ctr, half).is_some() {
                return true;
            }
        }
        for (vi, v) in self.vehicles.iter().enumerate() {
            if !v.active || ignore_veh == Some(vi) {
                continue;
            }
            const V_QR: f32 = 3.2;
            if v.pos[0] + V_QR < rx_lo || v.pos[0] - V_QR > rx_hi || v.pos[1] + V_QR < ry_lo || v.pos[1] - V_QR > ry_hi {
                continue;
            }
            let (ctr, half) = v.collider_box();
            if raycast_obb(origin, dir, max_t, v.pos, v.yaw, ctr, half).is_some() {
                return true;
            }
        }
        false
    }

    /// Compute a projectile muzzle spawn position offset from `origin` along `dir` while verifying
    /// no building wall, rock, tree trunk, door, or vehicle lies between `origin` and the muzzle
    /// (prevents point-blank shots from teleporting through thin walls or cover!).
    pub fn safe_muzzle_pos(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        offset: f32,
        z_drop: f32,
        col: CollisionWorld<'_>,
    ) -> Result<[f32; 3], RayHit> {
        let len = sqrtf_approx(dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).max(1e-5);
        let ndir = [dir[0] / len, dir[1] / len, dir[2] / len];
        let target = [
            origin[0] + ndir[0] * offset,
            origin[1] + ndir[1] * offset,
            origin[2] + ndir[2] * offset - z_drop,
        ];
        // Raycast along the exact `origin -> target` segment (including `z_drop`) so aiming steeply
        // down at feet or stairs can NEVER spawn a rocket/projectile underneath the floor mesh!
        let dx = target[0] - origin[0];
        let dy = target[1] - origin[1];
        let dz = target[2] - origin[2];
        let dlen = sqrtf_approx(dx * dx + dy * dy + dz * dz).max(1e-5);
        let seg_dir = [dx / dlen, dy / dlen, dz / dlen];
        if let Some(hit) = self.raycast_all(origin, seg_dir, dlen + 0.04, col) {
            return Err(hit);
        }
        Ok(target)
    }

    fn resolve_door_collisions(&mut self, col: CollisionWorld<'_>) {
        let cur_bsp = self.script_vm.current_bsp.min(15);
        let bsp_bit = 1u16 << (cur_bsp as u16);
        let masks_valid = self.blocking_door_tick == self.tick_count && self.blocking_door_bsp == cur_bsp;
        let dmask = if masks_valid {
            self.blocking_door_mask
        } else {
            let mut dm = [0u64; 4];
            for (mi, m) in self.machines.iter().enumerate() {
                if m.is_blocking() && (m.bsp_mask & bsp_bit) != 0 {
                    dm[mi >> 6] |= 1u64 << (mi & 63);
                }
            }
            dm
        };
        if (dmask[0] | dmask[1] | dmask[2] | dmask[3]) == 0 {
            return;
        }
        let pr = self.gameplay.collision_radius.max(0.22);

        for bi in 0..MAX_BIPEDS {
            if !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
                continue;
            }
            let pre_d = self.bipeds[bi].pos;
            let mut pos = pre_d;
            let mut vel = self.bipeds[bi].vel;
            let mut on_ground = self.bipeds[bi].on_ground;
            let h = if self.bipeds[bi].crouching { 0.45 } else { 0.70 };

            for wi in 0..4 {
                let mut w = dmask[wi];
                while w != 0 {
                    let bit = w.trailing_zeros() as usize;
                    w &= w - 1;
                    let m = &self.machines[(wi << 6) + bit];
                    let dx = pos[0] - m.pos[0];
                    let dy = pos[1] - m.pos[1];
                    let dz = pos[2] - m.pos[2];
                    let br = m.radius + pr + 1.0;
                    if dx * dx + dy * dy + dz * dz > br * br {
                        continue;
                    }
                    let (ctr, half) = self.door_obb(m, col.prop_bytes);
                    resolve_capsule_vs_obb(&mut pos, &mut vel, pr, h, &mut on_ground, m.pos, m.rot[0], ctr, half);
                }
            }
            if pos != pre_d && !col.tris.is_empty() && check_wall_segment(pre_d, pos, col.without_props()).is_some() {
                pos[0] = pre_d[0];
                pos[1] = pre_d[1];
                vel[0] = 0.0;
                vel[1] = 0.0;
            }
            self.bipeds[bi].pos = pos;
            self.bipeds[bi].vel = vel;
            self.bipeds[bi].on_ground = on_ground;
        }
    }

    fn resolve_vehicle_collisions(&mut self) {
        let mut vmask = 0u16;
        for (vi, v) in self.vehicles.iter().enumerate() {
            if v.active {
                vmask |= 1u16 << vi;
            }
        }
        if vmask == 0 {
            return;
        }
        let pr = self.gameplay.collision_radius.max(0.22);

        for bi in 0..MAX_BIPEDS {
            if !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
                continue;
            }
            let mut pos = self.bipeds[bi].pos;
            let mut vel = self.bipeds[bi].vel;
            let mut on_ground = self.bipeds[bi].on_ground;
            let h = if self.bipeds[bi].crouching { 0.45 } else { 0.70 };

            let mut vm = vmask;
            while vm != 0 {
                let vi = vm.trailing_zeros() as usize;
                vm &= vm - 1;
                let v = &self.vehicles[vi];
                let (ctr, half) = v.collider_box();
                let br = half[0] + half[1] + half[2] + pr + 1.0;
                let dx = pos[0] - v.pos[0];
                let dy = pos[1] - v.pos[1];
                let dz = pos[2] - v.pos[2];
                if dx * dx + dy * dy + dz * dz > br * br {
                    continue;
                }
                resolve_capsule_vs_obb(&mut pos, &mut vel, pr, h, &mut on_ground, v.pos, v.yaw, ctr, half);
            }
            self.bipeds[bi].pos = pos;
            self.bipeds[bi].vel = vel;
            self.bipeds[bi].on_ground = on_ground;
        }

        // Ground vehicle vs other active vehicles (e.g. Warthog colliding with Spirit Dropship)
        for i in 0..vehicle::MAX_VEHICLES {
            if !self.vehicles[i].active || self.vehicles[i].kind != vehicle::VehicleKind::Warthog {
                continue;
            }
            let mut vpos = self.vehicles[i].pos;
            let mut vvel = self.vehicles[i].vel;
            let mut vog = self.vehicles[i].on_ground;
            for j in 0..vehicle::MAX_VEHICLES {
                if i == j || !self.vehicles[j].active {
                    continue;
                }
                let other = &self.vehicles[j];
                let (ctr, half) = other.collider_box();
                let br = half[0] + half[1] + 2.0;
                let dx = vpos[0] - other.pos[0];
                let dy = vpos[1] - other.pos[1];
                let dz = vpos[2] - other.pos[2];
                if dx * dx + dy * dy + dz * dz > br * br {
                    continue;
                }
                let before_x = vpos[0];
                let before_y = vpos[1];
                resolve_capsule_vs_obb(&mut vpos, &mut vvel, 0.85, 1.0, &mut vog, other.pos, other.yaw, ctr, half);
                if (vpos[0] - before_x).abs() > 1e-4 || (vpos[1] - before_y).abs() > 1e-4 {
                    self.vehicles[i].at_rest = false;
                    self.vehicles[j].at_rest = false;
                }
            }
            self.vehicles[i].pos = vpos;
            self.vehicles[i].vel = vvel;
        }
    }


    /// Phase 10E: Load compiled retail HaloScript bytecode (`packs/<map>/scripts.hpak`) into `hs_vm`.
    pub fn load_script_pack(&mut self, bytes: &[u8]) -> bool {
        let in_veh = self.biped_vehicle(self.player_index).is_some();
        let p = &self.bipeds[self.player_index];
        let view = hs_vm::HsWorldView {
            player_pos: p.pos,
            player_yaw: p.yaw,
            player_pitch: p.pitch,
            player_health: p.health,
            player_max_health: p.max_health,
            player_shield: p.shield,
            player_max_shield: p.max_shield,
            player_grenades: p.grenades,
            player_in_vehicle: in_veh,
            current_bsp: self.script_vm.current_bsp,
            difficulty: self.difficulty as u8,
            game_ticks: self.tick_count,
            spawn_pos: self.spawn_pos,
            spawn_facing: self.spawn_facing,
            machines: &self.machines,
            bipeds: &self.bipeds,
            groups: groups::AiGroups::default(),
            original_counts: &self.script_vm.original_counts,
            object_names: &[],
            prop_placements: &[],
            prop_bytes: &[],
            script_audio: &[],
        };
        self.hs_vm.load_pack(bytes, &view)
    }

    /// Phase 10E: Advance the retail HaloScript bytecode VM by one 30 Hz tick and apply all
    /// emitted world actions (`ai_place`, `device_*`, `switch_bsp`, `effect_new`, cutscenes, saves).
    pub fn step_hs_vm(
        &mut self,
        script_bytes: &[u8],
        encounters: &[pack_format::PackEncounter],
        squads: &[pack_format::PackSquad],
        spawns: &[pack_format::PackSpawnPoint],
        fps: &[pack_format::PackFiringPos],
        max_bsp_count: u16,
        skip_cutscene_pressed: bool,
    ) -> hs_vm::HsStepActions {
        self.step_hs_vm_with_assets(
            script_bytes,
            encounters,
            squads,
            spawns,
            fps,
            &[],
            &[],
            &[],
            max_bsp_count,
            skip_cutscene_pressed,
        )
    }

    pub fn step_hs_vm_with_assets(
        &mut self,
        script_bytes: &[u8],
        encounters: &[pack_format::PackEncounter],
        squads: &[pack_format::PackSquad],
        spawns: &[pack_format::PackSpawnPoint],
        fps: &[pack_format::PackFiringPos],
        object_names: &[pack_format::prop_pack::PackObjectName],
        prop_placements: &[pack_format::prop_pack::PackPropPlacement],
        script_audio: &[pack_format::ScriptAudioEntry],
        max_bsp_count: u16,
        skip_cutscene_pressed: bool,
    ) -> hs_vm::HsStepActions {
        self.step_hs_vm_with_motion(
            script_bytes, encounters, squads, spawns, fps, object_names, prop_placements,
            &[], script_audio, max_bsp_count, skip_cutscene_pressed,
        )
    }

    pub fn step_hs_vm_with_motion(
        &mut self,
        script_bytes: &[u8],
        encounters: &[pack_format::PackEncounter],
        squads: &[pack_format::PackSquad],
        spawns: &[pack_format::PackSpawnPoint],
        fps: &[pack_format::PackFiringPos],
        object_names: &[pack_format::prop_pack::PackObjectName],
        prop_placements: &[pack_format::prop_pack::PackPropPlacement],
        prop_bytes: &[u8],
        script_audio: &[pack_format::ScriptAudioEntry],
        max_bsp_count: u16,
        skip_cutscene_pressed: bool,
    ) -> hs_vm::HsStepActions {
        if !self.hs_vm.loaded || script_bytes.is_empty() {
            return hs_vm::HsStepActions::default();
        }
        if skip_cutscene_pressed {
            // b30 (The Silent Cartographer) spawns Master Chief inside Echo 419 over open ocean;
            // skipping the insertion cutscene must land Chief safely on dry beach LZ sand (never in water/void)!
            let safe_spawn = if self.script_vm.mission_id == 3 {
                [-59.5f32, 35.4f32, 2.2f32]
            } else {
                self.spawn_pos
            };
            let safe_facing = if self.script_vm.mission_id == 3 {
                0.75f32
            } else {
                self.spawn_facing
            };
            if let Some((rpos, ryaw)) = self.hs_vm.skip_cinematic(safe_spawn, safe_facing) {
                let pi = self.player_index;
                let land_p = rpos.unwrap_or_else(|| {
                    if self.script_vm.mission_id == 3 { safe_spawn } else { self.bipeds[pi].pos }
                });
                self.bipeds[pi].pos = land_p;
                self.bipeds[pi].vel = [0.0; 3];
                self.bipeds[pi].on_ground = false;
                if let Some(y) = ryaw {
                    self.bipeds[pi].yaw = y;
                    self.bipeds[pi].pitch = 0.0;
                } else if self.script_vm.mission_id == 3 {
                    self.bipeds[pi].yaw = safe_facing;
                    self.bipeds[pi].pitch = 0.0;
                }
                // Unload any AI Marines riding cutscene dropships whose overrides were cleared on skip!
                let mut m_ord = 0usize;
                for bi in 0..MAX_BIPEDS {
                    if bi == pi || !self.bipeds[bi].active { continue; }
                    if self.bipeds[bi].riding_obj_name_idx >= 0 {
                        let b = &mut self.bipeds[bi];
                        b.riding_obj_name_idx = -1;
                        b.braindead = false;
                        b.wake();
                        let ox = ((m_ord % 3) as f32 - 1.0) * 1.4;
                        let oy = ((m_ord / 3) as f32 + 1.0) * 1.4;
                        b.pos = [land_p[0] + ox, land_p[1] + oy, land_p[2] + 0.25];
                        b.vel = [0.0; 3];
                        b.on_ground = false;
                        self.ai[bi].enabled = true;
                        self.ai[bi].home_pos = b.pos;
                        m_ord += 1;
                    }
                }
            }
        }
        let in_veh = self.biped_vehicle(self.player_index).is_some();
        let p = &self.bipeds[self.player_index];
        let view = hs_vm::HsWorldView {
            player_pos: p.pos,
            player_yaw: p.yaw,
            player_pitch: p.pitch,
            player_health: p.health,
            player_max_health: p.max_health,
            player_shield: p.shield,
            player_max_shield: p.max_shield,
            player_grenades: p.grenades,
            player_in_vehicle: in_veh,
            current_bsp: self.script_vm.current_bsp,
            difficulty: self.difficulty as u8,
            game_ticks: self.tick_count,
            spawn_pos: self.spawn_pos,
            spawn_facing: self.spawn_facing,
            machines: &self.machines,
            bipeds: &self.bipeds,
            groups: groups::AiGroups { encounters, squads },
            original_counts: &self.script_vm.original_counts,
            object_names,
            prop_placements,
            prop_bytes,
            script_audio,
        };
        let mut acts = self.hs_vm.step(script_bytes, &view);

        // Apply device/door commands directly to Phase 10D SimMachines
        for i in 0..acts.device_pos_count {
            let (nidx, pos, imm) = acts.device_pos_cmds[i];
            if imm {
                let t = pos.clamp(0.0, 1.0);
                for m in &mut self.machines {
                    if m.active && m.name_index == nidx {
                        m.open_pos = t;
                        m.target_pos = t;
                    }
                }
            } else {
                self.device_set_position(nidx, pos);
            }
        }
        for i in 0..acts.device_pow_count {
            let (nidx, pw) = acts.device_pow_cmds[i];
            self.device_set_power(nidx, pw);
        }

        // Apply device group commands (`device_group_set` -> shield_charge_power, cryotube_power, ship doors)
        for i in 0..acts.dev_group_count {
            let (gidx, val) = acts.dev_group_cmds[i];
            let gi = gidx as i8;
            for m in &mut self.machines {
                if !m.active { continue; }
                if m.power_group == gi {
                    m.power = val.clamp(0.0, 1.0);
                    if val > 0.01 {
                        m.flags &= !pack_format::prop_pack::PROP_FLAG_LOCKED_CLOSED;
                    }
                }
                if m.pos_group == gi {
                    m.target_pos = val.clamp(0.0, 1.0);
                }
            }
        }
        // Apply `device_operates_automatically_set`
        for i in 0..acts.dev_auto_count {
            let (nidx, auto_op) = acts.dev_auto_cmds[i];
            for m in &mut self.machines {
                if m.active && m.name_index == nidx {
                    m.auto_operate = auto_op;
                }
            }
        }

        self.apply_ai_commands(
            &acts.ai_cmds[..acts.ai_cmd_count],
            groups::AiGroups { encounters, squads },
            spawns,
            fps,
        );

        // Apply player teleport & facing
        let pi = self.player_index;
        if let Some(tp) = acts.teleport_player {
            self.bipeds[pi].pos = tp;
            self.bipeds[pi].vel = [0.0; 3];
        }
        if let Some(fy) = acts.set_player_facing {
            self.bipeds[pi].yaw = fy;
        }
        if acts.grant_full_shields {
            self.bipeds[pi].max_shield = self.gameplay.max_shield.max(75.0);
            self.bipeds[pi].shield = self.bipeds[pi].max_shield;
        }
        if let Some((hp_f, sh_f)) = acts.set_player_vitality {
            let p = &mut self.bipeds[pi];
            p.health = (p.max_health * hp_f).clamp(1.0, p.max_health);
            p.shield = (p.max_shield * sh_f).clamp(0.0, p.max_shield * 2.0);
        }
        if let Some(inv) = acts.player_invulnerable {
            self.bipeds[pi].invulnerable = inv;
        }
        if let Some((dpos, dmg)) = acts.damage_at {
            for bi in 0..MAX_BIPEDS {
                if !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 { continue; }
                let dx = self.bipeds[bi].pos[0] - dpos[0];
                let dy = self.bipeds[bi].pos[1] - dpos[1];
                let dz = self.bipeds[bi].pos[2] - dpos[2];
                if dx * dx + dy * dy + dz * dz < 16.0 {
                    self.bipeds[bi].apply_damage(dmg);
                }
            }
            let pp = self.bipeds[pi].pos;
            let pdx = pp[0] - dpos[0];
            let pdy = pp[1] - dpos[1];
            let pdz = pp[2] - dpos[2];
            let pd = sqrtf_approx(pdx * pdx + pdy * pdy + pdz * pdz);
            if pd < 10.0 {
                self.hs_vm.add_explosion_shake((1.0 - pd / 10.0) * 0.9);
            }
        }
        if acts.give_pistol_unloaded {
            // Retail a10 Captain Keyes bridge handoff: equip unloaded M6D Pistol & exit unarmed Cryo state!
            let p = &mut self.bipeds[pi];
            p.weapons[0] = WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 0, reserve_ammo: 0 };
            p.active_weapon = 0;
            self.fp_weapon.set_unarmed(false, WeaponKind::Pistol);
        }

        // Apply scripted hull-breach / explosion effects
        if let Some(ep) = acts.effect_pos {
            self.audio_queue.push_3d(pack_format::SoundId::FragExplode, ep, 0.95);
            for k in 0..6 {
                let ang = (k as f32) * (core::f32::consts::TAU / 6.0);
                let (sa, ca) = sim_sin_cos(ang);
                self.spawn_particle(ep, [ca * 2.2, sa * 2.2, 1.8], 0xFF30_90FF, 0.18, 16);
            }
        }

        // Filter out non-playable cutscene-only BSP indices (e.g. a10's space BSP 7)
        if let Some(target_bsp) = acts.switch_bsp {
            if target_bsp >= max_bsp_count {
                acts.switch_bsp = None;
            }
        }
        if acts.trigger_save {
            let p = &self.bipeds[self.player_index];
            let player_healthy = p.active && p.health > 25.0 && self.death_cam_ticks == 0 && !self.pending_death_revert;
            match acts.save_kind {
                // Even `game_save_totally_unsafe` MUST NEVER commit while the player is dead/dying!
                3 if player_healthy => self.script_vm.request_game_save(true, true),
                3 | 2 => self.script_vm.request_game_save(true, false),
                _ => self.script_vm.request_game_save(false, false),
            }
        }
        if acts.mission_won {
            self.script_vm.mission_won = true;
            self.script_vm.banner_kind = script::BANNER_MISSION_COMPLETE;
            self.script_vm.banner_ticks = 120;
            self.script_vm.mission_complete_countdown = 90;
        }

        // Keep halo-menu Start-button cutscene skip synced with live HaloScript cinematic state
        self.script_vm.cutscene.active = self.hs_vm.cinematic_active || self.hs_vm.camera_control || self.hs_vm.letterbox;
        if self.hs_vm.camera_control {
            self.script_vm.cutscene.camera_pos = self.hs_vm.cam_pos;
            self.script_vm.cutscene.camera_orient = self.hs_vm.cam_orient;
        }
        acts
    }

    pub fn spawn_enemy_weapon_drop(&mut self, pos: [f32; 3], actor_kind: u8, weapon_kind: u8) {
        use pack_format::prop_pack::{
            EQIP_SUB_PLASMA_GRENADE, WEAP_SUB_AR, WEAP_SUB_NEEDLER, WEAP_SUB_PISTOL,
            WEAP_SUB_PLASMA_PISTOL, WEAP_SUB_PLASMA_RIFLE, WEAP_SUB_ROCKET, WEAP_SUB_SHOTGUN,
        };
        if matches!(actor_kind, ai::ACTOR_FLOOD_CARRIER | ai::ACTOR_FLOOD_INFECTION)
            || (ai::is_flood_combat_actor(actor_kind) && weapon_kind > 7)
        {
            self.enemy_kills_count = self.enemy_kills_count.wrapping_add(1);
            return;
        }
        let bsp_bit = 1u16 << (self.script_vm.current_bsp.min(15) as u16);
        let (wsub, midx, loaded, res) = if ai::is_flood_combat_actor(actor_kind) {
            match weapon_kind {
                7 if self.shotgun_model_idx != u16::MAX => (WEAP_SUB_SHOTGUN, self.shotgun_model_idx, 6u16, 12u16),
                6 if self.rocket_model_idx != u16::MAX => (WEAP_SUB_ROCKET, self.rocket_model_idx, 2u16, 2u16),
                0 if self.pickup_model_idx[0] != u16::MAX => (WEAP_SUB_AR, self.pickup_model_idx[0], 32u16, 60u16),
                1 if self.pickup_model_idx[1] != u16::MAX => (WEAP_SUB_PISTOL, self.pickup_model_idx[1], 12u16, 24u16),
                2 if self.pickup_model_idx[2] != u16::MAX => (WEAP_SUB_PLASMA_RIFLE, self.pickup_model_idx[2], 55u16, 0u16),
                5 if self.needler_model_idx != u16::MAX => (WEAP_SUB_NEEDLER, self.needler_model_idx, 16u16, 20u16),
                _ => {
                    self.enemy_kills_count = self.enemy_kills_count.wrapping_add(1);
                    return;
                }
            }
        } else if weapon_kind == 5 && self.needler_model_idx != u16::MAX {
            (WEAP_SUB_NEEDLER, self.needler_model_idx, 20u16, 40u16)
        } else if actor_kind == ai::ACTOR_ELITE || weapon_kind == 2 {
            (WEAP_SUB_PLASMA_RIFLE, self.pickup_model_idx[2], 65u16, 0u16)
        } else {
            (WEAP_SUB_PLASMA_PISTOL, self.pickup_model_idx[3], 65u16, 0u16)
        };
        if let Some(slot) = self.pickups.iter_mut().find(|p| !p.active && p.respawn_ticks == 0) {
            let p0 = [pos[0], pos[1], pos[2] + 0.10];
            *slot = props::SimPickup {
                active: true,
                is_weapon: true,
                subtype: wsub,
                model_index: midx,
                bsp_mask: bsp_bit,
                pos: p0,
                spawn_pos: p0,
                yaw: (self.enemy_kills_count as f32) * 1.1,
                ammo_loaded: loaded,
                ammo_reserve: res,
                is_dynamic_drop: true,
                respawn_ticks: 0,
                grounded: false,
            };
        }
        self.enemy_kills_count = self.enemy_kills_count.wrapping_add(1);
        // Dead Covenant drop ONLY Covenant Plasma Grenades (never Human Frag Grenades; Jackals/Hunters carry none!).
        if matches!(actor_kind, ai::ACTOR_ELITE | ai::ACTOR_GRUNT) && (self.enemy_kills_count % 3) == 0 {
            if let Some(slot) = self.pickups.iter_mut().find(|p| !p.active && p.respawn_ticks == 0) {
                let g0 = [pos[0] + 0.28, pos[1] - 0.15, pos[2] + 0.08];
                let pg_model = if self.plasma_grenade_model_idx != u16::MAX {
                    self.plasma_grenade_model_idx
                } else {
                    self.pickup_model_idx[6]
                };
                *slot = props::SimPickup {
                    active: true,
                    is_weapon: false,
                    subtype: EQIP_SUB_PLASMA_GRENADE,
                    model_index: pg_model,
                    bsp_mask: bsp_bit,
                    pos: g0,
                    spawn_pos: g0,
                    yaw: 0.0,
                    ammo_loaded: 0,
                    ammo_reserve: 1,
                    is_dynamic_drop: true,
                    respawn_ticks: 0,
                    grounded: false,
                };
            }
        }
    }

    /// Solid character-vs-character cylinder collision (Halo CE biped pill separation + head-standing)
    /// across both dynamic `self.bipeds[]` (Spartans, Marines, Elites, Grunts, Jackals, Hunters)
    /// and active scripted `PROP_MODEL_BIPED` NPCs (Captain Keyes, Tech Officer, Crewmen, Johnson).
    /// Enforces a strict wall-segment guard so characters can NEVER be pushed through BSP walls!
    pub fn resolve_biped_collisions(&mut self, col: CollisionWorld<'_>) {
        let in_cinematic = self.hs_vm.cinematic_active
            || self.hs_vm.camera_control
            || self.hs_vm.player_in_cryotube;
        let has_bsp = !col.tris.is_empty();
        let bsp_only = col.without_props();

        let mut solid = [false; MAX_BIPEDS];
        for i in 0..MAX_BIPEDS {
            let b = &self.bipeds[i];
            if !b.active || b.health <= 0.0 || b.riding_obj_name_idx >= 0 {
                continue;
            }
            if b.is_player && in_cinematic {
                continue;
            }
            if self.biped_vehicle(i).is_some() {
                continue;
            }
            solid[i] = true;
        }

        // 1. Dynamic Biped vs Biped (2 passes resolves multi-character crowds cleanly in hallways)
        for _pass in 0..2 {
            for i in 0..MAX_BIPEDS {
                if !solid[i] {
                    continue;
                }
                for j in (i + 1)..MAX_BIPEDS {
                    if !solid[j] {
                        continue;
                    }
                    let pi = self.bipeds[i].pos;
                    let pj = self.bipeds[j].pos;
                    let ri = self.bipeds[i].collision_radius();
                    let rj = self.bipeds[j].collision_radius();
                    let min_d = ri + rj;
                    let dx = pi[0] - pj[0];
                    if dx.abs() >= min_d {
                        continue;
                    }
                    let dy = pi[1] - pj[1];
                    if dy.abs() >= min_d {
                        continue;
                    }
                    let d2 = dx * dx + dy * dy;
                    if d2 >= min_d * min_d {
                        continue;
                    }
                    let hi = self.bipeds[i].collision_height();
                    let hj = self.bipeds[j].collision_height();

                    // Classic Halo CE head-standing: landing/standing cleanly on top of another character's head
                    let head_r = min_d * 0.92;
                    if d2 < head_r * head_r {
                        if pi[2] >= pj[2] + hj - 0.14
                            && pi[2] <= pj[2] + hj + 0.08
                            && self.bipeds[i].vel[2] <= 0.0
                        {
                            self.bipeds[i].pos[2] = pj[2] + hj;
                            self.bipeds[i].vel[2] = 0.0;
                            self.bipeds[i].on_ground = true;
                            continue;
                        }
                        if pj[2] >= pi[2] + hi - 0.14
                            && pj[2] <= pi[2] + hi + 0.08
                            && self.bipeds[j].vel[2] <= 0.0
                        {
                            self.bipeds[j].pos[2] = pi[2] + hi;
                            self.bipeds[j].vel[2] = 0.0;
                            self.bipeds[j].on_ground = true;
                            continue;
                        }
                    }

                    // Require vertical overlap
                    if pi[2] + hi <= pj[2] + 0.02 || pj[2] + hj <= pi[2] + 0.02 {
                        continue;
                    }

                    let d = sqrtf_approx(d2);
                    let (nx, ny) = if d > 1e-4 {
                        (dx / d, dy / d)
                    } else {
                        let (sa, ca) = sim_sin_cos((i as f32) * 1.7 + (j as f32) * 0.9);
                        (ca, sa)
                    };
                    let pen = min_d - d;

                    // Authentic Halo CE mass split:
                    // - Player vs Enemy: solid combat body-block (player takes 78% pushback, enemy 22%)
                    // - Player vs Friendly: solid feel (60/40) while letting player nudge a Marine out of tight doors
                    // - AI vs AI: symmetric 50/50
                    let pi_pl = self.bipeds[i].is_player;
                    let pj_pl = self.bipeds[j].is_player;
                    let same_team = self.bipeds[i].team == self.bipeds[j].team;
                    let (mut wi, mut wj) = if pi_pl && !pj_pl {
                        if same_team { (0.70f32, 0.30f32) } else { (0.95f32, 0.05f32) }
                    } else if pj_pl && !pi_pl {
                        if same_team { (0.30f32, 0.70f32) } else { (0.05f32, 0.95f32) }
                    } else {
                        (0.50f32, 0.50f32)
                    };

                    // Zero-wall-clipping guard: never shove a character across a BSP wall!
                    let cand_i = [pi[0] + nx * pen * wi, pi[1] + ny * pen * wi, pi[2]];
                    let cand_j = [pj[0] - nx * pen * wj, pj[1] - ny * pen * wj, pj[2]];
                    let wall_i = has_bsp && check_wall_segment(pi, cand_i, bsp_only).is_some();
                    let wall_j = has_bsp && check_wall_segment(pj, cand_j, bsp_only).is_some();
                    if wall_i && !wall_j {
                        wi = 0.0;
                        let full_j = [pj[0] - nx * pen, pj[1] - ny * pen, pj[2]];
                        wj = if check_wall_segment(pj, full_j, bsp_only).is_some() { wj } else { 1.0 };
                    } else if wall_j && !wall_i {
                        wj = 0.0;
                        let full_i = [pi[0] + nx * pen, pi[1] + ny * pen, pi[2]];
                        wi = if check_wall_segment(pi, full_i, bsp_only).is_some() { wi } else { 1.0 };
                    } else if wall_i && wall_j {
                        wi = 0.0;
                        wj = 0.0;
                    }

                    let push_i = pen * wi;
                    let push_j = pen * wj;
                    if push_i > 0.0 {
                        self.bipeds[i].pos[0] += nx * push_i;
                        self.bipeds[i].pos[1] += ny * push_i;
                        if !pi_pl && push_i > 0.012 {
                            self.bipeds[i].sleeping = false;
                        }
                    }
                    if push_j > 0.0 {
                        self.bipeds[j].pos[0] -= nx * push_j;
                        self.bipeds[j].pos[1] -= ny * push_j;
                        if !pj_pl && push_j > 0.012 {
                            self.bipeds[j].sleeping = false;
                        }
                    }

                    // Cancel inward relative velocity along collision normal so movement slides smoothly around characters
                    let vi = self.bipeds[i].vel;
                    let vj = self.bipeds[j].vel;
                    let rel_vn = (vi[0] - vj[0]) * nx + (vi[1] - vj[1]) * ny;
                    if rel_vn < 0.0 {
                        let vi_s = if wi > 0.0 { wi } else { 1.0 };
                        let vj_s = if wj > 0.0 { wj } else { 1.0 };
                        if wi > 0.0 || wall_i {
                            self.bipeds[i].vel[0] -= nx * rel_vn * vi_s;
                            self.bipeds[i].vel[1] -= ny * rel_vn * vi_s;
                        }
                        if wj > 0.0 || wall_j {
                            self.bipeds[j].vel[0] += nx * rel_vn * vj_s;
                            self.bipeds[j].vel[1] += ny * rel_vn * vj_s;
                        }
                    }
                }
            }
        }

        // 2. Dynamic Bipeds vs active scripted `PROP_MODEL_BIPED` characters (Keyes, Tech Officer, Bridge Crewmen)
        if !col.prop_bytes.is_empty() && !in_cinematic {
            use pack_format::prop_pack::{
                parse_prop_header, prop_models, prop_placements, PROP_FLAG_NOT_PLACED_AUTO,
                PROP_KIND_SCENERY, PROP_MODEL_BIPED,
            };
            if let Some(hdr) = parse_prop_header(col.prop_bytes) {
                let models = prop_models(col.prop_bytes, hdr);
                let placements = prop_placements(col.prop_bytes, hdr);
                let npc_r = PLAYER_RADIUS;
                let npc_h = PLAYER_HEIGHT_STAND;
                for pl in placements {
                    if pl.kind != PROP_KIND_SCENERY || pl.model_index == u16::MAX {
                        continue;
                    }
                    let Some(m) = models.get(pl.model_index as usize) else { continue };
                    if (m.flags & PROP_MODEL_BIPED) == 0 {
                        continue;
                    }
                    let not_auto = (pl.flags & PROP_FLAG_NOT_PLACED_AUTO) != 0;
                    if not_auto {
                        if pl.name_index < 0 || !self.hs_vm.is_object_created(pl.name_index as u16) {
                            continue;
                        }
                    } else if pl.name_index >= 0 && self.hs_vm.is_object_destroyed(pl.name_index as u16) {
                        continue;
                    }
                    let ov = if pl.name_index >= 0 {
                        self.hs_vm.get_obj_override(pl.name_index as u16)
                    } else {
                        None
                    };
                    if let Some(o) = ov {
                        if o.attached_to != u16::MAX || o.seated {
                            continue;
                        }
                    }
                    let has_tp = ov.map_or(false, |o| o.has_pos);
                    if !has_tp && (pl.bsp_mask & col.bsp_mask) == 0 {
                        continue;
                    }
                    let cpos = if let Some(o) = ov {
                        if o.has_pos {
                            o.pos
                        } else {
                            [pl.pos[0] + o.rec_delta[0], pl.pos[1] + o.rec_delta[1], pl.pos[2] + o.rec_delta[2]]
                        }
                    } else {
                        pl.pos
                    };
                    for bi in 0..MAX_BIPEDS {
                        if !solid[bi] {
                            continue;
                        }
                        let bp = self.bipeds[bi].pos;
                        let br = self.bipeds[bi].collision_radius();
                        let bh = self.bipeds[bi].collision_height();
                        let min_d = br + npc_r;
                        let dx = bp[0] - cpos[0];
                        if dx.abs() >= min_d {
                            continue;
                        }
                        let dy = bp[1] - cpos[1];
                        if dy.abs() >= min_d {
                            continue;
                        }
                        let d2 = dx * dx + dy * dy;
                        if d2 >= min_d * min_d {
                            continue;
                        }
                        let head_r = min_d * 0.92;
                        if d2 < head_r * head_r
                            && bp[2] >= cpos[2] + npc_h - 0.14
                            && bp[2] <= cpos[2] + npc_h + 0.08
                            && self.bipeds[bi].vel[2] <= 0.0
                        {
                            self.bipeds[bi].pos[2] = cpos[2] + npc_h;
                            self.bipeds[bi].vel[2] = 0.0;
                            self.bipeds[bi].on_ground = true;
                            continue;
                        }
                        if bp[2] + bh <= cpos[2] + 0.02 || cpos[2] + npc_h <= bp[2] + 0.02 {
                            continue;
                        }
                        let d = sqrtf_approx(d2);
                        let (nx, ny) = if d > 1e-4 { (dx / d, dy / d) } else { (1.0, 0.0) };
                        let pen = min_d - d;
                        let cand = [bp[0] + nx * pen, bp[1] + ny * pen, bp[2]];
                        if !has_bsp || check_wall_segment(bp, cand, bsp_only).is_none() {
                            self.bipeds[bi].pos[0] = cand[0];
                            self.bipeds[bi].pos[1] = cand[1];
                        }
                        let vn = self.bipeds[bi].vel[0] * nx + self.bipeds[bi].vel[1] * ny;
                        if vn < 0.0 {
                            self.bipeds[bi].vel[0] -= nx * vn;
                            self.bipeds[bi].vel[1] -= ny * vn;
                        }
                    }
                }
            }
        }
    }

    /// Snap every active ungrounded pickup cleanly onto the BSP floor directly underneath it
    /// so map weapons, grenades, health packs, Overshield, and dropped items NEVER float in mid-air.
    pub fn ground_pickups(&mut self, col: CollisionWorld<'_>) {
        use pack_format::prop_pack::*;
        if col.tris.is_empty() {
            return;
        }
        let bsp_col = col.without_props();
        for pk in &mut self.pickups {
            if !pk.active || pk.grounded {
                continue;
            }
            let rest_z = if !pk.is_weapon && matches!(pk.subtype, EQIP_SUB_OVERSHIELD | EQIP_SUB_ACTIVE_CAMO) {
                0.18f32
            } else if !pk.is_weapon && pk.subtype == EQIP_SUB_HEALTH_PACK {
                0.04f32
            } else {
                0.06f32
            };
            let probe = [pk.pos[0], pk.pos[1], pk.pos[2] + 0.35];
            if let Some(hit) = collision::raycast_world(probe, [0.0, 0.0, -1.0], 3.8, bsp_col) {
                if hit.normal[2] > 0.35 {
                    pk.pos[2] = hit.point[2] + rest_z;
                    if !pk.is_dynamic_drop {
                        pk.spawn_pos[2] = pk.pos[2];
                    }
                }
            }
            pk.grounded = true;
        }
    }

    pub(crate) fn mp_pickup_respawn_ticks(is_weapon: bool, subtype: u8) -> u16 {
        use pack_format::prop_pack::*;
        if !is_weapon {
            match subtype {
                EQIP_SUB_OVERSHIELD | EQIP_SUB_ACTIVE_CAMO => 1800, // 60 s authentic Halo CE power-up respawn
                EQIP_SUB_HEALTH_PACK | EQIP_SUB_FRAG_GRENADE => 900, // 30 s
                _ => 1200, // 40 s
            }
        } else {
            match subtype {
                WEAP_SUB_ROCKET | WEAP_SUB_SNIPER => 1800, // 60 s power-weapon respawn
                _ => 1200, // 40 s
            }
        }
    }

    fn step_pickups(&mut self, use_action: bool, col: CollisionWorld<'_>) {
        use pack_format::prop_pack::*;
        if !col.tris.is_empty() {
            self.ground_pickups(col);
        }
        let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id);
        if is_mp {
            for pk in &mut self.pickups {
                if !pk.active && pk.respawn_ticks > 0 {
                    pk.respawn_ticks -= 1;
                    if pk.respawn_ticks == 0 && !pk.is_dynamic_drop && pk.model_index != u16::MAX {
                        pk.active = true;
                        pk.pos = pk.spawn_pos;
                        pk.grounded = false;
                    }
                }
            }
        }
        if self.pickup_hud.flash_ticks > 0 {
            self.pickup_hud.flash_ticks -= 1;
            if self.pickup_hud.flash_ticks == 0 {
                self.pickup_hud.flash_kind = 0;
            }
        }
        self.pickup_hud.prompt_active = false;

        let pi = self.player_index;
        if !self.bipeds[pi].active || self.bipeds[pi].health <= 0.0 {
            return;
        }
        let bsp_bit = 1u16 << (self.script_vm.current_bsp.min(15) as u16);
        let ppos = self.bipeds[pi].pos;
        let mut best_swap: Option<(usize, u8, f32)> = None;

        for idx in 0..props::MAX_PICKUPS {
            let pk = self.pickups[idx];
            if !pk.active || (pk.bsp_mask & bsp_bit) == 0 {
                continue;
            }
            let dx = pk.pos[0] - ppos[0];
            let dy = pk.pos[1] - ppos[1];
            let dz = pk.pos[2] - ppos[2];
            let d2 = dx * dx + dy * dy;
            if d2 > 1.25 * 1.25 || dz.abs() > 1.5 {
                continue;
            }

            if props::can_swap(&self.bipeds[pi], &pk) {
                if best_swap.map_or(true, |(_, _, bd)| d2 < bd) {
                    best_swap = Some((idx, pk.subtype, d2));
                }
            } else if d2 <= 0.95 * 0.95 {
                let item = &mut self.pickups[idx];
                if let Some((kind, sub, ticks, gained)) = props::take_supply(&self.gameplay, &mut self.bipeds[pi], item) {
                    if is_mp && !item.active && !pk.is_dynamic_drop {
                        item.respawn_ticks = Self::mp_pickup_respawn_ticks(pk.is_weapon, pk.subtype);
                    }
                    self.pickup_hud.flash_kind = kind;
                    self.pickup_hud.flash_equip_sub = sub;
                    self.pickup_hud.flash_ticks = ticks;
                    self.pickup_hud.flash_amount = gained;
                    props::pickup_sound(&mut self.audio_queue, kind);
                }
            }
        }

        if let Some((swap_idx, wsub, _)) = best_swap {
            self.pickup_hud.prompt_active = true;
            self.pickup_hud.prompt_weapon_sub = wsub;
            self.pickup_hud.prompt_pickup_idx = swap_idx as u16;
            if use_action || self.fp_weapon.state == fp_weapon::FpAnimState::Unarmed {
                let aw = self.bipeds[pi].active_weapon as usize;
                let old_slot = self.bipeds[pi].weapons[aw];
                let new_pk = self.pickups[swap_idx];
                let new_k = weapon_kind_from_sub(new_pk.subtype);
                self.bipeds[pi].weapons[aw] = WeaponSlot {
                    kind: new_k,
                    mag_ammo: new_pk.ammo_loaded,
                    reserve_ammo: new_pk.ammo_reserve,
                };
                self.bipeds[pi].reload_timer = 0;
                self.bipeds[pi].shotgun_reload_stage = 0;
                self.bipeds[pi].shotgun_reload_was_empty = false;
                self.bipeds[pi].scoped = false;
                if self.fp_weapon.state == fp_weapon::FpAnimState::Unarmed {
                    self.pickups[swap_idx].active = false;
                    self.fp_weapon.set_unarmed(false, new_k);
                } else {
                    let old_sub = old_slot.kind as u8;
                    let drop_pos = [ppos[0], ppos[1], ppos[2] + 0.08];
                    self.pickups[swap_idx] = props::SimPickup {
                        active: true,
                        is_weapon: true,
                        subtype: old_sub,
                        model_index: if old_sub == WEAP_SUB_SNIPER {
                            self.sniper_model_idx
                        } else if old_sub == WEAP_SUB_NEEDLER {
                            self.needler_model_idx
                        } else if old_sub == WEAP_SUB_ROCKET {
                            self.rocket_model_idx
                        } else if old_sub == WEAP_SUB_SHOTGUN {
                            self.shotgun_model_idx
                        } else {
                            self.pickup_model_idx[(old_sub as usize).min(3)]
                        },
                        bsp_mask: bsp_bit,
                        pos: drop_pos,
                        spawn_pos: drop_pos,
                        yaw: self.bipeds[pi].yaw,
                        ammo_loaded: old_slot.mag_ammo,
                        ammo_reserve: old_slot.reserve_ammo,
                        is_dynamic_drop: true,
                        respawn_ticks: 0,
                        grounded: false,
                    };
                    self.fp_weapon.on_weapon_swap(old_slot.kind, new_k);
                }
                self.pickup_hud.prompt_active = false;
                self.pickup_hud.flash_kind = 5;
                self.pickup_hud.flash_weapon_sub = new_pk.subtype;
                self.pickup_hud.flash_ticks = 65;
                self.pickup_hud.flash_amount = 1;
            }
        }
    }
}

#[inline]
pub const fn weapon_kind_from_sub(sub: u8) -> WeaponKind {
    match sub {
        1 => WeaponKind::Pistol,
        2 => WeaponKind::PlasmaRifle,
        3 => WeaponKind::PlasmaPistol,
        4 => WeaponKind::SniperRifle,
        5 => WeaponKind::Needler,
        6 => WeaponKind::RocketLauncher,
        7 => WeaponKind::Shotgun,
        _ => WeaponKind::AssaultRifle,
    }
}

#[cfg(test)]
mod phase10d_props_tests {
    use super::*;
    use pack_format::prop_pack::*;

    #[test]
    fn phase_10d_doors_health_pack_overshield_and_weapon_swap() {
        let mut w = World::new([0.0, 0.0, 0.1], 0.0);
        let floor = [
            PackCollisionTri { v0: [-10.0, -10.0, 0.0], v1: [10.0, -10.0, 0.0], v2: [10.0, 10.0, 0.0], normal: [0.0, 0.0, 1.0], flags: 0, _p1: 0.0, _p2: 0.0, d: 0.0 },
            PackCollisionTri { v0: [-10.0, -10.0, 0.0], v1: [10.0, 10.0, 0.0], v2: [-10.0, 10.0, 0.0], normal: [0.0, 0.0, 1.0], flags: 0, _p1: 0.0, _p2: 0.0, d: 0.0 },
        ];
        w.machines[0] = props::SimMachine {
            active: true,
            placement_idx: 0,
            model_index: 0,
            name_index: 10,
            bsp_mask: 0xFFFF,
            subtype: MACH_SUB_DOOR_AUTO,
            flags: PROP_FLAG_SOLID_DOOR,
            pos: [1.5, 0.0, 0.0],
            rot: [0.0; 3],
            radius: 0.9,
            open_pos: 0.0,
            target_pos: 0.0,
            power: 1.0,
            transition_ticks: 20,
            open_hold_ticks: 30,
            hold_timer: 0,
            power_group: -1,
            pos_group: -1,
            auto_operate: true,
        };
        w.machines[1] = props::SimMachine {
            active: true,
            placement_idx: 1,
            model_index: 0,
            name_index: 11,
            bsp_mask: 0xFFFF,
            subtype: MACH_SUB_DOOR_SCRIPTED,
            flags: PROP_FLAG_SOLID_DOOR | PROP_FLAG_LOCKED_CLOSED,
            pos: [-2.0, 0.0, 0.0],
            rot: [0.0; 3],
            radius: 1.0,
            open_pos: 0.0,
            target_pos: 0.0,
            power: 0.0,
            transition_ticks: 20,
            open_hold_ticks: 30,
            hold_timer: 0,
            power_group: -1,
            pos_group: -1,
            auto_operate: true,
        };
        let idle = InputTick { buttons: 0, lx: 128, ly: 128, _pad: [0; 2] };
        for _ in 0..25 {
            w.tick_pad(idle, CollisionWorld::from_flat(&floor));
        }
        assert!(w.device_get_position(10) > 0.95, "auto-door must slide open when Chief approaches");
        assert!(w.device_get_position(11) < 0.01, "locked door must remain closed until scripted");
        w.device_set_position(11, 1.0);
        for _ in 0..25 {
            w.tick_pad(idle, CollisionWorld::from_flat(&floor));
        }
        assert!(w.device_get_position(11) > 0.95, "device_set_position must open scripted door");

        w.bipeds[0].shield = 0.0;
        w.bipeds[0].health = 25.0;
        for _ in 0..30 {
            w.tick_pad(idle, CollisionWorld::from_flat(&floor));
        }
        assert!((w.bipeds[0].health - 25.0).abs() < 0.01, "health must NOT auto-regenerate");
        w.pickups[0] = props::SimPickup {
            active: true,
            is_weapon: false,
            subtype: EQIP_SUB_HEALTH_PACK,
            model_index: 1,
            bsp_mask: 0xFFFF,
            pos: [0.1, 0.0, 0.1],
            yaw: 0.0,
            ammo_loaded: 0,
            ammo_reserve: 0,
            is_dynamic_drop: false,
            ..props::SimPickup::EMPTY
        };
        w.tick_pad(idle, CollisionWorld::from_flat(&floor));
        assert!((w.bipeds[0].health - w.bipeds[0].max_health).abs() < 0.01, "Health Pack must restore 100% health");
        assert!(!w.pickups[0].active, "Health Pack must be consumed");

        w.pickups[1] = props::SimPickup {
            active: true,
            is_weapon: false,
            subtype: EQIP_SUB_OVERSHIELD,
            model_index: 2,
            bsp_mask: 0xFFFF,
            pos: [0.1, 0.0, 0.1],
            yaw: 0.0,
            ammo_loaded: 0,
            ammo_reserve: 0,
            is_dynamic_drop: false,
            ..props::SimPickup::EMPTY
        };
        w.tick_pad(idle, CollisionWorld::from_flat(&floor));
        assert!(w.bipeds[0].shield > w.bipeds[0].max_shield * 2.5, "Overshield must boost shield to ~3x");

        w.pickups[2] = props::SimPickup {
            active: true,
            is_weapon: true,
            subtype: WEAP_SUB_PLASMA_RIFLE,
            model_index: 3,
            bsp_mask: 0xFFFF,
            pos: [0.3, 0.0, 0.1],
            yaw: 0.0,
            ammo_loaded: 88,
            ammo_reserve: 0,
            is_dynamic_drop: false,
            ..props::SimPickup::EMPTY
        };
        w.tick_pad(idle, CollisionWorld::from_flat(&floor));
        assert!(w.pickup_hud.prompt_active, "Standing near uncarried Plasma Rifle must show pickup prompt");
        let hold_use = InputTick { buttons: controls::btn::RIGHT, lx: 128, ly: 128, _pad: [0; 2] };
        for _ in 0..15 {
            w.tick_pad(hold_use, CollisionWorld::from_flat(&floor));
        }
        assert_eq!(w.bipeds[0].weapons[0].kind, WeaponKind::PlasmaRifle, "Hold-Use must swap into Plasma Rifle");
        assert!(w.pickups[2].active && w.pickups[2].subtype == WEAP_SUB_AR, "Swapped-out AR must drop onto floor");
    }

    #[test]
    fn phase10d_prop_rock_tree_vehicle_and_door_collisions() {
        use pack_format::prop_pack::*;
        extern crate std;
        let mut buf: std::vec::Vec<u8> = std::vec::Vec::new();
        let hdr_size = core::mem::size_of::<PropPackHeader>();
        buf.resize(hdr_size, 0);

        let q = 32767i16;
        let corners = [
            [-q, -q, -q], [q, -q, -q], [q, q, -q], [-q, q, -q],
            [-q, -q,  q], [q, -q,  q], [q, q,  q], [-q, q,  q],
        ];
        let faces: [[usize; 4]; 6] = [
            [4, 5, 6, 7],
            [0, 3, 2, 1],
            [1, 2, 6, 5],
            [0, 4, 7, 3],
            [3, 7, 6, 2],
            [0, 1, 5, 4],
        ];
        let rock_verts_off = buf.len() as u32;
        for f in &faces {
            for &idx in &[f[0], f[2], f[1], f[0], f[3], f[2]] {
                let c = corners[idx];
                let v = PackPropVert { u: 0, v: 0, color: 0xFFFF, x: c[0], y: c[1], z: c[2] };
                let vb = unsafe { core::slice::from_raw_parts(&v as *const _ as *const u8, core::mem::size_of::<PackPropVert>()) };
                buf.extend_from_slice(vb);
            }
        }
        let tree_verts_off = buf.len() as u32;
        for _ in 0..3 {
            let v = PackPropVert { u: 0, v: 0, color: 0xFFFF, x: 0, y: 0, z: q };
            let vb = unsafe { core::slice::from_raw_parts(&v as *const _ as *const u8, core::mem::size_of::<PackPropVert>()) };
            buf.extend_from_slice(vb);
        }
        while buf.len() % 4 != 0 { buf.push(0); }

        let parts_off = buf.len() as u32;
        let p_rock = PackPropPart { tex_index: 0, blend: PROP_BLEND_OPAQUE, leaf_side: 0, vert_off: rock_verts_off, vert_count: 36, skin_off: 0 };
        let p_tree = PackPropPart { tex_index: 0, blend: PROP_BLEND_ALPHA_TEST, leaf_side: 0, vert_off: tree_verts_off, vert_count: 3, skin_off: 0 };
        for pt in &[p_rock, p_tree] {
            let pb = unsafe { core::slice::from_raw_parts(pt as *const _ as *const u8, core::mem::size_of::<PackPropPart>()) };
            buf.extend_from_slice(pb);
        }
        while buf.len() % 4 != 0 { buf.push(0); }

        let models_off = buf.len() as u32;
        let m_rock = PackPropModel {
            center: [0.0, 0.0, 0.5],
            scale: [1.0, 1.0, 0.5],
            radius: 1.5,
            part_off: parts_off,
            part_count: 1,
            ..Default::default()
        };
        let m_tree = PackPropModel {
            center: [0.0, 0.0, 2.5],
            scale: [1.4, 1.4, 3.0],
            radius: 3.6,
            part_off: parts_off + core::mem::size_of::<PackPropPart>() as u32,
            part_count: 1,
            ..Default::default()
        };
        for md in &[m_rock, m_tree] {
            let mb = unsafe { core::slice::from_raw_parts(md as *const _ as *const u8, core::mem::size_of::<PackPropModel>()) };
            buf.extend_from_slice(mb);
        }
        while buf.len() % 4 != 0 { buf.push(0); }

        let placements_off = buf.len() as u32;
        let pl_rock = PackPropPlacement {
            kind: PROP_KIND_SCENERY, subtype: 0, model_index: 0, name_index: -1, bsp_mask: 0xFFFF,
            pos: [5.0, 0.0, 0.0], rot: [0.0; 3], radius: 1.5, transition_ticks: 0, open_hold_ticks: 0, flags: 0, power_group: -1, pos_group: -1,
        };
        let pl_tree = PackPropPlacement {
            kind: PROP_KIND_SCENERY, subtype: 0, model_index: 1, name_index: -1, bsp_mask: 0xFFFF,
            pos: [0.0, 6.0, 0.0], rot: [0.0; 3], radius: 3.6, transition_ticks: 0, open_hold_ticks: 0, flags: 0, power_group: -1, pos_group: -1,
        };
        for pl in &[pl_rock, pl_tree] {
            let lb = unsafe { core::slice::from_raw_parts(pl as *const _ as *const u8, core::mem::size_of::<PackPropPlacement>()) };
            buf.extend_from_slice(lb);
        }

        let hdr = PropPackHeader {
            magic: PROP_PACK_MAGIC,
            version: PROP_PACK_VERSION,
            model_count: 2,
            models_off,
            tex_count: 0,
            tex_off: placements_off,
            placement_count: 2,
            placements_off,
            name_count: 0,
            names_off: placements_off,
            pickup_model_idx: [u16::MAX; 9],
            _pad_u16: 0,
            gameplay: PackGameplayGlobals::default(),
            starting_profile: PackStartingProfile::default(),
        };
        let hb = unsafe { core::slice::from_raw_parts(&hdr as *const _ as *const u8, hdr_size) };
        buf[..hdr_size].copy_from_slice(hb);

        let col = CollisionWorld::EMPTY.with_props(&buf, 0xFFFF);

        // 1. Biped walking into rock at x=5 (surface at x=4.0) is stopped at x <= 4.0 - radius
        let r1 = resolve_biped_collision_world([3.92, 0.0, 0.1], [2.0, 0.0, 0.0], 0.22, 0.70, 2, col);
        assert!(r1.pos[0] <= 3.83, "biped walked through rock! x={}", r1.pos[0]);

        // 2. Biped standing on top of rock (top at z=1.0) lands cleanly on_ground
        let r2 = resolve_biped_collision_world([5.0, 0.0, 0.96], [0.0, 0.0, -1.0], 0.22, 0.70, 2, col);
        assert!(r2.on_ground && r2.pos[2] >= 0.99, "biped fell through rock top! z={} og={}", r2.pos[2], r2.on_ground);

        // 3. Pine tree at (0, 6): outer canopy at y=5.2 is walkthrough, trunk at y=5.85 blocks solidly
        let t_canopy = resolve_biped_collision_world([0.0, 5.2, 0.1], [0.0, 1.0, 0.0], 0.22, 0.70, 1, col);
        assert!((t_canopy.pos[1] - 5.2).abs() < 1e-3, "tree canopy should be walkthrough");
        let t_trunk = resolve_biped_collision_world([0.0, 5.85, 0.1], [0.0, 1.0, 0.0], 0.22, 0.70, 1, col);
        assert!(t_trunk.pos[1] < 5.65, "tree trunk must block biped! y={}", t_trunk.pos[1]);

        // 4. Raycast hits rock face at x=4.0 (t=4.0) and tree trunk
        let rhit = raycast_world([0.0, 0.0, 0.5], [1.0, 0.0, 0.0], 10.0, col).expect("bullet must hit rock");
        assert!((rhit.t - 4.0).abs() < 0.02, "expected rock hit at t=4.0, got {}", rhit.t);
        let thit = raycast_world([0.0, 0.0, 0.8], [0.0, 1.0, 0.0], 10.0, col).expect("bullet must hit tree trunk");
        assert!(thit.t > 5.5 && thit.t < 6.0, "expected tree trunk hit ~5.8, got {}", thit.t);

        // 5. Vehicle OBB collision (Covenant Spirit Dropship at x=12) blocks walking & bullets!
        let mut w = World::new([7.4, 0.0, 0.5], 0.0);
        let _ = w.spawn_vehicle(vehicle::VehicleKind::CovenantDropship, [12.0, 0.0, 0.0], 0.0);
        w.resolve_vehicle_collisions();
        assert!(w.player().pos[0] < 7.35, "Dropship hull must push player out! x={}", w.player().pos[0]);
        let vhit = w.raycast_all([0.0, 0.0, 1.5], [1.0, 0.0, 0.0], 20.0, CollisionWorld::EMPTY).expect("bullet must hit dropship");
        assert!((vhit.t - 7.5).abs() < 0.2, "expected dropship hull hit ~7.5, got {}", vhit.t);
    }

    #[test]
    fn phase10e_a10_strict_cutscene_before_tutorial_sequencing() {
        extern crate std;
        let Ok(bytes) = std::fs::read("<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/a10/scripts.hpak") else {
            return;
        };
        let prop_bytes = std::fs::read("<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/a10/props.hpak").unwrap_or_default();
        let (obj_names, prop_pls) = pack_format::prop_pack::parse_prop_header(&prop_bytes)
            .map(|h| (pack_format::prop_pack::prop_names(&prop_bytes, h), pack_format::prop_pack::prop_placements(&prop_bytes, h)))
            .unwrap_or((&[], &[]));
        let sa_bytes = std::fs::read("<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/a10/script_audio.hpak").unwrap_or_default();
        let sa_entries = pack_format::parse_script_audio_header(&sa_bytes).map(|(_, e)| e).unwrap_or(&[]);

        let mut w = World::new([-55.43, 0.80, 0.0], 0.01);
        assert!(w.load_script_pack(&bytes));
        let mut saw_bsp7 = false;
        let mut saw_bsp1 = false;
        let mut saw_bsp8 = false;
        let mut saw_bsp0_end = false;
        let mut saw_custom_anim = false;
        let mut saw_recording = false;
        let mut saw_attachment = false;
        let mut saw_look_help = false;
        for t in 0..9500 {
            let acts = w.step_hs_vm_with_assets(&bytes, &[], &[], &[], &[], obj_names, prop_pls, sa_entries, 16, false);
            if let Some(b) = acts.switch_bsp {
                w.script_vm.current_bsp = b;
                if b == 7 { saw_bsp7 = true; }
                if b == 1 { saw_bsp1 = true; }
                if b == 8 { saw_bsp8 = true; }
                if b == 0 && saw_bsp8 { saw_bsp0_end = true; }
            }
            if w.hs_vm.cinematic_active {
                // Tutorial help text & gameplay AI placement must NEVER fire while x10 cutscene is running!
                assert!(!w.hs_vm.show_help_text, "Cryo tutorial help leaked during x10 at tick {}", t);
                assert!(!acts.ai_cmds[..acts.ai_cmd_count].iter().any(|cmd|
                    matches!(cmd.kind, hs_vm::HsAiCmdKind::Place)), "Gameplay AI spawned during x10 at tick {}", t);
            } else if w.hs_vm.help_str().contains("look") {
                saw_look_help = true;
            }
            for o in &w.hs_vm.obj_overrides {
                if hs_vm::is_custom_animation(o.anim_mode) { saw_custom_anim = true; }
                if hs_vm::is_recording(o.anim_mode) { saw_recording = true; }
                if o.attached_to != u16::MAX { saw_attachment = true; }
            }
        }
        assert!(saw_bsp7 && saw_bsp1 && saw_bsp8 && saw_bsp0_end, "x10 must sequence Space -> Bridge -> Hangar -> Cryo");
        assert!(saw_custom_anim && saw_recording, "x10 must trigger cutscene character animations & real v4 recordings");
        assert!(saw_attachment, "x10 must attach props & seat crew via objects_attach/vehicle_load_magic");
        assert!(saw_look_help, "Cryo tutorial must begin cleanly AFTER full retail-length x10 finishes");
        // Verify cooked Tier 0 metadata: 99 recorded animations, 9 device groups, sky models & bsp8 <= 12k tris
        let shdr = pack_format::script_pack::parse_script_header(&bytes).expect("script v2 hdr");
        assert_eq!(shdr.rec_anim_count, 99, "a10 must cook all 99 retail recorded_animations");
        assert_eq!(shdr.dev_group_count, 9, "a10 must cook all 9 retail device_groups");
        let sky_cnt = prop_pls.iter().filter(|p| p.kind == pack_format::prop_pack::PROP_KIND_SKY).count();
        assert!(sky_cnt >= 2, "a10 props.hpak must cook both retail space sky models");
        // Tier 1 assertions: all 124 command_lists, 20 ai_conversations, and >= 60 compressed Bungie cutscene antr clips!
        assert_eq!(shdr.cmd_list_count, 124, "a10 must cook all 124 retail command_lists");
        assert_eq!(shdr.ai_conv_count, 20, "a10 must cook all 20 retail ai_conversations");
        assert!(shdr.cut_anim_count >= 60, "a10 must decode >= 60 real Bungie cutscene antr clips (got {})", shdr.cut_anim_count);
    }

    #[test]
    fn phase10e_real_retail_a10_and_a30_haloscript_bytecode_vm() {
        extern crate std;
        // Exercise the REAL cooked retail Halo CE Xbox bytecode packs if staged on disk!
        let a10_path = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/a10/scripts.hpak";
        if let Ok(bytes) = std::fs::read(a10_path) {
            let mut w = World::new([-55.43, 0.80, 0.0], 0.01);
            assert!(w.load_script_pack(&bytes), "a10/scripts.hpak must load cleanly");
            assert!(w.hs_vm.thread_count >= 100, "a10 must spawn all startup/dormant/continuous threads");
            assert!(w.hs_vm.global_count >= 80);

            // Step 10 ticks -> mission_a10 enters x10 intro cutscene (cinematic_start + camera_control)
            for _ in 0..10 {
                w.step_hs_vm(&bytes, &[], &[], &[], &[], 7, false);
            }
            assert!(w.hs_vm.cinematic_active && w.hs_vm.letterbox && w.hs_vm.camera_control,
                "a10 mission_a10 startup must launch real x10 letterboxed intro cutscene!");

            // Press Start to skip intro cutscene -> restores Cryo Bay spawn & wakes tutorial_setup/mission_bsp!
            w.step_hs_vm(&bytes, &[], &[], &[], &[], 7, true);
            assert!(!w.hs_vm.cinematic_active && !w.hs_vm.camera_control, "Start skip must exit x10 cutscene");

            let prop_bytes = std::fs::read("<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/a10/props.hpak").unwrap_or_default();
            let obj_names = pack_format::prop_pack::parse_prop_header(&prop_bytes)
                .map(|h| pack_format::prop_pack::prop_names(&prop_bytes, h))
                .unwrap_or(&[]);
            let sa_bytes = std::fs::read("<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/a10/script_audio.hpak").unwrap_or_default();
            let sa_entries = pack_format::parse_script_audio_header(&sa_bytes).map(|(_, e)| e).unwrap_or(&[]);

            // Step 900 ticks through Cryo Bay tutorial: verify Welcome Back Sir voice + Look Left/Right/Up/Down + Action exit!
            let h_welcome = pack_format::prop_pack::fnv1a_lower(b"sound\\dialog\\a10\\a10_010_cryotech");
            let h_casket = pack_format::prop_pack::fnv1a_lower(b"sound\\dialog\\a10\\a10_011_cryoassist");
            let h_look_vo = pack_format::prop_pack::fnv1a_lower(b"sound\\dialog\\a10\\a10_040_cryotech");
            let mut saw_casket = false;
            let mut saw_welcome = false;
            let mut saw_look_vo = false;
            let mut saw_look_prompt = false;
            let mut saw_action_prompt = false;
            let mut last_help = std::string::String::new();
            for t in 0..1400 {
                if t == 570 { w.hs_vm.record_player_input(0.1, 0.0, false, false, false, false, false); }
                if t == 590 { w.hs_vm.record_player_input(-0.1, 0.0, false, false, false, false, false); }
                if t == 610 { w.hs_vm.record_player_input(0.0, 0.1, false, false, false, false, false); }
                if t == 630 { w.hs_vm.record_player_input(0.0, -0.1, false, false, false, false, false); }
                if t == 1150 || t == 1250 || t == 1350 { w.hs_vm.record_player_input(0.0, 0.0, false, false, true, false, false); }
                let acts = w.step_hs_vm_with_assets(&bytes, &[], &[], &[], &[], obj_names, &[], sa_entries, 16, false);
                for di in 0..acts.play_dialog_count {
                    let dh = acts.play_dialog_hashes[di];
                    if dh == h_casket { saw_casket = true; std::println!("t={} DIALOG: a10_011_cryoassist (Unsealing casket)", t); }
                    if dh == h_welcome { saw_welcome = true; std::println!("t={} DIALOG: a10_010_cryotech (Welcome back, sir!)", t); }
                    if dh == h_look_vo { saw_look_vo = true; std::println!("t={} DIALOG: a10_040_cryotech (Look targeting)", t); }
                }
                let ht = w.hs_vm.help_str();
                if w.hs_vm.show_help_text && !ht.is_empty() && ht != last_help.as_str() {
                    std::println!("t={} HELP: {}", t, ht);
                    if ht.contains("look") { saw_look_prompt = true; }
                    if ht.contains("cryo-tube") { saw_action_prompt = true; }
                    last_help = std::string::String::from(ht);
                }
            }
            std::println!("a10 tutorial summary: casket={} welcome={} look_vo={} look_prompt={} action_prompt={} title='{}' obj='{}'",
                saw_casket, saw_welcome, saw_look_vo, saw_look_prompt, saw_action_prompt, w.hs_vm.title_str(), w.hs_vm.objective_str());
            assert!(saw_casket, "a10 tutorial must play a10_011_cryoassist");
            assert!(saw_welcome, "a10 tutorial must play iconic 'Welcome back, sir!' (a10_010_cryotech)");
            assert!(saw_look_vo && saw_look_prompt, "a10 tutorial must run visual look up/down/left/right prompt");
            assert!(w.hs_vm.ticks_executed >= 250);
        }

        let a30_path = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/a30/scripts.hpak";
        if let Ok(bytes) = std::fs::read(a30_path) {
            let mut w = World::new([31.65, -103.46, 58.71], 1.65);
            assert!(w.load_script_pack(&bytes), "a30/scripts.hpak must load cleanly");
            assert!(w.hs_vm.thread_count >= 100);

            // Step 120 ticks -> cutscene_intro plays camera_set intro_1/intro_2 + sets "Flawless Cowboy" title!
            for _ in 0..120 {
                w.step_hs_vm(&bytes, &[], &[], &[], &[], 2, false);
            }
            assert!(w.hs_vm.cinematic_active && w.hs_vm.camera_control, "a30 must run cutscene_intro");
            assert_eq!(w.hs_vm.title_str(), "Flawless Cowboy", "a30 intro must set retail chapter title");

            // Press Start to skip intro -> fades in from white -> walks out of lz_lifeboat -> mission_lz wakes!
            w.step_hs_vm(&bytes, &[], &[], &[], &[], 2, true);
            for _ in 0..220 {
                w.step_hs_vm(&bytes, &[], &[], &[], &[], 2, false);
            }
            // Move player cleanly out of the crashed Bumblebee escape pod into valley
            w.bipeds[0].pos = [31.0, -96.0, 58.5];
            for _ in 0..40 {
                w.step_hs_vm(&bytes, &[], &[], &[], &[], 2, false);
            }
            assert!(!w.hs_vm.cinematic_active && w.hs_vm.input_enabled && w.hs_vm.show_hud,
                "a30 must transition cleanly from intro cutscene to live valley gameplay");
        }
    }
}


#[cfg(test)]
mod tier2_opence_parity_tests {
    use super::*;
    use crate::collision::{make_collision_tri, CollisionWorld};

    #[test]
    fn tier2_shield_stun_180_tick_chip_reset() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.bipeds[0].apply_damage(20.0);
        assert_eq!(w.bipeds[0].shield_delay_ticks, 180, "OpenCE shield stun must be 180 ticks (6.0s)");
        for _ in 0..100 {
            w.tick_controls(ControlValues::default(), &[]);
        }
        assert_eq!(w.bipeds[0].shield_delay_ticks, 80);
        assert_eq!(w.bipeds[0].shield, 55.0, "Shield must not recharge during stun");
        // 1.0 chip damage resets full 180-tick stun!
        w.bipeds[0].apply_damage(1.0);
        assert_eq!(w.bipeds[0].shield_delay_ticks, 180, "Any chip damage must reset stun to 180 ticks");
    }

    #[test]
    fn tier2_pistol_headshot_and_jackal_shield_and_plasma_emp() {
        // 1. M6D Pistol headshot 1-shots unshielded enemy!
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.psp_aim_assist_override = false;
        w.aim_assist_mode = controls::AimAssistMode::Off;
        let ei = w.spawn_ai_actor(3, TEAM_COVENANT, 3, [5.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.bipeds[ei].shield = 0.0;
        w.bipeds[ei].health = 75.0;
        w.bipeds[0].active_weapon = 1; // M6D Pistol
        // Player eye is at z=0.62, enemy head_z is at 0.50 -> aim horizontal hits z=0.62 >= 0.50!
        let mut fire = ControlValues::default();
        fire.fire = true;
        w.tick_controls(fire, &[]);
        assert!(w.bipeds[ei].health <= 0.0, "Unshielded M6D Pistol headshot must be instant 1-shot kill");

        // 2. Jackal physical front shield blocks kinetic body shot!
        let mut w2 = World::new([0.0, 0.0, 0.0], 0.0);
        w2.psp_aim_assist_override = false;
        w2.aim_assist_mode = controls::AimAssistMode::Off;
        let ji = w2.spawn_ai_actor(4, TEAM_COVENANT, 4, [5.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w2.ai[ji].actor_kind = ai::ACTOR_JACKAL;
        w2.bipeds[ji].shield = 50.0;
        w2.bipeds[ji].health = 50.0;
        // Aim slightly down at chest (z ~ 0.35 < head_z 0.50)
        w2.bipeds[0].pitch = -0.055;
        w2.bipeds[0].active_weapon = 0; // Assault Rifle
        w2.tick_controls(fire, &[]);
        assert!(w2.bipeds[ji].health == 50.0 && w2.bipeds[ji].shield > 45.0,
            "Jackal front shield must deflect kinetic AR body shot (shield={}, hp={})",
            w2.bipeds[ji].shield, w2.bipeds[ji].health);

        // 3. Plasma Pistol EMP overcharge strips 100% of Elite shield in 1 hit & overheats!
        let mut w3 = World::new([0.0, 0.0, 0.0], 0.0);
        let eli = w3.spawn_ai_actor(2, TEAM_COVENANT, 2, [5.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w3.bipeds[eli].shield = 100.0;
        w3.bipeds[eli].max_shield = 100.0;
        w3.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::PlasmaPistol, mag_ammo: 100, reserve_ammo: 0 };
        w3.bipeds[0].active_weapon = 0;
        // Hold trigger for 22 ticks to build full EMP charge
        for _ in 0..22 {
            w3.tick_controls(fire, &[]);
        }
        assert!(w3.bipeds[0].plasma_charge >= 0.65);
        // Release trigger -> fires EMP overcharge!
        w3.tick_controls(ControlValues::default(), &[]);
        assert_eq!(w3.bipeds[eli].shield, 0.0, "Plasma Pistol EMP must strip 100% of enemy shields in 1 hit");
        assert!(w3.bipeds[0].plasma_overheated, "EMP release must overheat Plasma Pistol");

        // 4. Halo CE Hunter: front armor deflects M6D Pistol, exposed orange back is 1-shot M6D kill!
        let mut wh = World::new([0.0, 0.0, 0.0], 0.0);
        wh.psp_aim_assist_override = false;
        wh.aim_assist_mode = controls::AimAssistMode::Off;
        let hi = wh.spawn_ai_actor(ai::ACTOR_HUNTER, TEAM_COVENANT, 3, [5.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        wh.bipeds[0].active_weapon = 1; // M6D Pistol
        let hp0 = wh.bipeds[hi].health;
        wh.tick_controls(fire, &[]);
        assert!(wh.bipeds[hi].health > hp0 - 15.0, "Hunter heavy front armor must deflect frontal pistol shot");
        // Turn Hunter away (yaw = 0 -> back faces player at origin) -> 1-shot M6D Pistol kill!
        wh.bipeds[hi].yaw = 0.0;
        wh.bipeds[0].fire_cooldown = 0;
        wh.tick_controls(fire, &[]);
        assert!(wh.bipeds[hi].health <= 0.0, "M6D Pistol shot to Hunter exposed orange back must 1-shot kill!");
    }

    #[test]
    fn tier2_safe_checkpoint_c1_c5_and_breakable_glass_and_ladder() {
        // 1. OpenCE C1-C5 safe checkpoint waits 3 consecutive 10-tick safe intervals (blocked by close enemy)
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.bipeds[0].on_ground = true;
        let ei = w.spawn_ai_actor(3, TEAM_COVENANT, 3, [1.5, 0.0, 0.0], 0.0, 0, 0).unwrap();
        w.script_vm.request_game_save(false, false);
        for _ in 0..35 {
            w.tick_controls(ControlValues::default(), &[]);
        }
        assert!(!w.script_vm.pending_checkpoint, "Unsafe close enemy must block checkpoint");
        // Move enemy far away -> 3 consecutive 10-tick safe checks commit checkpoint!
        w.bipeds[ei].pos = [20.0, 0.0, 0.0];
        for _ in 0..40 {
            w.tick_controls(ControlValues::default(), &[]);
        }
        assert!(w.script_vm.pending_checkpoint, "3 consecutive safe checks must commit checkpoint");

        // 2. Breakable glass shatters on shot & becomes passable!
        let mut glass_tri = make_collision_tri([3.0, -2.0, 0.0], [3.0, -2.0, 2.0], [3.0, 2.0, 2.0]);
        glass_tri.flags = pack_format::COL_FLAG_BREAKABLE;
        let mut glass_tri2 = make_collision_tri([3.0, -2.0, 0.0], [3.0, 2.0, 2.0], [3.0, 2.0, 0.0]);
        glass_tri2.flags = pack_format::COL_FLAG_BREAKABLE;
        let tris = [glass_tri, glass_tri2];
        let mut wg = World::new([0.0, 0.0, 0.0], 0.0);
        let mut fire = ControlValues::default();
        fire.fire = true;
        wg.tick_controls(fire, &tris);
        assert!(wg.broken_glass_count >= 1, "Shooting COL_FLAG_BREAKABLE glass must shatter it");
        let cw = CollisionWorld::from_flat(&tris)
            .with_broken_glass(&wg.broken_glass[..wg.broken_glass_count as usize]);
        assert!(collision::raycast_world([0.0, 0.0, 0.62], [1.0, 0.0, 0.0], 5.0, cw).is_none(),
            "Shattered glass triangles must no longer block rays or movement");

        // 3. Climbable ladder lets player ascend vertically!
        let mut lad1 = make_collision_tri([0.35, -1.0, 0.0], [0.35, -1.0, 4.0], [0.35, 1.0, 4.0]);
        lad1.flags = pack_format::COL_FLAG_CLIMBABLE;
        let mut lad2 = make_collision_tri([0.35, -1.0, 0.0], [0.35, 1.0, 4.0], [0.35, 1.0, 0.0]);
        lad2.flags = pack_format::COL_FLAG_CLIMBABLE;
        let floor = make_collision_tri([-5.0, -5.0, 0.0], [5.0, -5.0, 0.0], [5.0, 5.0, 0.0]);
        let floor2 = make_collision_tri([-5.0, -5.0, 0.0], [5.0, 5.0, 0.0], [-5.0, 5.0, 0.0]);
        let ltris = [floor, floor2, lad1, lad2];
        let mut wl = World::new([0.1, 0.0, 0.0], 0.0);
        let mut climb = ControlValues::default();
        climb.move_forward = 1.0;
        for _ in 0..10 {
            wl.tick_controls(climb, &ltris);
        }
        assert!(wl.bipeds[0].pos[2] > 0.4, "Pushing forward into COL_FLAG_CLIMBABLE ladder must ascend (z={})", wl.bipeds[0].pos[2]);

        // 4. Explosion camera shake produces deterministic non-zero offset & decays cleanly!
        let mut ws = World::new([0.0, 0.0, 0.0], 0.0);
        ws.hs_vm.add_explosion_shake(1.0);
        assert!(ws.hs_vm.shake_intensity >= 0.99);
    }

    #[test]
    fn tier3_a10_x10_cutscene_parity_trace() {
        extern crate std;
        let sc_path = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/a10/scripts.hpak";
        let pr_path = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/a10/props.hpak";
        let sa_path = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/a10/script_audio.hpak";
        let Ok(bytes) = std::fs::read(sc_path) else { return };
        let prop_bytes = std::fs::read(pr_path).unwrap_or_default();
        let sa_bytes = std::fs::read(sa_path).unwrap_or_default();
        let obj_names = pack_format::prop_pack::parse_prop_header(&prop_bytes)
            .map(|h| pack_format::prop_pack::prop_names(&prop_bytes, h))
            .unwrap_or(&[]);
        let sa_entries = pack_format::parse_script_audio_header(&sa_bytes).map(|(_, e)| e).unwrap_or(&[]);

        let find_name = |want: &str| -> Option<u16> {
            for (i, on) in obj_names.iter().enumerate() {
                let end = on.name.iter().position(|&b| b == 0).unwrap_or(on.name.len());
                if core::str::from_utf8(&on.name[..end]).unwrap_or("").eq_ignore_ascii_case(want) {
                    return Some(i as u16);
                }
            }
            None
        };
        let id_keyes = find_name("keyes_x10");
        let id_cortana = find_name("cortana_x10");
        let id_johnson = find_name("johnson");
        let id_hog1 = find_name("x10_warthog_1");
        let id_hog1a = find_name("x10_warthog_1a");
        std::println!("IDs: keyes={:?} cortana={:?} johnson={:?} hog1={:?} hog1a={:?}", id_keyes, id_cortana, id_johnson, id_hog1, id_hog1a);

        let mut w = World::new([-55.43, 0.80, 0.0], 0.01);
        assert!(w.load_script_pack(&bytes));
        let mut cur_bsp = 0u16;
        let mut last_cam = [999.0f32; 3];
        let mut last_k_anim = u16::MAX;
        let mut last_k_rec = u16::MAX;
        let mut last_c_created = false;
        let mut last_c_anim = u16::MAX;
        let mut last_h1_created = false;

        for t in 0..7000u32 {
            let acts = w.step_hs_vm_with_assets(&bytes, &[], &[], &[], &[], obj_names, &[], sa_entries, 9, false);
            if let Some(nb) = acts.switch_bsp {
                cur_bsp = nb;
                std::println!("t={:4} ({:5.1}s) SWITCH_BSP -> bsp{}", t, t as f32 / 30.0, cur_bsp);
            }
            let cp = w.hs_vm.cam_pos;
            if (cp[0]-last_cam[0]).abs() + (cp[1]-last_cam[1]).abs() + (cp[2]-last_cam[2]).abs() > 0.25 {
                if t % 15 == 0 || (cp[0]-last_cam[0]).abs() > 2.0 {
                    std::println!(
                        "t={:4} ({:5.1}s) bsp{} CAM pos=({:6.2},{:6.2},{:6.2}) ypr_deg=({:6.1},{:5.1},{:5.1}) fov={:.1}",
                        t, t as f32 / 30.0, cur_bsp, cp[0], cp[1], cp[2],
                        w.hs_vm.cam_orient[0].to_degrees(),
                        w.hs_vm.cam_orient[1].to_degrees(),
                        w.hs_vm.cam_orient[2].to_degrees(),
                        w.hs_vm.cam_fov,
                    );
                }
                last_cam = cp;
            }
            if let Some(kid) = id_keyes {
                if let Some(ov) = w.hs_vm.get_obj_override(kid) {
                    if ov.cut_anim_idx != last_k_anim || ov.rec_anim_idx != last_k_rec {
                        std::println!(
                            "t={:4} KEYES pos=({:.2},{:.2},{:.2}) rec_d=({:.2},{:.2},{:.2}) yaw={:.1}deg anim_mode={} cut_idx={} rec_idx={} mov={}",
                            t, ov.pos[0], ov.pos[1], ov.pos[2], ov.rec_delta[0], ov.rec_delta[1], ov.rec_delta[2],
                            ov.yaw.to_degrees(), ov.anim_mode, ov.cut_anim_idx, ov.rec_anim_idx, ov.is_moving
                        );
                        last_k_anim = ov.cut_anim_idx;
                        last_k_rec = ov.rec_anim_idx;
                    }
                }
            }
            if let Some(cid) = id_cortana {
                let cr = w.hs_vm.is_object_created(cid);
                let ca = w.hs_vm.get_obj_override(cid).map_or(u16::MAX, |o| o.cut_anim_idx);
                if cr != last_c_created || ca != last_c_anim {
                    let ov = w.hs_vm.get_obj_override(cid);
                    std::println!("t={:4} CORTANA created={} ov={:?}", t, cr, ov.map(|o| (o.has_pos, o.pos, o.cut_anim_idx, o.anim_mode)));
                    last_c_created = cr;
                    last_c_anim = ca;
                }
            }
            if let Some(hid) = id_hog1 {
                let cr = w.hs_vm.is_object_created(hid);
                if cr != last_h1_created {
                    std::println!("t={:4} WARTHOG_1 created={} bsp={}", t, cr, cur_bsp);
                    last_h1_created = cr;
                }
            }
            if t >= 1440 && t <= 2520 && t % 120 == 0 {
                let vid = t / 120;
                let ko = id_keyes.and_then(|id| w.hs_vm.get_obj_override(id));
                let co = id_cortana.map(|id| (w.hs_vm.is_object_created(id), w.hs_vm.get_obj_override(id)));
                std::println!(
                    "=== vid_{:03} (t={:4}, bsp{}) cam=({:.2},{:.2},{:.2}) ypr=({:.1},{:.1},{:.1}) ===",
                    vid, t, cur_bsp, cp[0], cp[1], cp[2],
                    w.hs_vm.cam_orient[0].to_degrees(), w.hs_vm.cam_orient[1].to_degrees(), w.hs_vm.cam_orient[2].to_degrees()
                );
                if let Some(o) = ko {
                    std::println!("   keyes_x10: has_pos={} pos=({:.2},{:.2},{:.2}) rec_d=({:.2},{:.2},{:.2}) yaw={:.1} anim_mode={} cut_idx={} cut_t={} rec={} mov={}",
                        o.has_pos, o.pos[0], o.pos[1], o.pos[2], o.rec_delta[0], o.rec_delta[1], o.rec_delta[2],
                        o.yaw.to_degrees(), o.anim_mode, o.cut_anim_idx, o.cut_anim_tick, o.rec_anim_idx, o.is_moving);
                }
                if let Some((cc, cov)) = co {
                    std::println!("   cortana_x10: created={} ov={:?}", cc, cov.map(|o| (o.has_pos, o.pos, o.cut_anim_idx)));
                }
            }
            if t > 500 && !w.hs_vm.cinematic_active && !w.hs_vm.camera_control {
                std::println!("t={:4} ({:5.1}s) X10 CUTSCENE ENDED! bsp={}", t, t as f32 / 30.0, cur_bsp);
                break;
            }
        }
    }
    #[test]
    fn parity_8_bugs_a10_and_a30_verification() {
        extern crate std;
        let base = std::env::var("HALO_TEST_PACKS").unwrap_or_else(|_| {
            std::format!("{}/.config/ppsspp/PSP/GAME/HALO/packs", std::env::var("HOME").unwrap())
        });
        if !std::path::Path::new(&std::format!("{}/a10/scripts.hpak", base)).exists() {
            return;
        }

        // ---- PART A: a10 (Bugs 1, 2, 3, 7, 8) ----
        let a10_sc = std::fs::read(std::format!("{}/a10/scripts.hpak", base)).expect("a10 scripts.hpak");
        let a10_pr = std::fs::read(std::format!("{}/a10/props.hpak", base)).expect("a10 props.hpak");
        let a10_sh = std::fs::read(std::format!("{}/a10/shared.hpak", base)).expect("a10 shared.hpak");
        let a10_sa = std::fs::read(std::format!("{}/a10/script_audio.hpak", base)).expect("a10 script_audio.hpak");

        let phdr = pack_format::prop_pack::parse_prop_header(&a10_pr).expect("a10 prop hdr");
        let obj_names = pack_format::prop_pack::prop_names(&a10_pr, phdr);
        let prop_pls = pack_format::prop_pack::prop_placements(&a10_pr, phdr);
        let prop_mdls = pack_format::prop_pack::prop_models(&a10_pr, phdr);
        let shdr = pack_format::parse_shared_header(&a10_sh).expect("a10 shared hdr");
        let (encs, squads, spawns, fps) = pack_format::shared_encounters(&a10_sh, shdr).expect("a10 encs");
        let sa_entries = pack_format::parse_script_audio_header(&a10_sa).map(|(_, e)| e).unwrap_or(&[]);

        // Verify mouth_data cooked into a10 scripts.hpak + jaw cooked into captain & cortana models!
        let sc_hdr = pack_format::script_pack::parse_script_header(&a10_sc).expect("a10 sc hdr");
        let mclips = pack_format::script_pack::script_mouth_clips(&a10_sc, sc_hdr);
        assert!(mclips.len() >= 20, "Expected retail snd! mouth_data clips in a10 scripts.hpak, got {}", mclips.len());

        let find_name = |names: &[pack_format::prop_pack::PackObjectName], want: &str| -> u16 {
            for (i, on) in names.iter().enumerate() {
                let end = on.name.iter().position(|&b| b == 0).unwrap_or(on.name.len());
                if core::str::from_utf8(&on.name[..end]).unwrap_or("").eq_ignore_ascii_case(want) {
                    return i as u16;
                }
            }
            panic!("missing object_name {}", want);
        };
        let id_keyes = find_name(obj_names, "keyes_x10");
        let id_cortana = find_name(obj_names, "cortana_x10");
        let id_johnson = find_name(obj_names, "johnson");
        let id_cryo1 = find_name(obj_names, "cryotube_1");

        // Check captain & cortana have has_jaw == 1
        let keyes_pl = prop_pls.iter().find(|p| p.name_index == id_keyes as i16).expect("keyes_x10 pl");
        assert_eq!(prop_mdls[keyes_pl.model_index as usize].has_jaw, 1, "Keyes model must have cooked jawbone!");
        let cort_pl = prop_pls.iter().find(|p| p.name_index == id_cortana as i16).expect("cortana_x10 pl");
        assert_eq!(prop_mdls[cort_pl.model_index as usize].has_jaw, 1, "Cortana model must have cooked jawbone!");

        let mut w = World::new([-55.43, 0.80, 0.0], 0.01);
        assert!(w.load_script_pack(&a10_sc));
        let mut max_keyes_mouth = 0.0f32;
        let mut max_cortana_mouth = 0.0f32;
        let mut max_near_clip_override_seen = false;
        let mut saw_cortana = false;
        let mut saw_cryotube_seated = false;
        let mut saw_cryotube_opened = false;
        let mut saw_crewman_model = false;
        let mut johnson_max_dist = 0.0f32;
        let check_gaits = prop_mdls[keyes_pl.model_index as usize].motion_page != 0;
        let id_runner = find_name(obj_names, "grunt_1");
        let id_jeep = find_name(obj_names, "x10_warthog_1");
        let mut walk_ticks = [0u32; 2];
        let mut direct_ticks = 0u32;
        let mut runner_hit_shot = false;

        for t in 0..9500u32 {
            let _acts = w.step_hs_vm_with_motion(&a10_sc, encs, squads, spawns, fps, obj_names, prop_pls, &a10_pr, sa_entries, 16, false);
            // The tracking shot looks away from the formation's initial
            // positions, so a shortened pep_run leaves only floor in view.
            if check_gaits && (4520..=5250).contains(&t) {
                if let Some(ho) = w.hs_vm.get_obj_override(id_jeep) {
                    if ho.rec_anim_idx != u16::MAX && ho.has_pos {
                        assert!((ho.pos[2] - 1.31).abs() < 0.05, "ground recording changed altitude at t={t}: {:?}", ho.pos);
                    }
                }
                if let Some((pos, _)) = w.hs_vm.resolve_obj_world_pose(id_runner, prop_pls) {
                    if (-26.1..-25.8).contains(&pos[0]) {
                        runner_hit_shot = true;
                    }
                }
            }
            for (i, id) in [id_keyes, id_johnson].iter().copied().enumerate() {
                if let Some(o) = w.hs_vm.get_obj_override(id) {
                    if o.is_moving && !o.seated && o.cut_anim_idx == u16::MAX
                        && (!check_gaits || o.anim_mode == hs_vm::HS_ANIM_WALK)
                    {
                        walk_ticks[i] += 1;
                    }
                    if o.anim_mode == hs_vm::HS_ANIM_CUSTOM_DIRECT && o.cut_anim_idx != u16::MAX {
                        direct_ticks += 1;
                    }
                }
            }
            if let Some(ko) = w.hs_vm.get_obj_override(id_keyes) {
                if ko.mouth_aperture > max_keyes_mouth { max_keyes_mouth = ko.mouth_aperture; }
            }
            if w.hs_vm.is_object_created(id_cortana) {
                saw_cortana = true;
                if let Some(co) = w.hs_vm.get_obj_override(id_cortana) {
                    if co.mouth_aperture > max_cortana_mouth { max_cortana_mouth = co.mouth_aperture; }
                }
            }
            if w.hs_vm.near_clip_override > 0.0 && w.hs_vm.near_clip_override <= 0.02 {
                max_near_clip_override_seen = true;
            }
            if let Some(jo) = w.hs_vm.get_obj_override(id_johnson) {
                if jo.has_pos {
                    let dx = jo.pos[0] - (-23.64);
                    let dy = jo.pos[1] - 2.46;
                    let d = (dx * dx + dy * dy).sqrt();
                    if d > johnson_max_dist { johnson_max_dist = d; }
                }
            }
            if w.hs_vm.player_in_cryotube && w.hs_vm.cryotube_name_idx == id_cryo1 as i16 {
                if !saw_cryotube_seated { std::println!("  t={} cryo_seated=true!", t); }
                saw_cryotube_seated = true;
            }
            if let Some(co) = w.hs_vm.get_obj_override(id_cryo1) {
                if co.open_target > 0.5 { saw_cryotube_opened = true; }
            }
            for b in &w.bipeds {
                if b.active && !b.is_player && b.model_id == 10 {
                    saw_crewman_model = true;
                }
            }
            if saw_cryotube_opened && saw_crewman_model && t > 6700 {
                break;
            }
        }
        assert!(walk_ticks.iter().all(|&n| n >= 30), "both bridge and hangar need a full walking cycle");
        assert!(direct_ticks > 0, "x10 must include unblended scripted animations");
        std::println!("A10 MOTION Keyes={} Johnson={} direct={}", walk_ticks[0], walk_ticks[1], direct_ticks);
        std::println!(
            "A10 PARITY: mouth_clips={} keyes_mouth={:.2} cortana_seen={} cortana_mouth={:.2} near_clip={} johnson_max_d={:.2} cryo_seated={} cryo_open={} crewman_model={}",
            mclips.len(), max_keyes_mouth, saw_cortana, max_cortana_mouth, max_near_clip_override_seen,
            johnson_max_dist, saw_cryotube_seated, saw_cryotube_opened, saw_crewman_model
        );
        assert!(max_keyes_mouth > 0.35, "Bug 1: Keyes mouth_aperture never moved! ({})", max_keyes_mouth);
        assert!(!check_gaits || runner_hit_shot, "a10 hangar pep_run runner must cross (-26.1..-25.8) during hangar tracking shot!");
        assert!(saw_cortana && max_cortana_mouth > 0.35, "Bug 2: Cortana not created or silent!");
        assert!(max_near_clip_override_seen, "Bug 2: cinematic_set_near_clip_distance 0.01 not applied!");
        assert!(johnson_max_dist < 8.5, "Bug 3: Johnson rocketed too far ({:.2} wu)!", johnson_max_dist);
        assert!(saw_crewman_model, "Bug 7: Cryo Bay tutorial techs did not spawn with Crewman model (id 10)!");
        assert!(saw_cryotube_seated && saw_cryotube_opened, "Bug 8: Player not seated in cryotube_1 or door never opened!");

        // ---- PART B: a30 (Bugs 4, 5, 6) ----
        let a30_sc = std::fs::read(std::format!("{}/a30/scripts.hpak", base)).expect("a30 scripts.hpak");
        let a30_pr = std::fs::read(std::format!("{}/a30/props.hpak", base)).expect("a30 props.hpak");
        let a30_sh = std::fs::read(std::format!("{}/a30/shared.hpak", base)).expect("a30 shared.hpak");
        let a30_sa = std::fs::read(std::format!("{}/a30/script_audio.hpak", base)).expect("a30 script_audio.hpak");

        let phdr30 = pack_format::prop_pack::parse_prop_header(&a30_pr).expect("a30 prop hdr");
        let names30 = pack_format::prop_pack::prop_names(&a30_pr, phdr30);
        let pls30 = pack_format::prop_pack::prop_placements(&a30_pr, phdr30);
        let shdr30 = pack_format::parse_shared_header(&a30_sh).expect("a30 shared hdr");
        let (encs30, squads30, spawns30, fps30) = pack_format::shared_encounters(&a30_sh, shdr30).expect("a30 encs");
        let sa30 = pack_format::parse_script_audio_header(&a30_sa).map(|(_, e)| e).unwrap_or(&[]);

        let id_lz_cship = find_name(names30, "lz_cship");
        let id_chief30 = find_name(names30, "chief");

        let mut w30 = World::new([31.65, -103.46, 58.71], 1.655);
        assert!(w30.load_script_pack(&a30_sc));
        let mut saw_fp_chief = false;
        let mut saw_lz_cship = false;
        let mut saw_cship_open = false;
        let mut saw_cship_descend = false;
        let mut cship_z_max = -999.0f32;
        let mut cship_z_min = 999.0f32;
        let mut max_a30_enemies = 0usize;
        let mut peak_riders = 0;
        let mut unloads = 0;
        let bsp = std::fs::read(std::format!("{base}/a30/bsp0.hpak")).unwrap();
        let (ch, cells, ground) = pack_format::pack_collision(&bsp, pack_format::validate_bsp(&bsp).unwrap()).unwrap();
        let collision = collision::CollisionWorld::from_pack(ch, cells, ground).with_props(&a30_pr, 1);
        let mut walked_out = false;

        for _t in 0..5500u32 {
            // Once cutscene ends, walk Master Chief out of lz_lifeboat across lz_bridge so retail mission_lz triggers!
            if !w30.hs_vm.cinematic_active && !w30.hs_vm.camera_control && !walked_out {
                walked_out = true;
                let pi = w30.player_index; w30.bipeds[pi].pos = [12.0, -98.0, 58.0];
            }
            let _acts = w30.step_hs_vm_with_assets(&a30_sc, encs30, squads30, spawns30, fps30, names30, pls30, sa30, 16, false);
            w30.snap_hs_bipeds_and_riders(&collision, &a30_sc, pls30);
            let riders = w30.bipeds.iter().filter(|b|
                b.active && b.riding_obj_name_idx == id_lz_cship as i16
            ).count();
            peak_riders = peak_riders.max(riders);
            for cmd in &_acts.ai_cmds[.._acts.ai_cmd_count] {
                if let hs_vm::HsAiCmdKind::UnloadFromDropship { obj_name_idx, pos } = cmd.kind {
                    if obj_name_idx != id_lz_cship { continue; }
                    if unloads == 0 {
                        let floor = collision::raycast([pos[0], pos[1], 100.0], [0.0, 0.0, -1.0], 120.0, ground)
                            .map(|hit| 100.0 - hit.t).expect("landing over a gap in the BSP");
                        std::println!("a30 first unload t={_t} pos={pos:?} floor={floor} peak_riders={peak_riders}");
                        assert!(pos[2] > floor, "landing must not release passengers below the cliff");
                    }
                    unloads += 1;
                }
            }
            if w30.hs_vm.cam_fp_obj == id_chief30 as i16 && w30.hs_vm.camera_control {
                saw_fp_chief = true;
            }
            if w30.hs_vm.is_object_created(id_lz_cship) {
                saw_lz_cship = true;
                if let Some((p, _)) = w30.hs_vm.resolve_obj_world_pose(id_lz_cship, pls30) {
                    if p[2] > cship_z_max { cship_z_max = p[2]; }
                    if p[2] < cship_z_min { cship_z_min = p[2]; }
                }
                if let Some(co) = w30.hs_vm.get_obj_override(id_lz_cship) {
                    if co.open_target > 0.5 { saw_cship_open = true; }
                    if co.vel[2] < -0.01 { saw_cship_descend = true; }
                }
            }
            let en = w30.bipeds.iter().filter(|b| b.active && !b.is_player && b.team == 1 && b.riding_obj_name_idx < 0).count();
            if en > max_a30_enemies { max_a30_enemies = en; }
            if saw_fp_chief && saw_lz_cship && saw_cship_open && max_a30_enemies >= 4 {
                break;
            }
        }
        std::println!(
            "A30 PARITY: fp_chief={} lz_cship={} cship_open={} cship_descend={} cship_z=[{:.1}..{:.1}] unloaded_enemies={}",
            saw_fp_chief, saw_lz_cship, saw_cship_open, saw_cship_descend, cship_z_min, cship_z_max, max_a30_enemies
        );
        assert!(saw_fp_chief, "Bug 6: a30 intro cutscene never entered camera_set_first_person chief!");
        assert!(saw_lz_cship, "Bug 5: a30 lz_cship never spawned!");
        assert!(saw_cship_descend, "Bug 5: a30 lz_cship never descended!");
        assert!(saw_cship_open, "Bug 5: a30 lz_cship bay doors never opened!");
        if squads30.iter().all(|s| s.has_group_data == 1) {
            assert_eq!(peak_riders, 7, "Normal lz_search platoon 0 has seven passengers");
            assert!(unloads >= 4, "Actors outside the requested platoon must not count as unloaded riders");
        }
        assert!(max_a30_enemies >= 4, "Bug 4: a30 Covenant enemies never unloaded/spawned! (got {})", max_a30_enemies);
    }

    #[test]
    fn parity_batch2_a10_cryo_and_fall_verification() {
        extern crate std;
        let base = std::env::var("HALO_TEST_PACKS").unwrap_or_else(|_| {
            std::format!("{}/.config/ppsspp/PSP/GAME/HALO/packs", std::env::var("HOME").unwrap())
        });
        if !std::path::Path::new(&std::format!("{}/a10/scripts.hpak", base)).exists() {
            return;
        }
        let a10_sc = std::fs::read(std::format!("{}/a10/scripts.hpak", base)).expect("a10 scripts.hpak");
        let a10_pr = std::fs::read(std::format!("{}/a10/props.hpak", base)).expect("a10 props.hpak");
        let a10_sh = std::fs::read(std::format!("{}/a10/shared.hpak", base)).expect("a10 shared.hpak");
        let a10_sa = std::fs::read(std::format!("{}/a10/script_audio.hpak", base)).expect("a10 script_audio.hpak");
        let a10_bsp = std::fs::read(std::format!("{}/a10/bsp0.hpak", base)).expect("a10 bsp0.hpak");

        let phdr = pack_format::prop_pack::parse_prop_header(&a10_pr).expect("a10 prop hdr");
        let obj_names = pack_format::prop_pack::prop_names(&a10_pr, phdr);
        let prop_pls = pack_format::prop_pack::prop_placements(&a10_pr, phdr);
        let shdr = pack_format::parse_shared_header(&a10_sh).expect("a10 shared hdr");
        let (encs, squads, spawns, fps) = pack_format::shared_encounters(&a10_sh, shdr).expect("a10 encs");
        let sa_entries = pack_format::parse_script_audio_header(&a10_sa).map(|(_, e)| e).unwrap_or(&[]);
        let sc_hdr = pack_format::script_pack::parse_script_header(&a10_sc).expect("a10 sc hdr");
        let hmt = pack_format::script_pack::script_hud_messages(&a10_sc, sc_hdr);

        fn hmt_str(m: &pack_format::script_pack::PackHudMessage) -> &str {
            let end = m.text.iter().position(|&b| b == 0).unwrap_or(m.text.len());
            core::str::from_utf8(&m.text[..end]).unwrap_or("")
        }
        let inv_msg = hmt.iter().find(|m| hmt_str(m).contains("inverted")).expect("invert msg");
        let inv_s = hmt_str(inv_msg);
        std::println!("INV_MSG (len={}): {}", inv_s.len(), inv_s);
        assert!(inv_s.len() > 68, "Invert-look prompt still truncated: {}", inv_s);

        let find_name = |want: &str| -> u16 {
            for (i, on) in obj_names.iter().enumerate() {
                let end = on.name.iter().position(|&b| b == 0).unwrap_or(on.name.len());
                if core::str::from_utf8(&on.name[..end]).unwrap_or("").eq_ignore_ascii_case(want) {
                    return i as u16;
                }
            }
            u16::MAX
        };
        let id_asst = find_name("assistant");
        let id_tech = find_name("technician");
        let id_c1 = find_name("casket_1");
        let id_c2 = find_name("casket_2");

        let mut w = World::new([-55.43, 0.80, 0.0], 0.01);
        assert!(w.load_script_pack(&a10_sc));
        w.load_props_pack(&a10_pr, true);

        // 1. Verify unarmed Cryo Bay tutorial starting profile (no weapon, no ammo, no grenades)
        assert!(w.fp_weapon.unarmed, "a10 tutorial must start unarmed!");
        assert_eq!(w.player().weapons[0].mag_ammo, 0);
        assert_eq!(w.player().weapons[0].reserve_ammo, 0);
        assert_eq!(w.player().grenades, 0);

        let bhdr = pack_format::parse_header(&a10_bsp).expect("bsp hdr");
        let col = if let Some((chdr, cells, tris)) = pack_format::pack_collision(&a10_bsp, bhdr) {
            CollisionWorld::from_pack(chdr, cells, tris)
        } else {
            CollisionWorld::EMPTY
        };

        for t in 0..7600u32 {
            let _acts = w.step_hs_vm_with_motion(&a10_sc, encs, squads, spawns, fps, obj_names, prop_pls, &a10_pr, sa_entries, 16, false);
            if t >= 6600 {
                w.step_command_lists(&a10_sc, &[]);
                w.snap_hs_bipeds_and_riders(&col, &a10_sc, prop_pls);
                w.tick_controls_world(crate::controls::ControlValues::default(), col);
                let view = crate::ai::AiViewParams::from_player(&w);
                w.step_ai(col, &[], &[], view, false);
            }
            if t == 6700 || t == 6900 || t == 7100 || t == 7200 || t == 7400 || t == 7550 {
                let p = w.player();
                std::println!(
                    "t={} cin={} cam_ctrl={} cryo={} p=({:.2},{:.2},{:.2}) asst={} tech={} c1={} c2={}",
                    t, w.hs_vm.cinematic_active, w.hs_vm.camera_control, w.hs_vm.player_in_cryotube,
                    p.pos[0], p.pos[1], p.pos[2],
                    w.hs_vm.is_object_created(id_asst), w.hs_vm.is_object_created(id_tech),
                    w.hs_vm.is_object_created(id_c1), w.hs_vm.is_object_created(id_c2),
                );
                for (bi, b) in w.bipeds.iter().enumerate() {
                    if b.active && !b.is_player {
                        std::println!(
                            "   bip[{}] mdl={} team={} hp={:.0} pos=({:.2},{:.2},{:.2}) vel=({:.2},{:.2},{:.2}) cmd_st={} sleep={}",
                            bi, b.model_id, b.team, b.health, b.pos[0], b.pos[1], b.pos[2],
                            b.vel[0], b.vel[1], b.vel[2], b.cmd_status, b.sleeping
                        );
                    }
                }
            }
        }

        // 2. Verify Sam (floor z~0.0) & Tech Officer (upper observation booth z~1.50, y~0.2..0.5) are NOT snapped onto the ceiling!
        let floor_tech = w.bipeds.iter().find(|b| b.active && !b.is_player && b.model_id == 10 && b.pos[2] < 0.4);
        let booth_tech = w.bipeds.iter().find(|b| b.active && !b.is_player && b.model_id == 10 && b.pos[2] > 1.25 && b.pos[2] < 1.75 && b.pos[1].abs() < 0.75);
        assert!(floor_tech.is_some(), "Sam must stand on Cryo Bay floor (z~0.0), not ceiling!");
        assert!(booth_tech.is_some(), "Tech Officer must stand inside upper observation booth window (z~1.50, |y|<0.75), not on roof!");

        // 3. Verify Halo CE fall damage kills player on terminal velocity (-15.0 wu/s) AND lethal impact (-12.5 wu/s)
        let mut wf = World::new([0.0, 0.0, 20.0], 0.0);
        wf.bipeds[0].on_ground = false;
        wf.bipeds[0].vel[2] = -15.0;
        wf.tick_controls_world(crate::controls::ControlValues::default(), CollisionWorld::EMPTY);
        assert!(wf.death_cam_ticks > 0 && wf.player().health <= 0.0, "Terminal fall velocity (-15.0 wu/s) must kill player immediately!");

        let mut wi = World::new([0.0, 0.0, 0.15], 0.0);
        wi.bipeds[0].on_ground = false;
        wi.bipeds[0].vel[2] = -12.5;
        wi.tick_controls_world(crate::controls::ControlValues::default(), CollisionWorld::EMPTY);
        assert!(wi.death_cam_ticks > 0 && wi.player().health <= 0.0, "Lethal impact landing (-12.5 wu/s) must kill player immediately!");
    }

    #[test]
    fn bloodgulch_multiplayer_slayer_bots_and_respawn() {
        extern crate std;
        let bg_bsp = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/bloodgulch/bsp0.hpak";
        let Ok(bsp_bytes) = std::fs::read(bg_bsp) else { return };
        let bhdr = pack_format::parse_header(&bsp_bytes).expect("bg bsp hdr");
        let col = if let Some((chdr, cells, tris)) = pack_format::pack_collision(&bsp_bytes, bhdr) {
            CollisionWorld::from_pack(chdr, cells, tris)
        } else {
            CollisionWorld::EMPTY
        };

        let mut w = World::new([95.0, -157.5, 1.75], 2.15);
        w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        let spawned = w.spawn_bloodgulch_bots();
        assert_eq!(spawned, 7, "Expected 3 Red allies + 4 Blue enemies (4v4 default)");
        assert!(!w.fp_weapon.unarmed);
        assert_eq!(w.player().weapons[0].mag_ammo, 60);
        assert_eq!(
            w.vehicles.iter().filter(|v| v.active).count(),
            8,
            "Expected 2 Warthogs + 2 Ghosts + 2 Scorpions + 2 Banshees"
        );

        let blue_idx = w.bipeds.iter().position(|b| b.active && !b.is_player && b.team == 1 && b.model_id == 14).expect("blue bot");
        w.bipeds[blue_idx].health = 0.0;
        w.record_kill_and_blood(0, blue_idx, col);
        for _ in 0..95 {
            w.tick_controls_world(crate::controls::ControlValues::default(), col);
            let view = crate::ai::AiViewParams::from_player(&w);
            w.step_ai(col, &[], &[], view, false);
            w.step_bloodgulch_slayer();
        }
        assert_eq!(w.mp_kills, 1, "Killing Blue Spartan bot must increment Red score!");
        assert!(w.bipeds[blue_idx].active && w.bipeds[blue_idx].health >= 75.0, "Blue bot must respawn with full health!");
    }

    #[test]
    fn player_jump_coyote_buffer_inverted_floor_and_stick_moves() {
        // 1. Inverted-winding floor (normal = -Z) must still keep on_ground = true and allow jumping!
        let floor_inv = PackCollisionTri {
            v0: [-10.0, -10.0, 0.0],
            v1: [-10.0, 10.0, 0.0],
            v2: [10.0, 10.0, 0.0],
            normal: [0.0, 0.0, -1.0],
            d: 0.0,
            flags: 0,
            _p1: 0.0, _p2: 0.0,
        };
        let floor_inv2 = PackCollisionTri {
            v0: [-10.0, -10.0, 0.0],
            v1: [10.0, 10.0, 0.0],
            v2: [10.0, -10.0, 0.0],
            normal: [0.0, 0.0, -1.0],
            d: 0.0,
            flags: 0,
            _p1: 0.0, _p2: 0.0,
        };
        let tris = [floor_inv, floor_inv2];
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        // Settle onto inverted-normal floor for 10 ticks
        for _ in 0..10 {
            w.tick_controls(ControlValues::default(), &tris);
        }
        assert!(w.player().on_ground, "Player must stay grounded on double-sided inverted-normal floor");

        // Trigger jump via StickMoves preset (D-Pad DOWN)
        let mut cfg = crate::controls::ControlsConfig::default_config();
        cfg.apply_preset(crate::controls::ControlPreset::StickMoves);
        assert!(cfg.table.stick_moves);
        assert_eq!(cfg.table.bindings[crate::controls::Action::Jump as usize].primary, crate::controls::btn::DOWN);
        w.controls = cfg.table;

        w.tick_pad(
            pack_format::InputTick { buttons: crate::controls::btn::DOWN, lx: 128, ly: 0, _pad: [0, 0] },
            CollisionWorld::from_flat(&tris),
        );
        let mut peak_z = w.player().pos[2];
        let start_x = w.player().pos[0];
        for _ in 0..25 {
            w.tick_pad(
                pack_format::InputTick { buttons: 0, lx: 128, ly: 0, _pad: [0, 0] },
                CollisionWorld::from_flat(&tris),
            );
            if w.player().pos[2] > peak_z {
                peak_z = w.player().pos[2];
            }
        }
        assert!(peak_z >= 0.60, "Halo CE Spartan jump must reach >= 0.60 wu peak, got {peak_z}");
        assert!(w.player().pos[0] > start_x + 0.5, "StickMoves analog stick must move player forward");
    }

    #[test]
    fn plasma_pistol_overcharge_hold_and_plasma_rifle_ramp_parity() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        // 1. Plasma Pistol: holding fire charges plasma_charge to 1.0, stays ready, releases EMP & overheats!
        w.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::PlasmaPistol, mag_ammo: 100, reserve_ammo: 0 };
        w.bipeds[0].active_weapon = 0;
        let mut fire_cv = ControlValues::default();
        fire_cv.fire = true;
        for _ in 0..32 {
            w.tick_controls(fire_cv, &[]);
        }
        assert!(w.player().plasma_charge >= 0.99, "Holding Plasma Pistol trigger must build full charge");
        assert!(!w.player().plasma_overheated, "Holding charge must NOT cancel before release");
        let ammo_before_rel = w.player().weapons[0].mag_ammo;
        w.tick_controls(ControlValues::default(), &[]);
        assert!(w.player().weapons[0].mag_ammo + 10 == ammo_before_rel, "Releasing charged Plasma Pistol must fire 10-battery EMP shot");
        assert!(w.player().plasma_overheated, "EMP overcharge release must trigger overheat vent");

        // 2. Plasma Rifle: holding fire ramps fire rate faster (cooldown 5 -> 3) as heat rises!
        let mut w2 = World::new([0.0, 0.0, 0.0], 0.0);
        w2.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::PlasmaRifle, mag_ammo: 100, reserve_ammo: 0 };
        w2.bipeds[0].active_weapon = 0;
        w2.tick_controls(fire_cv, &[]);
        assert_eq!(w2.player().fire_cooldown, 5, "Cold Plasma Rifle starts at 5-tick cooldown");
        w2.bipeds[0].plasma_heat = 0.65;
        w2.bipeds[0].fire_cooldown = 0;
        w2.tick_controls(fire_cv, &[]);
        assert_eq!(w2.player().fire_cooldown, 3, "Hot Plasma Rifle must ramp to 3-tick rapid fire");
    }

    #[test]
    fn battlecreek_bots_and_damage_indicator_decay() {
        extern crate std;
        let mut w = World::new([22.5, 13.7, -0.18], core::f32::consts::PI);
        w.script_vm.mission_id = pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        let n = w.spawn_battlecreek_bots();
        assert_eq!(n, 7, "Battle Creek default 4v4 must spawn 3 Red allies + 4 Blue enemies");
        w.last_damage_ticks = 24;
        for _ in 0..30 {
            w.tick_controls_world(crate::controls::ControlValues::default(), CollisionWorld::EMPTY);
            w.step_multiplayer_slayer();
        }
        assert_eq!(w.last_damage_ticks, 0, "Red damage indicator must decay to 0 and never stay stuck!");
    }



    #[test]
    fn grenades_blood_ghost_turret_dismount_and_mp_setup() {
        use pack_format::campaign::{MpMatchConfig, MpMode};
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        w.mp_config = MpMatchConfig {
            mode: MpMode::TeamSlayer,
            score_limit: 15,
            team1_bots: 2,
            team2_bots: 3,
            player_team: 0,
            team1_color: 2, // Green
            team2_color: 4, // Purple
            ..MpMatchConfig::DEFAULT
        };
        let spawned = w.spawn_bloodgulch_bots();
        assert_eq!(spawned, 5);
        assert_eq!(w.bipeds[0].armor_color, 2);
        // Verify 2 Warthogs + 2 drivable Ghosts spawned!
        let ghosts = w.vehicles.iter().filter(|v| v.active && v.kind == vehicle::VehicleKind::Ghost).count();
        assert_eq!(ghosts, 2, "Blood Gulch must spawn 2 drivable Ghosts!");

        // Test Ghost driving & hover
        let mut w2 = World::new([0.0, 0.0, 0.0], 0.0);
        let gi = w2.spawn_vehicle(vehicle::VehicleKind::Ghost, [1.2, 0.0, 0.0], 0.0).unwrap();
        assert!(w2.enter_nearest_vehicle(0));
        assert_eq!(w2.biped_vehicle(0), Some((gi, vehicle::SeatRole::Driver)));
        let mut cv = ControlValues::default();
        cv.move_forward = 1.0;
        cv.fire = true;
        for _ in 0..10 {
            w2.tick_controls(cv, &[]);
        }
        assert!(w2.vehicles[gi].pos[0] > 1.5, "Ghost must hover and accelerate forward!");
        assert!(w2.projectiles.iter().any(|p| p.active && p.kind == ProjectileKind::PlasmaBolt), "Ghost twin plasma cannons must fire!");

        // Test AI Warthog turret auto-dismount (no longer stuck forever when driver leaves!)
        let mut w3 = World::new([0.0, 0.0, 0.0], 0.0);
        w3.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        let wi = w3.spawn_vehicle(vehicle::VehicleKind::Warthog, [0.0, 0.0, 0.0], 0.0).unwrap();
        let ally = w3.spawn_ai_actor(7, 0, 0, [1.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
        w3.vehicles[wi].seats[1] = ally as i16; // AI in turret, no driver!
        for _ in 0..45 {
            w3.tick_controls(ControlValues::default(), &[]);
        }
        assert_eq!(w3.vehicles[wi].seats[1], -1, "AI must auto-dismount parked Warthog turret!");

        // Test Sticky Plasma Grenade + Kill credit + Red vs Alien Purple ground blood stains!
        let mut w4 = World::new([0.0, 0.0, 0.0], 0.0);
        let human_bot = w4.spawn_ai_actor(7, 1, 0, [3.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        let alien_bot = w4.spawn_ai_actor(2, 1, 2, [0.0, 3.0, 0.0], 0.0, 0, 0).unwrap();
        assert!(!w4.bipeds[human_bot].has_alien_blood());
        assert!(w4.bipeds[alien_bot].has_alien_blood());
        w4.bipeds[0].plasma_grenades = 2;
        w4.bipeds[0].selected_grenade = 1;
        let mut throw_cv = ControlValues::default();
        throw_cv.throw_grenade = true;
        w4.tick_controls(throw_cv, &[]);
        assert_eq!(w4.bipeds[0].plasma_grenades, 1);
        for _ in 0..75 {
            w4.tick_controls(ControlValues::default(), &[]);
        }
        assert!(w4.bipeds[human_bot].health <= 0.0, "Plasma grenade must kill enemy bot!");
        assert!(w4.blood_decals.iter().any(|d| d.active && d.kind == DECAL_BLOOD_RED), "Human/Spartan death must leave RED ground blood!");
        // Kill alien and verify purple blood stain!
        w4.record_kill_and_blood(0, alien_bot, collision::CollisionWorld::EMPTY);
        assert!(w4.blood_decals.iter().any(|d| d.active && d.kind == DECAL_BLOOD_ALIEN), "Alien death must leave PURPLE ground blood!");
    }

    #[test]
    fn sniper_double_zoom_left_dpad_melee_backsmack_and_bot_shield_recharge() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        w.spawn_bloodgulch_bots();
        assert_eq!(w.player().weapons[1].kind, WeaponKind::SniperRifle, "Blood Gulch secondary must be Sniper Rifle");

        // Switch to Sniper Rifle & cycle 1x -> 2x -> 10x -> 1x double zoom!
        let mut cv = ControlValues::default();
        cv.change_weapon = true;
        w.tick_controls(cv, &[]);
        assert_eq!(w.player().weapons[w.player().active_weapon as usize].kind, WeaponKind::SniperRifle);
        assert_eq!(w.player().zoom_level, 0);

        let mut cz = ControlValues::default();
        cz.scope_zoom = true;
        w.tick_controls(cz, &[]);
        assert_eq!(w.player().zoom_level, 1, "First zoom must be 2x");
        assert!(w.player().scoped);
        w.tick_controls(cz, &[]);
        assert_eq!(w.player().zoom_level, 2, "Second zoom must be 10x");
        assert!(w.player().scoped);
        w.tick_controls(cz, &[]);
        assert_eq!(w.player().zoom_level, 0, "Third zoom must un-scope to 1x");
        assert!(!w.player().scoped);

        // Sniper 1-shot headshot through FULL shields (with ballistic air travel over solid floor)!
        let floor = [
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, -30.0, 0.0], [30.0, 30.0, 0.0]),
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, 30.0, 0.0], [-30.0, 30.0, 0.0]),
        ];
        let mut ws = World::new([0.0, 0.0, 0.0], 0.0);
        ws.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::SniperRifle, mag_ammo: 4, reserve_ammo: 16 };
        ws.bipeds[0].active_weapon = 0;
        ws.bipeds[0].scoped = true;
        ws.bipeds[0].zoom_level = 1;
        let ei = ws.spawn_ai_actor(7, 1, 0, [15.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        ws.bipeds[0].pitch = -0.004; // aim right at head z ~ 0.56
        let mut cf = ControlValues::default();
        cf.fire = true;
        ws.tick_controls(cf, &floor);
        for _ in 0..3 { ws.tick_controls(ControlValues::default(), &floor); }
        assert!(ws.bipeds[ei].health <= 0.0, "Sniper Rifle headshot must 1-shot kill through full shields!");

        // Left D-Pad default Melee: misses out-of-range enemy (1.65 wu), misses enemy BEHIND player,
        // 2-hit kills from front/side, and 1-hit back-smacks from directly behind (at retail AR keyframe 3)!
        let ar_delay = weapon_melee_hit_delay_ticks(WeaponKind::AssaultRifle);
        let neutral_tick = InputTick { buttons: 0, lx: 128, ly: 128, _pad: [0; 2] };
        let mut wm = World::new([0.0, 0.0, 0.0], 0.0);
        let far_front = wm.spawn_ai_actor(7, 1, 0, [1.65, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        let left_tick = InputTick { buttons: controls::btn::LEFT, lx: 128, ly: 128, _pad: [0; 2] };
        wm.tick_pad(left_tick, CollisionWorld::EMPTY);
        for _ in 0..ar_delay {
            wm.bipeds[far_front].pos = [1.65, 0.0, 0.0];
            wm.tick_pad(neutral_tick, CollisionWorld::EMPTY);
        }
        assert_eq!(wm.bipeds[far_front].shield, wm.bipeds[far_front].max_shield, "Halo CE melee must NOT reach 1.65 wu!");

        // Front melee: exact 2-hit kill on a full-shielded Spartan (75 shield + 75 health)
        let mut wf = World::new([0.0, 0.0, 0.0], 0.0);
        let front = wf.spawn_ai_actor(7, 1, 0, [0.95, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        wf.bipeds[front].vel = [0.0; 3];
        wf.tick_pad(left_tick, CollisionWorld::EMPTY);
        for _ in 0..ar_delay {
            wf.bipeds[0].pos = [0.0, 0.0, 0.0];
            wf.bipeds[front].pos = [0.95, 0.0, 0.0];
            wf.tick_pad(neutral_tick, CollisionWorld::EMPTY);
        }
        assert_eq!(wf.bipeds[front].shield, 0.0, "First front melee must pop full shields!");
        assert!(wf.bipeds[front].health > 0.0, "Full-shielded enemy must survive 1st front melee!");
        // Reset position & cooldown for 2nd melee hit
        wf.bipeds[0].pos = [0.0, 0.0, 0.0];
        wf.bipeds[0].melee_cooldown = 0;
        wf.bipeds[front].pos = [0.95, 0.0, 0.0];
        wf.tick_pad(neutral_tick, CollisionWorld::EMPTY);
        wf.tick_pad(left_tick, CollisionWorld::EMPTY);
        for _ in 0..ar_delay {
            wf.bipeds[0].pos = [0.0, 0.0, 0.0];
            wf.bipeds[front].pos = [0.95, 0.0, 0.0];
            wf.tick_pad(neutral_tick, CollisionWorld::EMPTY);
        }
        assert!(wf.bipeds[front].health <= 0.0, "Second front melee must finish enemy (2-hit Halo CE kill)!");

        // Back-smack assassination at close range: 1-hit kill!
        let mut wb = World::new([0.0, 0.0, 0.0], 0.0);
        let behind = wb.spawn_ai_actor(7, 1, 0, [-0.95, 0.0, 0.0], 0.0, 0, 0).unwrap();
        let front_back = wb.spawn_ai_actor(7, 1, 0, [1.00, 0.0, 0.0], 0.0, 0, 0).unwrap(); // facing AWAY (+X)!
        wb.tick_pad(left_tick, CollisionWorld::EMPTY);
        for _ in 0..ar_delay {
            wb.bipeds[0].pos = [0.0, 0.0, 0.0];
            wb.bipeds[behind].pos = [-0.95, 0.0, 0.0];
            wb.bipeds[front_back].pos = [1.00, 0.0, 0.0];
            wb.bipeds[front_back].yaw = 0.0;
            wb.tick_pad(neutral_tick, CollisionWorld::EMPTY);
        }
        assert_eq!(wb.bipeds[behind].shield, wb.bipeds[behind].max_shield, "Melee must NOT hit enemy behind player!");
        assert!(wb.bipeds[front_back].health <= 0.0, "Melee from behind at close range must 1-hit Back-Smack kill!");

        // Bot shield recharge: after shield delay expires, bot enters recharging state and refills shields
        let mut wr = World::new([0.0, 0.0, 0.0], 0.0);
        wr.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        let bi = wr.spawn_ai_actor(7, 1, 4, [20.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        wr.bipeds[bi].apply_damage(50.0);
        assert_eq!(wr.bipeds[bi].shield, 25.0);
        wr.bipeds[bi].shield_delay_ticks = 1;
        wr.tick_controls(ControlValues::default(), &[]);
        wr.tick_controls(ControlValues::default(), &[]);
        assert!(wr.bipeds[bi].is_shield_recharging(), "Bot must be recharging shields after delay!");
        assert!(wr.bipeds[bi].shield > 25.0, "Bot shield must rise while recharging!");
    }

    #[test]
    fn halo_ce_ai_parity_reflex_grenade_dodge_melee_and_lead() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        // Spawn Blue Spartan Bot facing AWAY (+X) at x=5.0
        let bi = w.spawn_ai_actor(7, 1, 0, [5.0, 0.0, 0.0], 0.0, 0, 0).expect("spartan");
        assert_eq!(w.ai[bi].target_idx, -1);

        // 1. Shoot bot from behind -> projectile hits -> immediate stimulus reflex locks target & alerts!
        let _ = w.spawn_projectile(ProjectileKind::Bullet, 0, [4.6, 0.0, 0.5], [16.0, 0.0, 0.0], 10);
        w.tick_controls_world(crate::controls::ControlValues::default(), CollisionWorld::EMPTY);
        assert_eq!(w.ai[bi].target_idx, 0, "Shot-from-behind AI must lock onto attacker!");
        assert!(w.ai[bi].alert_ticks >= 250, "Shot-from-behind AI must become alerted!");

        // 2. Drop a live FragGrenade right next to bot -> must trigger evade dodge away from grenade!
        let _ = w.spawn_projectile(ProjectileKind::FragGrenade, 0, [5.5, 0.0, 0.1], [0.0, 0.0, 0.0], 60);
        let view = crate::ai::AiViewParams::from_player(&w);
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert!(w.ai[bi].evade_ticks > 0, "Spartan/Elite must dodge live grenade!");
        assert!(w.bipeds[bi].vel[0] < -0.5, "Must evade AWAY from grenade at +X!");

        // 3. Close-quarters melee lunge: place Spartan at 1.1 wu from player -> melee hits player!
        let mut wm = World::new([0.0, 0.0, 0.0], 0.0);
        let mi = wm.spawn_ai_actor(7, 1, 0, [1.1, 0.0, 0.0], core::f32::consts::PI, 0, 0).expect("melee bot");
        wm.ai[mi].alert_ticks = 200;
        let sh_before = wm.player().shield;
        let view_m = crate::ai::AiViewParams::from_player(&wm);
        wm.step_ai(CollisionWorld::EMPTY, &[], &[], view_m, false);
        assert!(wm.player().shield < sh_before, "Close-quarters Spartan/Elite must melee-lunge player!");
    }

    #[test]
    fn b30_silent_cartographer_insertion_and_beach_parity() {
        extern crate std;
        let base = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/b30";
        let (Ok(bsp_bytes), Ok(scr_bytes), Ok(pr_bytes), Ok(sh_bytes)) = (
            std::fs::read(std::format!("{}/bsp0.hpak", base)),
            std::fs::read(std::format!("{}/scripts.hpak", base)),
            std::fs::read(std::format!("{}/props.hpak", base)),
            std::fs::read(std::format!("{}/shared.hpak", base)),
        ) else {
            return;
        };
        let sa_bytes = std::fs::read(std::format!("{}/script_audio.hpak", base)).unwrap_or_default();
        let hdr = pack_format::parse_header(&bsp_bytes).expect("b30 bsp0 hdr");
        let (chdr, ccells, ctris) = pack_format::pack_collision(&bsp_bytes, hdr).expect("b30 col");
        let col = CollisionWorld::from_pack(chdr, ccells, ctris);
        let phdr = pack_format::prop_pack::parse_prop_header(&pr_bytes).expect("b30 prop hdr");
        let obj_names = pack_format::prop_pack::prop_names(&pr_bytes, phdr);
        let prop_pls = pack_format::prop_pack::prop_placements(&pr_bytes, phdr);
        let shdr = pack_format::parse_shared_header(&sh_bytes).expect("b30 shared hdr");
        let (encs, squads, spawns, fps) = pack_format::shared_encounters(&sh_bytes, shdr).expect("b30 encs");
        let sa_entries = pack_format::parse_script_audio_header(&sa_bytes).map(|(_, e)| e).unwrap_or(&[]);

        let find_name = |want: &str| -> u16 {
            for (i, on) in obj_names.iter().enumerate() {
                let end = on.name.iter().position(|&b| b == 0).unwrap_or(on.name.len());
                if core::str::from_utf8(&on.name[..end]).unwrap_or("").eq_ignore_ascii_case(want) {
                    return i as u16;
                }
            }
            panic!("missing b30 object_name {}", want);
        };
        let id_p1 = find_name("insertion_pelican_1");
        let id_p2 = find_name("insertion_pelican_2");

        let mut w = World::new([-66.7, 18.0, 1.5], 0.0);
        w.script_vm.mission_id = 3;
        assert!(w.load_script_pack(&scr_bytes), "b30 scripts.hpak must load cleanly");

        let mut entered_pelican = false;
        let mut exited_pelican = false;
        let mut p1_land_pos = [0.0f32; 3];
        let mut p2_land_pos = [0.0f32; 3];
        let mut max_ai_bipeds = 0usize;

        for t in 0..1350u32 {
            let _acts = w.step_hs_vm_with_assets(&scr_bytes, encs, squads, spawns, fps, obj_names, prop_pls, sa_entries, 16, false);
            if w.hs_vm.player_in_cryotube {
                entered_pelican = true;
                if let Some(o) = w.hs_vm.get_obj_override(w.hs_vm.cryotube_name_idx as u16) {
                    if o.has_pos {
                        let pi = w.player_index;
                        w.bipeds[pi].pos = [o.pos[0], o.pos[1], o.pos[2] + 0.44];
                    }
                }
            } else if entered_pelican && !exited_pelican {
                exited_pelican = true;
                p1_land_pos = w.player().pos;
                if let Some(o2) = w.hs_vm.get_obj_override(id_p2) { p2_land_pos = o2.pos; }
                std::println!("[b30 test] t={} exited_pelican! P1=({:.1},{:.1},{:.1}) P2=({:.1},{:.1},{:.1})",
                    t, p1_land_pos[0], p1_land_pos[1], p1_land_pos[2], p2_land_pos[0], p2_land_pos[1], p2_land_pos[2]);
            }
            if t == 1050 && !exited_pelican {
                if let Some(o1) = w.hs_vm.get_obj_override(id_p1) { p1_land_pos = o1.pos; }
                if let Some(o2) = w.hs_vm.get_obj_override(id_p2) { p2_land_pos = o2.pos; }
            }
            let alive = w.bipeds.iter().skip(1).filter(|b| b.active).count();
            if alive > max_ai_bipeds { max_ai_bipeds = alive; }
        }
        let hit_p1 = crate::collision::raycast_world(
            [p1_land_pos[0], p1_land_pos[1], p1_land_pos[2] + 10.0],
            [0.0, 0.0, -1.0],
            40.0,
            col,
        );
        let hit_bungie = crate::collision::raycast_world(
            [-59.5, 35.4, 15.0],
            [0.0, 0.0, -1.0],
            40.0,
            col,
        );
        std::println!(
            "[b30 test] entered={} exited={} P1=({:.1},{:.1},{:.1}) P2=({:.1},{:.1},{:.1}) gz_p1={:?} gz_bungie={:?} max_ai={}",
            entered_pelican, exited_pelican,
            p1_land_pos[0], p1_land_pos[1], p1_land_pos[2],
            p2_land_pos[0], p2_land_pos[1], p2_land_pos[2],
            hit_p1.map(|h| h.point[2]), hit_bungie.map(|h| h.point[2]), max_ai_bipeds
        );
        assert!(entered_pelican, "Master Chief must ride inside Echo 419 during cutscene_insertion!");
        assert!(exited_pelican, "Echo 419 must unload Master Chief onto Silent Cartographer beach!");
        let dx = p1_land_pos[0] - (-59.5);
        let dy = p1_land_pos[1] - 35.4;
        let dist = (dx * dx + dy * dy).sqrt();
        assert!(dist < 18.0, "Echo 419 must land on beach LZ near (-59.5, 35.4), got ({:.1},{:.1}) dist={:.1}", p1_land_pos[0], p1_land_pos[1], dist);
        let gz = hit_p1.expect("Solid b30a beach sand must exist under Echo 419 landing spot!").point[2];
        assert!(gz > -1.0 && gz < 8.0, "Echo 419 must land on dry beach sand (z in -1..8), got gz={:.2}", gz);
        assert!(max_ai_bipeds >= 10, "b30 beach assault must spawn Covenant + Marines, got {}", max_ai_bipeds);
    }

    #[test]
    fn b30_cutscene_skip_lands_safely_on_beach_without_falling() {
        extern crate std;
        let base = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/b30";
        let Ok(bsp_bytes) = std::fs::read(std::format!("{}/bsp0.hpak", base)) else { return; };
        let Ok(sh_bytes) = std::fs::read(std::format!("{}/shared.hpak", base)) else { return; };
        let Ok(pr_bytes) = std::fs::read(std::format!("{}/props.hpak", base)) else { return; };
        let Ok(scr_bytes) = std::fs::read(std::format!("{}/scripts.hpak", base)) else { return; };
        let sa_bytes = std::fs::read(std::format!("{}/script_audio.hpak", base)).unwrap_or_default();

        let bhdr = pack_format::parse_header(&bsp_bytes).expect("b30 bsp hdr");
        let (chdr, cells, ctris) = pack_format::pack_collision(&bsp_bytes, bhdr).expect("b30 col");
        let col = crate::collision::CollisionWorld::from_pack(chdr, cells, ctris).with_props(&pr_bytes, 1);
        let phdr = pack_format::prop_pack::parse_prop_header(&pr_bytes).expect("b30 prop hdr");
        let obj_names = pack_format::prop_pack::prop_names(&pr_bytes, phdr);
        let prop_pls = pack_format::prop_pack::prop_placements(&pr_bytes, phdr);
        let shdr = pack_format::parse_shared_header(&sh_bytes).expect("b30 shared hdr");
        let (encs, squads, spawns, fps) = pack_format::shared_encounters(&sh_bytes, shdr).expect("b30 encs");
        let sa_entries = pack_format::parse_script_audio_header(&sa_bytes).map(|(_, e)| e).unwrap_or(&[]);

        // Test skipping at BOTH early (tick 120, mid-ocean flyover) and mid-cutscene (tick 450, troop bay)!
        for &skip_tick in &[120u32, 450u32] {
            let mut w = World::new(chdr.spawn_pos, chdr.spawn_facing);
            w.script_vm.mission_id = 3;
            assert!(w.load_script_pack(&scr_bytes));
            for t in 0..(skip_tick + 300) {
                let do_skip = t == skip_tick;
                let _acts = w.step_hs_vm_with_motion(
                    &scr_bytes, encs, squads, spawns, fps, obj_names, prop_pls, &pr_bytes, sa_entries, 16, do_skip,
                );
                // Replicate main.rs pelican seat lock during cutscene
                if w.hs_vm.player_in_cryotube {
                    if let Some(o) = w.hs_vm.get_obj_override(w.hs_vm.cryotube_name_idx as u16) {
                        if o.has_pos {
                            let pi = w.player_index;
                            w.bipeds[pi].pos = [o.pos[0], o.pos[1], o.pos[2] + 0.44];
                            w.bipeds[pi].vel = [0.0; 3];
                        }
                    }
                }
                if !(w.hs_vm.cinematic_active || w.hs_vm.camera_control) {
                    w.tick_controls_world(crate::controls::ControlValues::default(), col);
                }
                if t > skip_tick + 15 {
                    let p = w.player();
                    assert!(p.health > 0.0, "b30 skip at t={}: player died at tick {} pos={:?} vel={:?}", skip_tick, t, p.pos, p.vel);
                    assert!(p.pos[2] > -2.0 && p.pos[2] < 12.0, "b30 skip at t={}: player fell out of world at tick {} pos={:?}", skip_tick, t, p.pos);
                }
            }
            let p = w.player();
            assert!(p.on_ground, "b30 skip at t={}: player must land grounded on beach sand, got pos={:?} vz={}", skip_tick, p.pos, p.vel[2]);
            assert!(!w.hs_vm.player_in_cryotube && w.hs_vm.input_enabled);
            std::println!("[b30 skip test t={}] OK: landed safely at pos=({:.2},{:.2},{:.2}) hp={:.0} on_ground={}",
                skip_tick, p.pos[0], p.pos[1], p.pos[2], p.health, p.on_ground);
        }
    }

    #[test]
    fn covenant_species_death_and_needler_sounds_parity() {
        let mut w = World::new([0.0, 0.0, 1.0], 0.0);
        let cases = [
            (ai::ACTOR_ELITE, 3u8, pack_format::SoundId::EliteDeath, pack_format::SoundId::ElitePain),
            (ai::ACTOR_GRUNT, 4u8, pack_format::SoundId::GruntDeath, pack_format::SoundId::GruntPain),
            (ai::ACTOR_JACKAL, 11u8, pack_format::SoundId::JackalDeath, pack_format::SoundId::JackalPain),
            (ai::ACTOR_HUNTER, 15u8, pack_format::SoundId::HunterDeath, pack_format::SoundId::HunterPain),
        ];
        for (ak, mid, exp_death, exp_pain) in cases {
            let _ = mid;
            let bi = w.spawn_ai_actor(ak, TEAM_COVENANT, 2, [4.0, 0.0, 1.0], 0.0, 0, 2).unwrap();
            // Non-lethal pain sound on tick_count % 4 == 0
            w.tick_count = 4;
            w.audio_queue.clear_tick();
            let ps = w.bipeds[bi].shield;
            let ph = w.bipeds[bi].health;
            w.bipeds[bi].health = (ph - 5.0).max(1.0);
            w.emit_damage_audio(bi, ps, ph);
            assert!(
                w.audio_queue.events[..w.audio_queue.count].iter().any(|e| e.sound_id == exp_pain),
                "actor_kind={} must emit {:?} on pain", ak, exp_pain
            );
            // Lethal death sound
            w.audio_queue.clear_tick();
            let ps2 = w.bipeds[bi].shield;
            let ph2 = w.bipeds[bi].health;
            w.bipeds[bi].health = 0.0;
            w.emit_damage_audio(bi, ps2, ph2);
            assert!(
                w.audio_queue.events[..w.audio_queue.count].iter().any(|e| e.sound_id == exp_death),
                "actor_kind={} must emit {:?} on death", ak, exp_death
            );
            assert!(
                !w.audio_queue.events[..w.audio_queue.count].iter().any(|e| e.sound_id == pack_format::SoundId::MarinePain),
                "Covenant actor_kind={} must NEVER fall back to MarinePain!", ak
            );
        }
        // Verify Needler fire emits NeedlerFire (37) and Supercombine emits NeedlerSupercombine (38)
        let mut wn = World::new([0.0, 0.0, 1.0], 0.0);
        let pi = wn.player_index;
        wn.bipeds[pi].weapons[0] = WeaponSlot { kind: WeaponKind::Needler, mag_ammo: 20, reserve_ammo: 60 };
        wn.bipeds[pi].active_weapon = 0;
        let mut cv = ControlValues::default();
        cv.fire = true;
        wn.tick_controls(cv, &[]);
        assert!(
            wn.audio_queue.events[..wn.audio_queue.count].iter().any(|e| e.sound_id == pack_format::SoundId::NeedlerFire),
            "Player Needler fire must emit SoundId::NeedlerFire"
        );
    }

    #[test]
    fn dead_bodies_stay_static_without_drifting_and_despawn() {
        let floor = [
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, -30.0, 0.0], [30.0, 30.0, 0.0]),
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, 30.0, 0.0], [-30.0, 30.0, 0.0]),
        ];
        let col = collision::CollisionWorld::from_flat(&floor);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        // Spawn a moving Covenant Elite (grounded) and a moving Human Marine (knocked slightly airborne)
        let elite = w.spawn_enemy(3, [5.0, 2.0, 0.0], 0.0, None).unwrap();
        w.bipeds[elite].team = TEAM_COVENANT;
        w.bipeds[elite].on_ground = true;
        w.bipeds[elite].vel = [2.4, -1.8, 0.0];
        w.bipeds[elite].health = 0.0;

        let marine = w.spawn_enemy(5, [7.0, -2.0, 0.45], 0.0, None).unwrap();
        w.bipeds[marine].team = TEAM_HUMAN;
        w.bipeds[marine].on_ground = false;
        w.bipeds[marine].vel = [-2.5, 2.0, 1.2];
        w.bipeds[marine].health = 0.0;

        let elite_death_pos = w.bipeds[elite].pos;
        let mut marine_settled_pos = [0.0f32; 3];
        for tick in 0..235 {
            w.tick_controls_world(ControlValues::default(), col);
            assert!(w.bipeds[elite].active, "Elite corpse should still be present at tick {tick}");
            assert!(w.bipeds[marine].active, "Marine corpse should still be present at tick {tick}");
            // Grounded Elite must NEVER drift even 1 millimeter after death!
            let ed = (w.bipeds[elite].pos[0] - elite_death_pos[0]).abs()
                + (w.bipeds[elite].pos[1] - elite_death_pos[1]).abs();
            assert!(ed < 1e-4, "Dead Covenant Elite drifted by {ed} at tick {tick}!");
            if tick == 20 {
                assert!(w.bipeds[marine].on_ground, "Airborne Marine corpse must land by tick 20");
                marine_settled_pos = w.bipeds[marine].pos;
            } else if tick > 20 {
                let md = (w.bipeds[marine].pos[0] - marine_settled_pos[0]).abs()
                    + (w.bipeds[marine].pos[1] - marine_settled_pos[1]).abs()
                    + (w.bipeds[marine].pos[2] - marine_settled_pos[2]).abs();
                assert!(md < 1e-4, "Dead Human Marine drifted by {md} after settling at tick {tick}!");
            }
        }
        // Step past 240 death_ticks -> both bodies must cleanly despawn!
        for _ in 0..15 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert!(!w.bipeds[elite].active, "Dead Covenant Elite must despawn after 240 ticks");
        assert!(!w.bipeds[marine].active, "Dead Human Marine must despawn after 240 ticks");
    }

    #[test]
    fn frag_grenade_bounces_cleanly_even_on_inverted_floor_normals() {
        // Deliberately use CW inverted floor triangles (`normal = [0, 0, -1]`) matching 91% of Blood Gulch BSP!
        let inverted_floor = [
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, 30.0, 0.0], [30.0, -30.0, 0.0]),
            make_collision_tri([-30.0, -30.0, 0.0], [-30.0, 30.0, 0.0], [30.0, 30.0, 0.0]),
        ];
        assert!(inverted_floor[0].normal[2] < -0.9, "Test setup requires downward-pointing floor normal");
        let col = collision::CollisionWorld::from_flat(&inverted_floor);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let pi = w.spawn_projectile(ProjectileKind::FragGrenade, 0, [0.0, 0.0, 0.65], [6.8, 0.0, -1.2], 105).unwrap();

        let mut upward_bounces = 0u32;
        let mut prev_vz = -1.2f32;
        let mut bounce_sounds = 0u32;
        let mut detonated = false;

        for tick in 0..90 {
            w.tick_controls_world(ControlValues::default(), col);
            for k in 0..w.audio_queue.count {
                if w.audio_queue.events[k].sound_id == pack_format::SoundId::FragBounce {
                    bounce_sounds += 1;
                }
            }
            if !w.projectiles[pi].active {
                detonated = true;
                assert!(tick >= 36, "Frag detonated too early at tick {tick}");
                break;
            }
            let p = w.projectiles[pi];
            assert!(p.pos[2] >= 0.05, "Frag clipped into/below inverted floor at tick {tick}: z={}", p.pos[2]);
            if prev_vz < -0.4 && p.vel[2] > 0.4 {
                upward_bounces += 1;
            }
            prev_vz = p.vel[2];
        }
        assert!(upward_bounces >= 2, "Expected >= 2 visible ground bounces, got {upward_bounces}");
        assert!(bounce_sounds >= 2, "Expected >= 2 FragBounce audio events, got {bounce_sounds}");
        assert!(detonated, "Frag grenade must detonate cleanly after post-bounce fuse expires");
    }

    #[test]
    fn mp_bots_actively_engage_and_score_kills_without_player_help() {
        let floor = [
            make_collision_tri([20.0, -180.0, 0.45], [120.0, -180.0, 0.45], [120.0, -60.0, 0.45]),
            make_collision_tri([20.0, -180.0, 0.45], [120.0, -60.0, 0.45], [20.0, -60.0, 0.45]),
        ];
        let col = collision::CollisionWorld::from_flat(&floor);
        let mut w = World::new([95.0, -157.5, 1.75], 2.15);
        w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        w.difficulty = pack_format::campaign::Difficulty::Normal;
        w.mp_config.mode = pack_format::campaign::MpMode::TeamSlayer;
        w.mp_config.team1_bots = 3;
        w.mp_config.team2_bots = 4;
        w.mp_config.score_limit = 25;
        let spawned = w.spawn_bloodgulch_bots();
        assert_eq!(spawned, 7);

        let pi = w.player_index;
        w.bipeds[pi].pos = [98.0, -162.0, 0.45];

        let view = ai::AiViewParams::from_player(&w);
        for _tick in 0..1350 {
            w.tick_controls_world(ControlValues::default(), col);
            w.step_ai(col, &[], &[], view, true);
            w.step_multiplayer_slayer();
        }
        let mut bot_kills = 0u16;
        let mut scorers = 0usize;
        for (bi, b) in w.bipeds.iter().enumerate() {
            if bi == pi || !b.active {
                continue;
            }
            assert!(
                b.pos[0] > 30.0 && b.pos[0] < 115.0 && b.pos[1] < -65.0 && b.pos[1] > -175.0,
                "Bot {bi} wandered out of Blood Gulch bounds to {:?}", b.pos
            );
            if b.kills > 0 {
                bot_kills += b.kills;
                scorers += 1;
            }
        }
        assert!(
            bot_kills >= 4 && scorers >= 2,
            "Expected dynamic bot-vs-bot kills without player help (>=4 kills, >=2 distinct scorers), got kills={bot_kills}, scorers={scorers}, scores={:?}",
            w.mp_scores
        );
    }

    #[test]
    fn ai_rushes_and_melees_close_target_and_records_melee_kills() {
        let floor = [
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, -30.0, 0.0], [30.0, 30.0, 0.0]),
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, 30.0, 0.0], [-30.0, 30.0, 0.0]),
        ];
        let col = collision::CollisionWorld::from_flat(&floor);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        w.difficulty = pack_format::campaign::Difficulty::Normal;
        let enemy = w.spawn_ai_actor(7, 1, 0, [3.1, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.bipeds[w.player_index].team = 0;

        let mut melee_sfx = 0u32;
        let mut min_dist = 999.0f32;
        let view = ai::AiViewParams::from_player(&w);
        for _ in 0..75 {
            w.tick_controls_world(ControlValues::default(), col);
            w.step_ai(col, &[], &[], view, false);
            let dx = w.bipeds[enemy].pos[0] - w.bipeds[0].pos[0];
            let dy = w.bipeds[enemy].pos[1] - w.bipeds[0].pos[1];
            let d = sqrtf_approx(dx * dx + dy * dy);
            if d < min_dist { min_dist = d; }
            for k in 0..w.audio_queue.count {
                if w.audio_queue.events[k].sound_id == pack_format::SoundId::MeleeImpact {
                    melee_sfx += 1;
                }
            }
        }
        assert!(min_dist <= 2.10, "Enemy bot must rush into melee range (<=2.10 wu), min_dist={min_dist}");
        assert!(melee_sfx >= 1, "Enemy bot must execute MeleeImpact strike when close!");

        let ally = w.spawn_ai_actor(7, 0, 0, [10.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
        let victim = w.spawn_ai_actor(7, 1, 0, [11.4, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.bipeds[victim].shield = 0.0;
        w.bipeds[victim].health = 25.0;
        w.ai[ally].melee_cd = 0;
        for _ in 0..10 {
            w.tick_controls_world(ControlValues::default(), col);
            w.step_ai(col, &[], &[], view, false);
            if w.bipeds[victim].health <= 0.0 {
                break;
            }
        }
        assert!(w.bipeds[victim].health <= 0.0, "Ally bot melee should finish wounded enemy");
        assert_eq!(w.bipeds[ally].kills, 1, "AI melee kill must credit kills on scoreboard!");
    }

    #[test]
    fn a30_lz_cship_lands_on_solid_lz_plateau_without_sinking() {
        extern crate std;
        let base = std::env::var("HALO_TEST_PACKS").unwrap_or_else(|_| {
            std::format!("{}/.config/ppsspp/PSP/GAME/HALO/packs", std::env::var("HOME").unwrap())
        });
        let Ok(a30_sc) = std::fs::read(std::format!("{base}/a30/scripts.hpak")) else { return; };
        let Ok(a30_pr) = std::fs::read(std::format!("{base}/a30/props.hpak")) else { return; };
        let Ok(a30_sh) = std::fs::read(std::format!("{base}/a30/shared.hpak")) else { return; };
        let Ok(a30_sa) = std::fs::read(std::format!("{base}/a30/script_audio.hpak")) else { return; };
        let Ok(bsp) = std::fs::read(std::format!("{base}/a30/bsp0.hpak")) else { return; };

        let phdr = pack_format::prop_pack::parse_prop_header(&a30_pr).unwrap();
        let names = pack_format::prop_pack::prop_names(&a30_pr, phdr);
        let pls = pack_format::prop_pack::prop_placements(&a30_pr, phdr);
        let shdr = pack_format::parse_shared_header(&a30_sh).unwrap();
        let (encs, squads, spawns, fps) = pack_format::shared_encounters(&a30_sh, shdr).unwrap();
        let sa = pack_format::parse_script_audio_header(&a30_sa).map(|(_, e)| e).unwrap_or(&[]);
        let (ch, cells, ground) = pack_format::pack_collision(&bsp, pack_format::validate_bsp(&bsp).unwrap()).unwrap();
        let col = collision::CollisionWorld::from_pack(ch, cells, ground).with_props(&a30_pr, 1);

        let id_cship = names
            .iter()
            .position(|n| core::str::from_utf8(&n.name).unwrap_or("").trim_end_matches('\0').eq_ignore_ascii_case("lz_cship"))
            .expect("lz_cship object name") as u16;

        let bumblebee_pos = [31.65f32, -103.46, 58.71];
        let mut w = World::new(bumblebee_pos, 1.655);
        w.load_script_pack(&a30_sc);

        let mut walked = false;
        let mut hover_pose: Option<([f32; 3], f32)> = None;
        let mut hover_ticks_checked = 0u32;
        let mut max_exit_z = 0.0f32;
        let mut unloaded_cov_positions: std::vec::Vec<[f32; 3]> = std::vec::Vec::new();

        // Also capture music timeline for a30 parity
        let mut saw_intro_music = false;
        let mut saw_a30_01_start = false;
        let mut saw_a30_01_alt = false;
        let mut saw_a30_01_hash_stop = false;

        for _t in 0..3400u32 {
            if !w.hs_vm.cinematic_active && !w.hs_vm.camera_control && !walked {
                walked = true;
                let pi = w.player_index;
                w.bipeds[pi].pos = [12.0, -98.0, 58.0];
            }
            let acts = w.step_hs_vm_with_assets(&a30_sc, encs, squads, spawns, fps, names, pls, sa, 16, false);
            w.snap_hs_bipeds_and_riders(&col, &a30_sc, pls);
            // Apply AI commands (including UnloadFromDropship) just like runtime!
            for ci in 0..acts.ai_cmd_count {
                if let hs_vm::HsAiCmdKind::UnloadFromDropship { obj_name_idx, pos } = acts.ai_cmds[ci].kind {
                    if obj_name_idx == id_cship {
                        unloaded_cov_positions.push(pos);
                    }
                }
            }
            if acts.play_music_hash == Some(0x6b245890) {
                saw_intro_music = true;
            }
            if acts.play_music_hash == Some(0xc14fa645) {
                saw_a30_01_start = true;
            }
            if acts.music_alternate == Some(true) {
                saw_a30_01_alt = true;
            }
            if acts.music_stop && acts.stop_music_hash == Some(0xc14fa645) {
                saw_a30_01_hash_stop = true;
            }

            if w.hs_vm.is_object_created(id_cship) {
                if let Some((p, _yaw)) = w.hs_vm.resolve_obj_world_pose(id_cship, pls) {
                    if let Some(ov) = w.hs_vm.get_obj_override(id_cship) {
                        // Local terrain floor directly under the dropship (below any overhanging cliff/arch)
                        let local_floor = collision::raycast_world([p[0], p[1], p[2] + 4.0], [0.0, 0.0, -1.0], 24.0, col)
                            .map(|h| (p[2] + 4.0) - h.t);
                        if ov.rec_anim_idx == u16::MAX && ov.open_target >= 0.5 && ov.hover_locked {
                            let fz = local_floor.expect("lz_cship must hover over solid LZ terrain, not off the cliff!");
                            assert!(fz > 55.0, "lz_cship floor {fz:.2} must be on the LZ plateau (>55 wu) at {p:?}");
                            assert!(p[2] >= fz + 0.8 && p[2] <= fz + 4.5,
                                "lz_cship must hover cleanly above plateau without sinking: z={:.2}, floor={:.2}", p[2], fz);
                            assert!(ov.vel[2].abs() < 0.001, "lz_cship must not sink during hover: vel={:?}", ov.vel);
                            if let Some((prev_p, _)) = hover_pose {
                                assert!((p[2] - prev_p[2]).abs() < 0.01, "lz_cship drifted vertically during hover");
                            } else {
                                hover_pose = Some((p, fz));
                            }
                            hover_ticks_checked += 1;
                        }
                        if ov.rec_anim_idx == 24 {
                            max_exit_z = max_exit_z.max(p[2]);
                        }
                    }
                }
            }
        }

        let (hp, hfz) = hover_pose.expect("lz_cship must reach hover & open doors at LZ");
        let dx = hp[0] - bumblebee_pos[0];
        let dy = hp[1] - bumblebee_pos[1];
        let dist_to_pod = crate::sqrtf_approx(dx * dx + dy * dy);
        std::eprintln!("[a30 cship test] hover_pos=({:.2},{:.2},{:.2}) floor={:.2} dist_to_bumblebee={:.2} hover_ticks={} unloaded={} max_exit_z={:.1}",
            hp[0], hp[1], hp[2], hfz, dist_to_pod, hover_ticks_checked, unloaded_cov_positions.len(), max_exit_z);
        assert!(hp[0] >= 30.0 && hp[0] <= 50.0 && hp[1] >= -108.0 && hp[1] <= -92.0,
            "lz_cship must land inside LZ clearing near Bumblebee, got {hp:?}");
        assert!(dist_to_pod < 18.0, "lz_cship should land close to crashed Bumblebee, got {dist_to_pod:.2} wu");
        assert!(hover_ticks_checked >= 100, "lz_cship should hold steady hover during unload, got {hover_ticks_checked} ticks");
        assert!(!unloaded_cov_positions.is_empty(), "lz_cship must unload Covenant troops");
        for up in &unloaded_cov_positions {
            let ufloor = collision::raycast_world([up[0], up[1], up[2] + 4.0], [0.0, 0.0, -1.0], 24.0, col)
                .map(|h| (up[2] + 4.0) - h.t)
                .expect("unloaded Covenant must be over solid LZ ground");
            assert!(ufloor > 55.0, "unloaded Covenant dropped off cliff! pos={up:?} floor={ufloor:.2}");
        }
        assert!(max_exit_z > 95.0, "lz_cship should climb cleanly on exit, max_exit_z={max_exit_z:.1}");

        // Verify a30 retail music cues & hash-matched stop
        assert!(saw_intro_music, "a30_insertion_music should start at intro");
        assert!(saw_a30_01_start, "levels\\a30\\music\\a30_01 should start on LZ wake");
        assert!(saw_a30_01_alt, "a30_01 alternate should trigger on dropship drop");
        assert!(saw_a30_01_hash_stop, "sound_looping_stop must emit exact hash 0xc14fa645 for a30_01");
    }

    #[test]
    fn character_collision_blocks_walkthrough_supports_headstand_and_preserves_walls() {
        use pack_format::prop_pack::*;
        extern crate std;
        let floor = [
            make_collision_tri([-20.0, -20.0, 0.0], [20.0, -20.0, 0.0], [20.0, 20.0, 0.0]),
            make_collision_tri([-20.0, -20.0, 0.0], [20.0, 20.0, 0.0], [-20.0, 20.0, 0.0]),
            // Solid wall at x = -1.0
            make_collision_tri([-1.0, -10.0, 0.0], [-1.0, 10.0, 0.0], [-1.0, 10.0, 4.0]),
            make_collision_tri([-1.0, -10.0, 0.0], [-1.0, 10.0, 4.0], [-1.0, -10.0, 4.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);

        // 1. Player walking straight into an enemy Elite is solidly blocked (never passes through!)
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let ei = w.spawn_enemy(3, [1.2, 0.0, 0.0], core::f32::consts::PI, None).unwrap();
        let mut fwd = ControlValues::default();
        fwd.move_forward = 1.0;
        for _ in 0..45 {
            w.tick_controls_world(fwd, col);
        }
        let px = w.player().pos[0];
        let ex = w.bipeds[ei].pos[0];
        assert!(ex - px >= 0.44, "Player must NOT walk through enemy! px={px:.3} ex={ex:.3}");

        // 2. Dead bodies are walkthrough (once killed, player walks right past)
        w.bipeds[ei].health = 0.0;
        w.bipeds[ei].on_ground = true;
        for _ in 0..30 {
            w.tick_controls_world(fwd, col);
        }
        assert!(w.player().pos[0] > ex + 0.5, "Player should walk over dead corpses cleanly");

        // 3. Head-standing: dropping onto another living character's head supports the player
        let mut w2 = World::new([2.0, 0.0, 0.72], 0.0);
        let _mi = w2.spawn_ai_actor(5, 0, 0, [2.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
        w2.bipeds[0].vel[2] = -0.5;
        w2.bipeds[0].on_ground = false;
        w2.resolve_biped_collisions(col);
        assert!(w2.player().on_ground, "Landing on top of a character's head should ground the player");
        assert!((w2.player().pos[2] - PLAYER_HEIGHT_STAND).abs() < 0.02, "Head-stand Z should equal standing height");

        // 4. Zero-wall-clipping guard: enemy squeezing player against wall at x = -1.0 NEVER pushes player past x = -1.0
        let mut w3 = World::new([-0.74, 0.0, 0.0], 0.0);
        let ej = w3.spawn_enemy(3, [-0.55, 0.0, 0.0], core::f32::consts::PI, None).unwrap();
        w3.resolve_biped_collisions(col);
        assert!(w3.player().pos[0] > -0.99, "Character collision must NEVER push player through a BSP wall! x={}", w3.player().pos[0]);
        assert!(w3.bipeds[ej].pos[0] - w3.player().pos[0] >= 0.44, "Enemy should yield away from wall instead! dx={}", w3.bipeds[ej].pos[0] - w3.player().pos[0]);

        // 5. Scripted `PROP_MODEL_BIPED` NPC (e.g. Captain Keyes / Crewman in props.hpak) blocks player too!
        let mut pbuf: std::vec::Vec<u8> = std::vec::Vec::new();
        let hsz = core::mem::size_of::<PropPackHeader>();
        pbuf.resize(hsz, 0);
        let models_off = pbuf.len() as u32;
        let mut mdl = PackPropModel::default();
        mdl.flags = PROP_MODEL_BIPED;
        mdl.radius = 0.65;
        let mb = unsafe { core::slice::from_raw_parts(&mdl as *const _ as *const u8, core::mem::size_of::<PackPropModel>()) };
        pbuf.extend_from_slice(mb);
        while pbuf.len() % 4 != 0 { pbuf.push(0); }
        let placements_off = pbuf.len() as u32;
        let pl = PackPropPlacement {
            kind: PROP_KIND_SCENERY, subtype: 0, model_index: 0, name_index: -1, bsp_mask: 0xFFFF,
            pos: [3.0, 0.0, 0.0], rot: [0.0; 3], radius: 0.65, transition_ticks: 0, open_hold_ticks: 0, flags: 0, power_group: -1, pos_group: -1,
        };
        let lb = unsafe { core::slice::from_raw_parts(&pl as *const _ as *const u8, core::mem::size_of::<PackPropPlacement>()) };
        pbuf.extend_from_slice(lb);
        let hdr = PropPackHeader {
            magic: PROP_PACK_MAGIC,
            version: PROP_PACK_VERSION,
            model_count: 1,
            models_off,
            tex_count: 0,
            tex_off: placements_off,
            placement_count: 1,
            placements_off,
            name_count: 0,
            names_off: placements_off,
            pickup_model_idx: [u16::MAX; 9],
            _pad_u16: 0,
            gameplay: PackGameplayGlobals::default(),
            starting_profile: PackStartingProfile::default(),
        };
        let hb = unsafe { core::slice::from_raw_parts(&hdr as *const _ as *const u8, hsz) };
        pbuf[..hsz].copy_from_slice(hb);

        let col_npc = CollisionWorld::from_flat(&floor).with_props(&pbuf, 1);
        let mut w4 = World::new([2.7, 0.0, 0.0], 0.0);
        w4.bipeds[0].vel[0] = 2.0;
        w4.resolve_biped_collisions(col_npc);
        assert!(w4.player().pos[0] <= 2.53, "Scripted PROP_MODEL_BIPED NPC must push player out! x={}", w4.player().pos[0]);
        assert!(w4.player().vel[0] <= 0.01, "Inward velocity into scripted NPC must be cancelled! vx={}", w4.player().vel[0]);
    }

    #[test]
    fn playfight_enemies_die_normally_to_player_and_grunt_headshot_and_wall_backed_hits_work() {
        let floor = [
            make_collision_tri([-20.0, -20.0, 0.0], [20.0, -20.0, 0.0], [20.0, 20.0, 0.0]),
            make_collision_tri([-20.0, -20.0, 0.0], [20.0, 20.0, 0.0], [-20.0, 20.0, 0.0]),
            // Solid wall at x = 6.20 right behind a Grunt at x = 6.00
            make_collision_tri([6.20, -10.0, 0.0], [6.20, 10.0, 0.0], [6.20, 10.0, 4.0]),
            make_collision_tri([6.20, -10.0, 0.0], [6.20, 10.0, 4.0], [6.20, -10.0, 4.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);

        // 1. Grunt in `playfight = true` (like a30 `first_wave` / `rubble_wave`) backed right up against a wall
        // MUST die in 1 M6D Pistol headshot (NEVER tank 10 shots at 40% HP!).
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.bipeds[0].active_weapon = 1; // M6D Pistol
        let gi = w.spawn_ai_actor(3, 1, 3, [6.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.bipeds[gi].playfight = true;
        // Aim at Grunt's actual head (+0.40) from player eye (+0.62) over 6.0 wu
        w.bipeds[0].pitch = (0.40 - PLAYER_EYE_STAND) / 6.0;
        let mut fire = ControlValues::default();
        fire.fire = true;
        w.tick_controls_world(fire, col);
        assert!(w.bipeds[gi].health <= 0.0, "1 M6D Pistol headshot must kill a playfight Grunt even backed against a wall! hp={}", w.bipeds[gi].health);

        // 2. Body shots on a playfight Grunt kill in 2 M6D Pistol shots (25 x 2 = 50 >= 45 HP), while AI-vs-AI respects playfight floor!
        let mut w2 = World::new([0.0, 0.0, 0.0], 0.0);
        w2.bipeds[0].active_weapon = 1;
        let g2 = w2.spawn_ai_actor(3, 1, 3, [5.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w2.bipeds[g2].playfight = true;
        // AI-vs-AI damage keeps playfight Grunt at 40% HP floor
        w2.bipeds[g2].apply_damage_ext(200.0, false);
        assert!(w2.bipeds[g2].health > 15.0, "AI-vs-AI damage must still honor playfight 40% floor");
        // Player body shot finishes it immediately
        w2.bipeds[0].pitch = (0.24 - PLAYER_EYE_STAND) / 5.0;
        w2.tick_controls_world(fire, col);
        assert!(w2.bipeds[g2].health <= 0.0, "Player Pistol body shot must finish playfight Grunt! hp={}", w2.bipeds[g2].health);
    }

    #[test]
    fn campaign_hunter_fuel_rod_matador_lunge_and_pair_rage_parity() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let h1 = w.spawn_ai_actor(ai::ACTOR_HUNTER, TEAM_COVENANT, 2, [12.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        let h2 = w.spawn_ai_actor(ai::ACTOR_HUNTER, TEAM_COVENANT, 2, [15.0, 3.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.ai[h1].alert_ticks = 300;
        w.ai[h1].react_ticks = 0;
        w.ai[h1].surprise_ticks = 0;
        // 1. Hunter ignores landed grenades (retail `grenade_dive_chance = 0.0`)
        let _ = w.spawn_projectile(ProjectileKind::FragGrenade, 0, [11.5, 0.5, 0.1], [0.0; 3], 60);
        let view = crate::ai::AiViewParams::from_player(&w);
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert_eq!(w.ai[h1].evade_ticks, 0, "Hunter must NEVER dive/evade grenades");
        assert_eq!(w.ai[h1].behavior, crate::ai::AiBehavior::Attack);

        // 2. At mid-long range (12 wu), Hunter charges & fires explosive green Fuel Rod Cannon mortar!
        let mut fired_fuel_rod = false;
        for _ in 0..35 {
            w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
            if w.projectiles.iter().any(|p| p.active && p.kind == ProjectileKind::FuelRod) {
                fired_fuel_rod = true;
                break;
            }
        }
        assert!(fired_fuel_rod, "Hunter at 12 wu must charge and fire ProjectileKind::FuelRod mortar");

        // 3. At close range (<= 4.5 wu), Hunter commits to Matador Shield-Bash Lunge & enters exposed-back recovery!
        w.bipeds[h1].pos = [3.6, 0.0, 0.0];
        w.bipeds[h1].yaw = core::f32::consts::PI;
        w.ai[h1].charge_windup_ticks = 0;
        w.ai[h1].melee_cd = 0;
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert!(w.ai[h1].lunge_ticks > 0, "Close-range Hunter must trigger committed Matador shield-bash lunge");
        let locked_yaw = w.ai[h1].lunge_yaw;
        // Player sidesteps out of the way -> Hunter whiffs past and enters exposed-back recovery pause!
        w.bipeds[0].pos = [0.0, 4.5, 0.0];
        for _ in 0..22 {
            w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        }
        assert!(w.ai[h1].lunge_recover_ticks > 0, "Hunter must enter exposed-back recovery window after lunge");
        assert!((w.bipeds[h1].yaw - locked_yaw).abs() < 0.05, "Hunter must hold lunge_yaw during recovery exposing orange back");

        // 4. Killing Hunter 1 immediately triggers Pair-Bond Berserk Rage on sibling Hunter 2!
        assert!(!w.bipeds[h2].berserk);
        w.bipeds[h1].health = 0.0;
        w.record_kill_and_blood(0, h1, CollisionWorld::EMPTY);
        assert!(w.bipeds[h2].berserk, "Killing a Hunter must immediately trigger Pair-Bond Berserk on sibling Hunter");
    }

    #[test]
    fn campaign_jackal_overcharge_emp_and_flinch_cancel_parity() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let jk = w.spawn_ai_actor(ai::ACTOR_JACKAL, TEAM_COVENANT, 3, [8.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.ai[jk].alert_ticks = 300;
        w.ai[jk].special_fire_cd = 0;
        w.ai[jk].fire_cd = 0;
        w.ai[jk].react_ticks = 0;
        w.ai[jk].surprise_ticks = 0;
        let view = crate::ai::AiViewParams::from_player(&w);
        // 1. Jackal starts Overcharge green plasma charge & firing flinch cancels it!
        w.ai[jk].charge_windup_ticks = 18;
        w.bipeds[jk].flinch_ticks = 12;
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert_eq!(w.ai[jk].charge_windup_ticks, 0, "Flinch/stagger must cancel Jackal Overcharged Plasma Pistol windup");

        // 2. Complete overcharge fires OverchargedPlasma bolt that strips Master Chief's full shields on hit!
        w.bipeds[jk].flinch_ticks = 0;
        w.ai[jk].charge_windup_ticks = 2;
        for _ in 0..3 {
            w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        }
        assert!(
            w.projectiles.iter().any(|p| p.active && p.kind == ProjectileKind::OverchargedPlasma),
            "Jackal must release ProjectileKind::OverchargedPlasma EMP bolt after charge windup"
        );
        // Direct hit with OverchargedPlasma strips full player shields!
        w.bipeds[0].shield = 75.0;
        let _ = w.spawn_projectile(ProjectileKind::OverchargedPlasma, jk as u16, [1.2, 0.0, 0.45], [-10.0, 0.0, 0.0], 30);
        for _ in 0..8 {
            w.tick_controls(ControlValues::default(), &[]);
        }
        assert_eq!(w.bipeds[0].shield, 0.0, "Jackal OverchargedPlasma EMP hit must instantly drain player shields");
    }

    #[test]
    fn campaign_elite_reticle_evade_and_flush_grenade_parity() {
        // 1. Holding zoomed Sniper crosshair directly on Elite builds OpenCE perceived_danger -> combat-roll evade!
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.bipeds[0].zoom_level = 1;
        let ei = w.spawn_ai_actor(ai::ACTOR_ELITE, TEAM_COVENANT, 2, [10.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.ai[ei].alert_ticks = 300;
        w.ai[ei].evade_cd = 0;
        let view = crate::ai::AiViewParams::from_player(&w);
        let mut rolled = false;
        for _ in 0..80 {
            w.bipeds[ei].pos = [10.0, 0.0, 0.0]; // Keep under player's crosshair
            w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
            if w.ai[ei].evade_ticks > 0 {
                rolled = true;
                break;
            }
        }
        assert!(rolled, "Aiming zoomed crosshair steadily on an Elite must trigger OpenCE perceived_danger combat-roll");

        // 2. When player breaks LOS behind a wall, Elite uses last_known_pos (no wallhack) & throws a flush Plasma Grenade!
        let wall = [
            make_collision_tri([5.0, -4.0, -1.0], [5.0, 4.0, -1.0], [5.0, 4.0, 4.0]),
            make_collision_tri([5.0, -4.0, -1.0], [5.0, 4.0, 4.0], [5.0, -4.0, 4.0]),
        ];
        let col = CollisionWorld::from_flat(&wall);
        let mut w2 = World::new([0.0, 0.0, 0.0], 0.0);
        let e2 = w2.spawn_ai_actor(ai::ACTOR_ELITE, TEAM_COVENANT, 2, [10.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w2.ai[e2].alert_ticks = 300;
        w2.ai[e2].target_idx = 0;
        w2.ai[e2].last_known_pos = [3.5, 0.0, 0.0];
        w2.ai[e2].lost_sight_ticks = 45;
        w2.ai[e2].grenade_cd = 0;
        w2.bipeds[e2].grenades = 2;
        // Player sneaks far away behind the wall
        w2.bipeds[0].pos = [-8.0, 12.0, 0.0];
        let view2 = crate::ai::AiViewParams::from_player(&w2);
        let mut threw_flush = false;
        for _ in 0..35 {
            w2.ai[e2].grenade_cd = 0;
            w2.step_ai(col, &[], &[], view2, false);
            if w2.projectiles.iter().any(|p| p.active && p.kind == ProjectileKind::PlasmaGrenade) {
                threw_flush = true;
                break;
            }
        }
        assert!(threw_flush, "Elite must lob a flush PlasmaGrenade toward last_known_pos when player hides behind cover");
    }

    #[test]
    fn campaign_grunt_surprise_panic_and_cornered_parity() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let gr = w.spawn_ai_actor(ai::ACTOR_GRUNT, TEAM_COVENANT, 3, [4.5, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        // 1. Ambushing an unaware Grunt inside 6.0 wu triggers surprise_ticks + startle flee!
        assert_eq!(w.ai[gr].alert_ticks, 0);
        let view = crate::ai::AiViewParams::from_player(&w);
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert!(w.ai[gr].surprise_ticks > 0, "Unaware Grunt spotted at close range must experience Halo CE surprise delay");
        assert_eq!(w.ai[gr].behavior, crate::ai::AiBehavior::Flee, "Close ambush without nearby Elite must startle Grunt into fleeing");

        // 2. Cornered non-blind fleeing Grunt (`stuck_ticks >= 8`) turns and fights back (`unable_to_flee`)!
        w.ai[gr].blind_panic = false;
        w.ai[gr].stuck_ticks = 10;
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert_eq!(w.ai[gr].behavior, crate::ai::AiBehavior::Attack, "Cornered non-blind fleeing Grunt must fight back");

        // 3. Sticking a Grunt with a Plasma Grenade forces blind_panic that CANNOT be rallied even by a close Elite!
        let el = w.spawn_ai_actor(ai::ACTOR_ELITE, TEAM_COVENANT, 2, [5.5, 0.5, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.ai[el].behavior = crate::ai::AiBehavior::Attack;
        let pi = w.spawn_projectile(ProjectileKind::PlasmaGrenade, 0, [4.5, 0.0, 0.3], [0.0; 3], 60).unwrap();
        w.projectiles[pi].stuck_biped = gr as i16;
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert!(w.ai[gr].blind_panic, "Plasma-stuck Grunt must enter blind_panic");
        assert_eq!(w.ai[gr].behavior, crate::ai::AiBehavior::Flee, "Blind-panicked Grunt must keep fleeing even beside an Elite");
    }

    #[test]
    fn campaign_marine_lof_duck_no_melee_rush_and_crew_flee_parity() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        // 1. Friendly Marine directly in Chief's crosshair ray ducks (`crouch_in_line_of_fire`)!
        let m1 = w.spawn_ai_actor(ai::ACTOR_MARINE, TEAM_HUMAN, 0, [3.0, 0.05, 0.0], 0.0, 0, 0).unwrap();
        // 2. Unarmed Crewman flees when Covenant appear!
        let cr = w.spawn_ai_actor(ai::ACTOR_CREWMAN, TEAM_HUMAN, 0, [5.0, 2.0, 0.0], 0.0, 0, 0).unwrap();
        // 3. Close Elite at 2.6 wu from Marine: Marine must backpedal (negative push toward Elite), NEVER melee-rush!
        let el = w.spawn_ai_actor(ai::ACTOR_ELITE, TEAM_COVENANT, 2, [5.6, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.ai[m1].alert_ticks = 300;
        w.ai[cr].alert_ticks = 300;
        let view = crate::ai::AiViewParams::from_player(&w);
        w.step_ai(CollisionWorld::EMPTY, &[], &[], view, false);
        assert!(w.bipeds[m1].crouching, "Friendly Marine in Master Chief's crosshair must crouch out of line of fire");
        assert!(w.bipeds[m1].vel[0] <= 0.05, "Campaign Marine must backpedal from close Elite instead of suicidally melee-rushing! vx={}", w.bipeds[m1].vel[0]);
        assert_eq!(w.ai[cr].behavior, crate::ai::AiBehavior::Flee, "Unarmed Crewman must flee when Covenant are nearby");

        // 4. Player hitscan shot on an unalerted Covenant immediately alerts both victim AND nearby squadmate!
        let mut w2 = World::new([0.0, 0.0, 0.0], 0.0);
        w2.bipeds[0].active_weapon = 1; // Pistol
        let e1 = w2.spawn_ai_actor(ai::ACTOR_ELITE, TEAM_COVENANT, 2, [8.0, 0.0, 0.0], 0.0, 0, 0).unwrap(); // facing away!
        let e2 = w2.spawn_ai_actor(ai::ACTOR_ELITE, TEAM_COVENANT, 2, [10.0, 4.0, 0.0], 0.0, 0, 0).unwrap();
        assert_eq!(w2.ai[e1].alert_ticks, 0);
        assert_eq!(w2.ai[e2].alert_ticks, 0);
        w2.bipeds[0].pitch = (0.38 - PLAYER_EYE_STAND) / 8.0;
        let mut fire = ControlValues::default();
        fire.fire = true;
        w2.tick_controls(fire, &[]);
        assert!(w2.ai[e1].alert_ticks >= 200, "Hitscan-shot Elite must immediately alert and face attacker");
        assert!(w2.ai[e2].alert_ticks >= 180, "Nearby squadmate within 14 wu must immediately alert when ally is shot");
        let _ = el;
    }

    #[test]
    fn campaign_los_occluded_firing_pos_cover_parity() {
        // Wall blocking LOS at x = 8.0, y in [-1.5, 4.5]
        let wall = [
            make_collision_tri([8.0, -1.5, -1.0], [8.0, 4.5, -1.0], [8.0, 4.5, 4.0]),
            make_collision_tri([8.0, -1.5, -1.0], [8.0, 4.5, 4.0], [8.0, -1.5, 4.0]),
        ];
        let col = CollisionWorld::from_flat(&wall);
        let fps = [
            pack_format::PackFiringPos { pos: [9.0, -3.5, 0.0], group_index: 0, cluster_index: 0 }, // Open sight!
            pack_format::PackFiringPos { pos: [10.0, 1.5, 0.0], group_index: 0, cluster_index: 0 }, // Behind wall (LOS blocked)!
        ];
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let ei = w.spawn_ai_actor(ai::ACTOR_ELITE, TEAM_COVENANT, 2, [7.5, -2.5, 0.0], core::f32::consts::PI, 0, 2).unwrap();
        w.ai[ei].alert_ticks = 300;
        w.bipeds[ei].shield = w.bipeds[ei].max_shield * 0.20; // Enter TakeCover!
        let view = crate::ai::AiViewParams::from_player(&w);
        w.step_ai(col, &[], &fps, view, false);
        assert_eq!(w.ai[ei].behavior, crate::ai::AiBehavior::TakeCover);
        assert_eq!(w.ai[ei].chosen_fp, 1, "TakeCover must strongly prefer the LOS-occluded firing position behind the wall over an open one");
    }

    #[test]
    fn rocket_launcher_fire_2x_scope_splash_vehicle_launch_and_pickup_parity() {
        let floor = [
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, -30.0, 0.0], [30.0, 30.0, 0.0]),
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, 30.0, 0.0], [-30.0, 30.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::RocketLauncher, mag_ammo: 2, reserve_ammo: 4 };
        w.bipeds[0].active_weapon = 0;

        // 1. M41 SPNKr supports authentic 2x optical scope zoom (1x -> 2x -> 1x)!
        let mut zcv = ControlValues::default();
        zcv.scope_zoom = true;
        w.tick_controls_world(zcv, col);
        assert_eq!(w.player().zoom_level, 1, "Rocket Launcher must support 2x scope zoom");
        assert!(w.player().scoped);
        w.tick_controls_world(zcv, col);
        assert_eq!(w.player().zoom_level, 0, "Second scope tap returns Rocket Launcher to 1x");

        // 2. Spawn Elite + Warthog at x=8.0 -> firing Rocket Launcher launches Rocket, kills Elite, & flips Warthog!
        let ei = w.spawn_ai_actor(ai::ACTOR_ELITE, TEAM_COVENANT, 2, [8.0, 0.8, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        let vi = w.spawn_vehicle(vehicle::VehicleKind::Warthog, [8.5, -1.2, 0.0], 0.0).unwrap();
        w.bipeds[0].pitch = -0.04;
        let mut fcv = ControlValues::default();
        fcv.fire = true;
        w.tick_controls_world(fcv, col);
        assert_eq!(w.player().weapons[0].mag_ammo, 1, "Firing 1 rocket decrements 2-tube mag to 1");
        assert!(
            w.projectiles.iter().any(|p| p.active && p.kind == ProjectileKind::Rocket),
            "Rocket Launcher must spawn ProjectileKind::Rocket"
        );
        for _ in 0..35 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert!(w.bipeds[ei].health <= 0.0, "Rocket splash must obliterate nearby Elite! hp={}", w.bipeds[ei].health);
        assert!(w.vehicles[vi].vel[2] > 1.0 || w.vehicles[vi].pos[2] > 0.25, "Rocket blast must launch nearby Warthog!");

        // 3. Picking up a Rocket Launcher from the ground swaps cleanly and loads 2/4 ammo!
        let mut w2 = World::new([0.0, 0.0, 0.0], 0.0);
        w2.pickups[0] = props::SimPickup {
            active: true,
            is_weapon: true,
            subtype: pack_format::prop_pack::WEAP_SUB_ROCKET,
            model_index: 7,
            bsp_mask: 0xFFFF,
            pos: [0.4, 0.0, 0.0],
            yaw: 0.0,
            ammo_loaded: 2,
            ammo_reserve: 4,
            is_dynamic_drop: false,
            ..props::SimPickup::EMPTY
        };
        let mut ucv = ControlValues::default();
        ucv.use_action = true;
        w2.tick_controls_world(ucv, col);
        assert_eq!(w2.player().weapons[0].kind, WeaponKind::RocketLauncher);
        assert_eq!(w2.player().weapons[0].mag_ammo, 2);
        assert_eq!(w2.player().weapons[0].reserve_ammo, 4);
    }

    #[test]
    fn other_biped_shields_only_emit_3d_external_pop_with_distance_falloff() {
        let floor = [
            make_collision_tri([-80.0, -80.0, 0.0], [80.0, -80.0, 0.0], [80.0, 80.0, 0.0]),
            make_collision_tri([-80.0, -80.0, 0.0], [80.0, 80.0, 0.0], [-80.0, 80.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        let bi = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [40.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
        w.bipeds[bi].max_shield = 75.0;
        w.bipeds[bi].shield = 75.0;

        // 1. Chipping a remote Spartan's shield down to low (not depleted yet) emits ZERO visor/shield HUD sounds!
        w.audio_queue.clear_tick();
        let ps = w.bipeds[bi].shield;
        let ph = w.bipeds[bi].health;
        w.bipeds[bi].apply_damage_ext(65.0, false); // shield = 10.0 (low!)
        w.emit_damage_audio(bi, ps, ph);
        for ev in w.audio_queue.slice() {
            assert!(
                !matches!(
                    ev.sound_id,
                    pack_format::SoundId::ShieldHit
                        | pack_format::SoundId::ShieldLow
                        | pack_format::SoundId::ShieldDepleted
                        | pack_format::SoundId::ShieldCharge
                        | pack_format::SoundId::ShieldPopExt
                ),
                "Other player's non-depleted/low shield must NOT play shield audio: {:?}",
                ev
            );
        }

        // 2. Breaking the remote Spartan's shield emits ONLY 3D external ShieldPopExt (never 2D HUD ShieldDepleted)!
        w.audio_queue.clear_tick();
        let ps2 = w.bipeds[bi].shield;
        let ph2 = w.bipeds[bi].health;
        w.bipeds[bi].apply_damage_ext(20.0, false); // shield -> 0.0!
        w.emit_damage_audio(bi, ps2, ph2);
        let pop_ev = w.audio_queue.slice().iter().find(|e| e.sound_id == pack_format::SoundId::ShieldPopExt)
            .expect("External shield break must emit SoundId::ShieldPopExt");
        assert!(!pop_ev.is_2d, "External shield pop must be 3D spatialized");
        assert!(!w.audio_queue.slice().iter().any(|e| matches!(
            e.sound_id,
            pack_format::SoundId::ShieldDepleted | pack_format::SoundId::ShieldLow | pack_format::SoundId::ShieldCharge
        )), "Other player's shield break must never trigger player visor HUD sounds");

        // 3. Distance attenuation relative to player: close loud, mid attenuated, far (40 wu) completely silent!
        let (rmin, rmax) = pack_format::SoundId::ShieldPopExt.default_range();
        assert!(rmin > 0.0 && rmax > rmin, "ShieldPopExt must have positive 3D distance range");
        let (g_close, _) = audio::compute_spatial_gain_pan([0.0, 0.0, 0.0], [0.0, -1.0, 0.0], [2.0, 0.0, 0.0], rmin, rmax, pop_ev.is_2d, pop_ev.volume);
        let (g_mid, _) = audio::compute_spatial_gain_pan([0.0, 0.0, 0.0], [0.0, -1.0, 0.0], [13.5, 0.0, 0.0], rmin, rmax, pop_ev.is_2d, pop_ev.volume);
        let (g_far, _) = audio::compute_spatial_gain_pan([0.0, 0.0, 0.0], [0.0, -1.0, 0.0], pop_ev.pos, rmin, rmax, pop_ev.is_2d, pop_ev.volume);
        assert!(g_close > 0.80, "Close external shield pop should be audible: {}", g_close);
        assert!(g_mid > 0.10 && g_mid < g_close * 0.65, "Mid-range shield pop should attenuate smoothly: {}", g_mid);
        assert_eq!(g_far, 0.0, "Far-away shield pop (40 wu) must be completely silent!");

        // 4. Waiting through the remote Spartan's full shield recharge emits ZERO ShieldLow / ShieldCharge!
        w.bipeds[bi].shield_delay_ticks = 2;
        for _ in 0..110 {
            w.tick_controls_world(ControlValues::default(), col);
            for ev in w.audio_queue.slice() {
                assert!(
                    !matches!(ev.sound_id, pack_format::SoundId::ShieldLow | pack_format::SoundId::ShieldCharge),
                    "Other player's low/recharging energy bar must never emit HUD audio: {:?}",
                    ev
                );
            }
        }
        assert!(w.bipeds[bi].shield > 50.0, "Remote Spartan shield should still recharge visually & mechanically");
    }

    #[test]
    fn mp_round_end_holds_leaderboard_then_auto_restarts_clean_new_round() {
        let floor = [
            make_collision_tri([-200.0, -200.0, 0.0], [200.0, -200.0, 0.0], [200.0, 200.0, 0.0]),
            make_collision_tri([-200.0, -200.0, 0.0], [200.0, 200.0, 0.0], [-200.0, 200.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);
        let mut w = World::new([95.0, -157.5, 1.75], 2.15);
        w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        w.mp_config.mode = pack_format::campaign::MpMode::TeamSlayer;
        w.mp_config.score_limit = 3;
        w.mp_config.team1_bots = 2;
        w.mp_config.team2_bots = 3;
        let spawned = w.spawn_bloodgulch_bots();
        assert_eq!(spawned, 5);
        assert_eq!(w.mp_round_number, 1);

        // Score winning kills for Team 0 -> triggers mp_winner == 0 & 240-tick (8.0s) leaderboard countdown!
        let enemy_idx = (1..MAX_BIPEDS).find(|&i| w.bipeds[i].active && w.bipeds[i].team == 1).unwrap();
        for _ in 0..3 {
            w.bipeds[enemy_idx].health = 0.0;
            w.record_kill_and_blood(w.player_index, enemy_idx, col);
        }
        assert_eq!(w.mp_winner, 0, "Team 0 must win at score_limit");
        assert_eq!(w.mp_scores[0], 3);
        assert_eq!(w.mp_round_end_ticks, MP_ROUND_END_HOLD_TICKS);

        // Simulate 239 ticks of leaderboard display: winner & final scores remain frozen while countdown ticks down!
        for t in 0..(MP_ROUND_END_HOLD_TICKS - 1) {
            w.tick_controls_world(ControlValues { fire: true, move_forward: 1.0, ..ControlValues::default() }, col);
            w.step_multiplayer_slayer();
            assert_eq!(w.mp_winner, 0, "Leaderboard must remain active at tick {}", t);
            assert_eq!(w.mp_scores[0], 3, "Final score must stay frozen on leaderboard");
            assert!(!w.mp_round_restarted);
        }
        assert_eq!(w.mp_round_end_ticks, 1);

        // Next tick (tick 240 = 8.0s) automatically launches Round 2 with clean state!
        w.tick_controls_world(ControlValues::default(), col);
        w.step_multiplayer_slayer();
        assert!(w.mp_round_restarted, "Must signal renderer to reload map pickups on new round");
        assert_eq!(w.mp_round_number, 2);
        assert_eq!(w.mp_winner, -1, "Winner must clear on new round");
        assert_eq!(w.mp_scores, [0, 0], "Team scores must reset to 0 - 0");
        assert_eq!(w.mp_kills, 0);
        assert_eq!(w.mp_deaths, 0);
        assert_eq!(w.mp_round_end_ticks, 0);
        assert_eq!(w.bipeds[w.player_index].kills, 0);
        let active_bots = (1..MAX_BIPEDS).filter(|&i| w.bipeds[i].active).count();
        assert_eq!(active_bots, 5, "Must respawn exact bot count with no leaked bots");
        let active_veh = w.vehicles.iter().filter(|v| v.active).count();
        assert_eq!(active_veh, 8, "Must respawn exact 8 Blood Gulch vehicles cleanly (2 Warthogs, 2 Ghosts, 2 Scorpions, 2 Banshees)");
        assert!(w.blood_decals.iter().all(|d| !d.active), "Blood decals must clear between rounds");

        // Next tick clears the one-shot restart flag
        w.step_multiplayer_slayer();
        assert!(!w.mp_round_restarted);
    }

    #[test]
    fn battlecreek_and_bloodgulch_all_spawns_and_respawns_land_on_solid_floor_never_void() {
        extern crate std;
        use std::format;
        let home = std::env::var("HOME").unwrap_or_default();
        for (code, mid) in [
            ("beavercreek", pack_format::campaign::BATTLE_CREEK_MISSION_ID),
            ("bloodgulch", pack_format::campaign::BLOOD_GULCH_MISSION_ID),
        ] {
            let path = format!("{}/.config/ppsspp/PSP/GAME/HALO/packs/{}/bsp0.hpak", home, code);
            let Ok(bytes) = std::fs::read(&path) else { continue; };
            let hdr = pack_format::parse_header(&bytes).expect("valid pack header");
            let (ch, cells, tris) = pack_format::pack_collision(&bytes, hdr).expect("collision");
            let col = CollisionWorld::from_pack(ch, cells, tris);

            // 1. Test full 8v8 initial bot spawns on real BSP collision for 60 ticks (none fall through floor!)
            let mut w = World::new(ch.spawn_pos, ch.spawn_facing);
            w.script_vm.mission_id = mid;
            w.mp_config.team1_bots = 8;
            w.mp_config.team2_bots = 8;
            if mid == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
                w.spawn_bloodgulch_bots();
            } else {
                w.spawn_battlecreek_bots();
            }
            for _ in 0..60 {
                w.tick_controls_world(ControlValues::default(), col);
                w.step_multiplayer_slayer_with_col(Some(col));
            }
            for i in 0..MAX_BIPEDS {
                if w.bipeds[i].active {
                    assert!(
                        w.bipeds[i].health > 0.0 && w.bipeds[i].pos[2] > -2.0,
                        "{} biped {} fell into void on spawn! pos={:?} hp={}",
                        code, i, w.bipeds[i].pos, w.bipeds[i].health
                    );
                }
            }

            // 2. Test EVERY player respawn slot (team 0 & team 1, sidx 0..4) against real BSP collision!
            for team in 0..=1u8 {
                for slot in 0..4u32 {
                    let mut wr = World::new(ch.spawn_pos, ch.spawn_facing);
                    wr.script_vm.mission_id = mid;
                    wr.mp_config.player_team = team;
                    wr.mp_config.team1_bots = 0;
                    wr.mp_config.team2_bots = 0;
                    if mid == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
                        wr.spawn_bloodgulch_bots();
                    } else {
                        wr.spawn_battlecreek_bots();
                    }
                    // Force player death & trigger respawn on exact slot `slot`
                    wr.bipeds[0].health = 0.0;
                    wr.death_cam_ticks = 90;
                    wr.tick_count = slot;
                    wr.step_multiplayer_slayer_with_col(Some(col));
                    assert!(wr.bipeds[0].health > 0.0, "{} team={} slot={} failed to respawn", code, team, slot);
                    let respawn_pos = wr.bipeds[0].pos;
                    for t in 0..60 {
                        wr.tick_controls_world(ControlValues::default(), col);
                        wr.step_multiplayer_slayer_with_col(Some(col));
                        assert!(
                            wr.bipeds[0].health > 0.0 && wr.bipeds[0].pos[2] > -2.0,
                            "{} team={} slot={} respawned at {:?} and fell through map at t={} pos={:?}!",
                            code, team, slot, respawn_pos, t, wr.bipeds[0].pos
                        );
                    }
                    assert!(
                        wr.bipeds[0].on_ground,
                        "{} team={} slot={} not grounded after 60 ticks! pos={:?}",
                        code, team, slot, wr.bipeds[0].pos
                    );
                    if mid == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
                        let eye = wr.bipeds[0].eye_pos();
                        let (sy, cy) = sim_sin_cos(wr.bipeds[0].yaw);
                        let clear_t = collision::raycast_world(eye, [cy, sy, 0.0], 12.0, col).map_or(12.0, |h| h.t);
                        assert!(
                            clear_t >= 3.5,
                            "Battle Creek respawn team={} slot={} faces a wall at {:.2} wu! pos={:?} yaw={:.2}",
                            team, slot, clear_t, wr.bipeds[0].pos, wr.bipeds[0].yaw
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn player_emits_red_human_blood_and_zoomed_sniper_hitbox_is_tight() {
        let floor = [
            make_collision_tri([-100.0, -100.0, 0.0], [100.0, -100.0, 0.0], [100.0, 100.0, 0.0]),
            make_collision_tri([-100.0, -100.0, 0.0], [100.0, 100.0, 0.0], [-100.0, 100.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        // 1. Player is a human Spartan (model_id == 14) and MUST emit RED blood on death, never alien purple!
        assert_eq!(w.player().model_id, 14);
        assert!(!w.player().has_alien_blood(), "Player must NEVER bleed alien purple blood!");
        w.bipeds[0].health = 0.0;
        w.record_kill_and_blood(1, 0, col);
        assert!(
            w.blood_decals.iter().any(|d| d.active && d.kind == DECAL_BLOOD_RED),
            "Player death must leave RED human blood stain"
        );
        assert!(
            w.blood_decals.iter().all(|d| !d.active || d.kind != DECAL_BLOOD_ALIEN),
            "Player death must NEVER leave alien purple blood stain!"
        );

        // 2. Sniper Rifle zoomed 10x must MISS when aimed 1.1 deg (0.019 rad) off-target at 35 wu,
        //    and HIT cleanly when aimed dead-on inside the tight scope reticle!
        let mut ws = World::new([0.0, 0.0, 0.0], 0.0);
        ws.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::SniperRifle, mag_ammo: 4, reserve_ammo: 16 };
        ws.bipeds[0].active_weapon = 0;
        ws.bipeds[0].zoom_level = 2; // 10x zoom!
        ws.bipeds[0].scoped = true;
        let ti = ws.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [35.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        let start_sh = ws.bipeds[ti].shield;
        let start_hp = ws.bipeds[ti].health;
        // Aim 0.019 rad (~1.1 deg = ~0.66 wu off-center at 35 wu) to the left -> MUST MISS!
        ws.bipeds[0].yaw = 0.019;
        ws.bipeds[0].pitch = -0.002;
        ws.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
        assert!(
            !ws.last_shot_hit && (ws.bipeds[ti].shield - start_sh).abs() < 0.01 && (ws.bipeds[ti].health - start_hp).abs() < 0.01,
            "10x zoomed Sniper shot 1.1 deg wide must MISS! hit={} sh={} hp={}",
            ws.last_shot_hit, ws.bipeds[ti].shield, ws.bipeds[ti].health
        );
        // Aim dead-on (yaw = 0.0) after cooldown -> MUST HIT cleanly!
        for _ in 0..20 {
            ws.tick_controls_world(ControlValues::default(), col);
        }
        ws.bipeds[0].yaw = 0.0;
        ws.bipeds[0].pitch = -0.002;
        ws.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
        let mut hit_after_flight = ws.last_shot_hit;
        for _ in 0..4 {
            ws.tick_controls_world(ControlValues::default(), col);
            hit_after_flight |= ws.last_shot_hit;
        }
        assert!(hit_after_flight, "Dead-on 10x Sniper shot must register cleanly after air travel!");
    }

    #[test]
    fn mp_bloodgulch_red_and_blue_bot_teams_are_symmetric_and_balanced() {
        let floor = [
            make_collision_tri([20.0, -180.0, 0.45], [120.0, -180.0, 0.45], [120.0, -60.0, 0.45]),
            make_collision_tri([20.0, -180.0, 0.45], [120.0, -60.0, 0.45], [20.0, -60.0, 0.45]),
        ];
        let col = collision::CollisionWorld::from_flat(&floor);
        let mut w = World::new([95.0, -157.5, 1.75], 2.15);
        w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        w.difficulty = pack_format::campaign::Difficulty::Normal;
        w.mp_config.mode = pack_format::campaign::MpMode::TeamSlayer;
        w.mp_config.team1_bots = 4;
        w.mp_config.team2_bots = 4;
        w.mp_config.score_limit = 50;
        let spawned = w.spawn_bloodgulch_bots();
        assert_eq!(spawned, 8);
        // Move inactive player out of sight so we test pure 4v4 Red vs Blue bot symmetry
        w.bipeds[0].pos = [115.0, -175.0, 0.45];
        w.bipeds[0].active = false;
        let view = ai::AiViewParams::from_player(&w);
        for _ in 0..2700 {
            w.tick_controls_world(ControlValues::default(), col);
            w.step_ai(col, &[], &[], view, true);
            w.step_multiplayer_slayer_with_col(Some(col));
        }
        let r = w.mp_scores[0];
        let b = w.mp_scores[1];
        assert!(r >= 4 && b >= 4, "Both teams must actively score kills! got Red={r} Blue={b}");
        let hi = r.max(b) as f32;
        let lo = r.min(b).max(1) as f32;
        assert!(hi / lo <= 2.2, "Red vs Blue AI must be reasonably balanced, not a blowout! got Red={r} Blue={b}");
    }
    #[test]
    fn mp_normal_bot_detects_and_returns_fire_at_elevated_sniper() {
        let floor = [
            make_collision_tri([-40.0, -40.0, 0.0], [60.0, -40.0, 0.0], [60.0, 40.0, 0.0]),
            make_collision_tri([-40.0, -40.0, 0.0], [60.0, 40.0, 0.0], [-40.0, 40.0, 0.0]),
        ];
        let col = collision::CollisionWorld::from_flat(&floor);
        // Player camping 28 wu away & +4.8 wu high with zoomed Sniper Rifle
        let mut w = World::new([28.0, 0.0, 4.8], core::f32::consts::PI);
        w.script_vm.mission_id = pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        w.difficulty = pack_format::campaign::Difficulty::Normal;
        w.bipeds[0].team = 0;
        w.bipeds[0].zoom_level = 1;
        w.bipeds[0].scoped = true;
        let bi = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 1, 0, [0.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
        // Simulate sniper tagging the bot on the ground from high cliff
        let prev_sh = w.bipeds[bi].shield;
        w.bipeds[bi].apply_damage(25.0);
        w.notify_ai_damaged(bi, 0, 25.0, prev_sh);
        assert_eq!(w.ai[bi].revenge_idx, 0);
        assert!(w.ai[bi].revenge_ticks >= 200);

        let view = ai::AiViewParams::from_player(&w);
        let mut fired_upward = false;
        let mut saw_positive_pitch = false;
        for _ in 0..90 {
            w.bipeds[0].pos = [28.0, 0.0, 4.8];
            w.bipeds[0].vel = [0.0; 3];
            w.tick_controls_world(ControlValues::default(), col);
            let st = w.step_ai(col, &[], &[], view, true);
            if st.shots_fired > 0 {
                if w.bipeds[bi].pitch > 0.08 {
                    saw_positive_pitch = true;
                }
                if w.projectiles.iter().any(|pr| pr.active && pr.owner_biped == bi as u16 && pr.vel[2] > 0.5) {
                    fired_upward = true;
                }
            }
        }
        assert!(saw_positive_pitch, "Normal MP bot must aim upward at elevated sniper! pitch={}", w.bipeds[bi].pitch);
        assert!(fired_upward, "Normal MP bot must actively return upward fire at elevated sniper camper!");
    }

    #[test]
    fn ground_pickups_snaps_floating_items_to_bsp_floor() {
        let floor = [
            make_collision_tri([-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0]),
            make_collision_tri([-10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]),
        ];
        let col = collision::CollisionWorld::from_flat(&floor);
        let mut w = World::new([-6.0, 0.0, 0.0], 0.0);
        w.pickups[0] = props::SimPickup {
            active: true,
            is_weapon: true,
            subtype: pack_format::prop_pack::WEAP_SUB_SNIPER,
            model_index: 4,
            bsp_mask: 0xFFFF,
            pos: [2.0, 0.0, 1.85], // floating 1.85 wu above floor!
            spawn_pos: [2.0, 0.0, 1.85],
            ..props::SimPickup::EMPTY
        };
        w.pickups[1] = props::SimPickup {
            active: true,
            is_weapon: false,
            subtype: pack_format::prop_pack::EQIP_SUB_OVERSHIELD,
            model_index: 5,
            bsp_mask: 0xFFFF,
            pos: [3.0, 1.0, 1.40], // floating 1.40 wu above floor!
            spawn_pos: [3.0, 1.0, 1.40],
            ..props::SimPickup::EMPTY
        };
        w.tick_controls_world(ControlValues::default(), col);
        assert!((w.pickups[0].pos[2] - 0.06).abs() < 0.02, "Floating Sniper must snap cleanly onto floor! z={}", w.pickups[0].pos[2]);
        assert!((w.pickups[1].pos[2] - 0.18).abs() < 0.02, "Floating Overshield must snap cleanly onto floor! z={}", w.pickups[1].pos[2]);
        assert!(w.pickups[0].grounded && w.pickups[1].grounded);
    }

    #[test]
    fn overshield_grants_3x_shield_sfx_hud_and_mp_timed_respawn() {
        let floor = [
            make_collision_tri([-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0]),
            make_collision_tri([-10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]),
        ];
        let col = collision::CollisionWorld::from_flat(&floor);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        w.pickups[0] = props::SimPickup {
            active: true,
            is_weapon: false,
            subtype: pack_format::prop_pack::EQIP_SUB_OVERSHIELD,
            model_index: 10,
            bsp_mask: 0xFFFF,
            pos: [0.1, 0.0, 0.18],
            spawn_pos: [0.1, 0.0, 0.18],
            ..props::SimPickup::EMPTY
        };
        w.tick_controls_world(ControlValues::default(), col);
        let p = &w.bipeds[0];
        assert!((p.shield - p.max_shield * 3.0).abs() < 0.5, "Overshield must grant 3x shield! got {}", p.shield);
        assert_eq!(p.overshield_charge_ticks, 45);
        assert_eq!(w.pickup_hud.flash_kind, 2, "Must flash Picked up Overshield");
        assert!(w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::OvershieldPickup));
        assert!(!w.pickups[0].active);
        assert_eq!(w.pickups[0].respawn_ticks, 1800, "MP Overshield must respawn in 60s (1800 ticks)");
        // Move player away & verify surge holds 3x, then decays smoothly, and Overshield respawns after 1800 ticks!
        w.bipeds[0].pos = [5.0, 0.0, 0.0];
        for _ in 0..45 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        let sh_after_surge = w.bipeds[0].shield;
        assert!((sh_after_surge - w.bipeds[0].max_shield * 3.0).abs() < 0.5, "Overshield must hold full 3x during surge");
        for _ in 0..60 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert!(w.bipeds[0].shield < sh_after_surge - 1.0 && w.bipeds[0].shield > w.bipeds[0].max_shield, "Overshield must decay slowly toward 1x");
        for _ in 0..1700 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert!(w.pickups[0].active, "MP Overshield must respawn cleanly after 60 seconds!");
    }

    #[test]
    fn mp_kill_feed_medals_and_jeff_steitzer_announcer_queue() {
        let floor = [
            make_collision_tri([-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0]),
            make_collision_tri([-10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]),
        ];
        let col = collision::CollisionWorld::from_flat(&floor);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        w.mp_config.mode = pack_format::campaign::MpMode::TeamSlayer;
        w.mp_config.score_limit = 10;
        let _ = w.spawn_battlecreek_bots();
        // Opening Team Slayer announcer voice must be queued!
        let mut played_ann = [false; 64];
        for _ in 0..25 {
            w.tick_controls_world(ControlValues::default(), col);
            for ev in w.audio_queue.slice() {
                if (ev.sound_id as usize) < played_ann.len() {
                    played_ann[ev.sound_id as usize] = true;
                }
            }
        }
        assert!(played_ann[pack_format::SoundId::AnnTeamSlayer as usize], "Match start must play Team Slayer announcer!");

        // Pick an enemy bot slot and score 10 rapid kills (triggers Double, Triple, Killtacular, Killing Spree, Running Riot, Game Over!)
        let enemy_idx = (1..MAX_BIPEDS).find(|&i| w.bipeds[i].active && w.bipeds[i].team != w.bipeds[0].team).unwrap();
        let mut saw_double = false;
        let mut saw_triple = false;
        let mut saw_killtac = false;
        let mut saw_spree = false;
        let mut saw_riot = false;
        for k in 1..=10 {
            w.record_kill_and_blood(0, enemy_idx, col);
            if k == 1 {
                assert!(w.mp_kill_feed[0].active && w.mp_kill_feed[0].killer_is_player, "Kill feed must record kill");
                assert!(w.mp_you_killed_ticks > 0, "Personal You killed X callout must trigger");
            }
            if w.mp_medals.iter().any(|m| m.kind == MEDAL_DOUBLE_KILL) { saw_double = true; }
            if w.mp_medals.iter().any(|m| m.kind == MEDAL_TRIPLE_KILL) { saw_triple = true; }
            if w.mp_medals.iter().any(|m| m.kind == MEDAL_KILLTACULAR) { saw_killtac = true; }
            if w.mp_medals.iter().any(|m| m.kind == MEDAL_KILLING_SPREE) { saw_spree = true; }
            if w.mp_medals.iter().any(|m| m.kind == MEDAL_RUNNING_RIOT) { saw_riot = true; }
            // Step 15 ticks (well inside 120-tick multi-kill window) so announcer drains cleanly
            for _ in 0..15 {
                w.tick_controls_world(ControlValues::default(), col);
                for ev in w.audio_queue.slice() {
                    if (ev.sound_id as usize) < played_ann.len() {
                        played_ann[ev.sound_id as usize] = true;
                    }
                }
            }
        }
        // Drain remaining announcer queue (including Game Over while mp_winner >= 0!)
        for _ in 0..160 {
            w.tick_controls_world(ControlValues::default(), col);
            for ev in w.audio_queue.slice() {
                if (ev.sound_id as usize) < played_ann.len() {
                    played_ann[ev.sound_id as usize] = true;
                }
            }
        }
        assert!(saw_double && saw_triple && saw_killtac && saw_spree && saw_riot,
            "All 5 Halo CE medals must trigger: dbl={saw_double} trp={saw_triple} kt={saw_killtac} spr={saw_spree} riot={saw_riot}");
        assert!(played_ann[pack_format::SoundId::AnnDoubleKill as usize], "Must play Double Kill!");
        assert!(played_ann[pack_format::SoundId::AnnTripleKill as usize], "Must play Triple Kill!");
        assert!(played_ann[pack_format::SoundId::AnnKilltacular as usize], "Must play Killtacular!");
        assert!(played_ann[pack_format::SoundId::AnnKillingSpree as usize], "Must play Killing Spree!");
        assert!(played_ann[pack_format::SoundId::AnnGameOver as usize], "Must play Game Over on match win!");
    }

    #[test]
    fn wave1_skill_medals_hitmarker_tiers_and_respawn_audio() {
        let floor = [
            make_collision_tri([-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0]),
            make_collision_tri([-10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]),
        ];
        let col = collision::CollisionWorld::from_flat(&floor);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        w.mp_config.mode = pack_format::campaign::MpMode::SlayerFfa;
        w.mp_config.score_limit = 15;
        let _ = w.spawn_battlecreek_bots();
        let enemy = (1..MAX_BIPEDS).find(|&i| w.bipeds[i].active && w.bipeds[i].team != w.bipeds[0].team).unwrap();

        // 1. Headshot + First Strike on kill #1
        w.bipeds[enemy].last_hit_flags = halo_net::play::KILL_FLAG_HEADSHOT;
        w.record_kill_and_blood(0, enemy, col);
        assert!(w.mp_medals.iter().any(|m| m.kind == MEDAL_FIRST_STRIKE));
        assert!(w.mp_medals.iter().any(|m| m.kind == MEDAL_HEADSHOT));
        assert_eq!(w.hitmarker_kind, HITMARKER_KILL);
        assert_eq!(w.hitmarker_audio_pending, HITMARKER_KILL);
        assert_eq!(w.bipeds[0].headshot_kills, 1);

        // 2. Sticky kill
        w.bipeds[enemy].last_hit_flags = halo_net::play::KILL_FLAG_STICKY;
        w.record_kill_and_blood(0, enemy, col);
        assert!(w.mp_medals.iter().any(|m| m.kind == MEDAL_STICKY));
        assert_eq!(w.bipeds[0].grenade_kills, 1);

        // 3. Backsmack kill
        w.bipeds[enemy].last_hit_flags = halo_net::play::KILL_FLAG_BACKSMACK;
        w.record_kill_and_blood(0, enemy, col);
        assert!(w.mp_medals.iter().any(|m| m.kind == MEDAL_BACKSMACK));
        assert_eq!(w.bipeds[0].melee_kills, 1);

        // 4. Splatter kill
        w.bipeds[enemy].last_hit_flags = halo_net::play::KILL_FLAG_SPLATTER;
        w.record_kill_and_blood(0, enemy, col);
        assert!(w.mp_medals.iter().any(|m| m.kind == MEDAL_SPLATTER));
        assert_eq!(w.bipeds[0].splatter_kills, 1);
        assert_eq!(w.bipeds[0].best_spree, 4);

        // 5. Authentic Halo CE respawn countdown & player respawn audio when local player dies in MP
        w.bipeds[0].health = 0.0;
        w.death_cam_ticks = 0;
        let mut saw_cd = 0u32;
        let mut saw_respawn = false;
        for _ in 0..95 {
            w.tick_controls_world(ControlValues::default(), col);
            for ev in w.audio_queue.slice() {
                if ev.sound_id == pack_format::SoundId::RespawnCountdown {
                    saw_cd += 1;
                } else if ev.sound_id == pack_format::SoundId::PlayerRespawn {
                    saw_respawn = true;
                }
            }
        }
        assert_eq!(saw_cd, 3, "Must play 3 Halo CE respawn countdown beeps (3, 2, 1)");
        assert!(saw_respawn, "Must play Halo CE player_respawn chime on respawn");
    }
    #[test]
    fn grenade_and_rocket_kills_launch_flying_arms_flailing_death_and_scream() {
        let floor = [
            make_collision_tri([-40.0, -40.0, 0.0], [40.0, -40.0, 0.0], [40.0, 40.0, 0.0]),
            make_collision_tri([-40.0, -40.0, 0.0], [40.0, 40.0, 0.0], [-40.0, 40.0, 0.0]),
        ];
        let col = collision::CollisionWorld::from_flat(&floor);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        // Weaken player slightly so close frag grenade kills Master Chief outright
        w.bipeds[0].shield = 20.0;
        w.bipeds[0].health = 40.0;
        // Detonate a Frag Grenade right in front of Master Chief!
        let _ = w.spawn_projectile(ProjectileKind::FragGrenade, 1, [0.55, 0.0, 0.12], [0.0, 0.0, 0.0], 1);
        let mut heard_scream = false;
        let mut peak_z = 0.0f32;
        let mut saw_airborne_clip = false;
        let mut saw_bounced = false;
        for _ in 0..64 {
            w.tick_controls_world(ControlValues::default(), col);
            for ev in w.audio_queue.slice() {
                if ev.sound_id == pack_format::SoundId::ChiefDeathViolent {
                    heard_scream = true;
                }
            }
            let p = &w.bipeds[0];
            if p.pos[2] > peak_z { peak_z = p.pos[2]; }
            if p.health <= 0.0 && p.death_flying && p.anim_clip == pack_format::ANIM_CLIP_AIRBORNE_DEAD {
                saw_airborne_clip = true;
            }
            if p.death_bounced {
                saw_bounced = true;
            }
        }
        let p = &w.bipeds[0];
        let horiz_dist = sqrtf_approx(p.pos[0] * p.pos[0] + p.pos[1] * p.pos[1]);
        assert!(p.health <= 0.0, "Grenade must kill weakened player");
        assert!(heard_scream, "Explosive kill must emit retail ChiefDeathViolent ('AAARGHHH!!') scream!");
        assert!(saw_airborne_clip, "Flying explosion death must play ANIM_CLIP_AIRBORNE_DEAD (arms-flailing)!");
        assert!(
            (0.45..=1.10).contains(&peak_z),
            "Frag grenade kill arc height must match retail Halo CE (~0.6-0.9 wu), got peak_z={peak_z:.2}"
        );
        assert!(
            (1.6..=3.6).contains(&horiz_dist),
            "Frag grenade kill flight distance must match retail Halo CE (~2.0-3.0 wu, not across the map!), got dist={horiz_dist:.2}"
        );
        assert!(saw_bounced, "Flying body must perform realistic ground-slam skip bounce!");
        assert!(!p.death_flying && p.on_ground, "After flight and bounce, corpse must settle cleanly on ground!");
        assert_eq!(p.anim_clip, pack_format::ANIM_CLIP_DIE, "Landed corpse must transition to landing-dead clip!");
        // Verify settled corpse stays 100% static (zero drift!)
        let settled_pos = p.pos;
        for _ in 0..12 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert!((w.bipeds[0].pos[0] - settled_pos[0]).abs() < 1e-4 && (w.bipeds[0].pos[1] - settled_pos[1]).abs() < 1e-4,
            "Settled explosive corpse must stay 100% static without drifting! settled={:?} now={:?} hp={} dcam={} dfly={}", settled_pos, w.bipeds[0].pos, w.bipeds[0].health, w.death_cam_ticks, w.bipeds[0].death_flying);

        // Verify Rocket Launcher kill (inst_accel=6.0 vs Frag 4.0): stronger than grenade, still bounded to retail ~4.1 wu!
        let mut wr = World::new([0.0, 0.0, 0.0], 0.0);
        wr.script_vm.mission_id = pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        wr.bipeds[0].health = 0.0;
        wr.bipeds[0].shield = 0.0;
        wr.launch_explosive_death(0, [0.55, 0.0, 0.12], 1.0, 1.35);
        let mut r_peak_z = 0.0f32;
        for _ in 0..72 {
            wr.tick_controls_world(ControlValues::default(), col);
            if wr.bipeds[0].pos[2] > r_peak_z {
                r_peak_z = wr.bipeds[0].pos[2];
            }
        }
        let r_dist = sqrtf_approx(wr.bipeds[0].pos[0] * wr.bipeds[0].pos[0] + wr.bipeds[0].pos[1] * wr.bipeds[0].pos[1]);
        assert!(
            r_dist > horiz_dist && (3.0..=5.4).contains(&r_dist),
            "Rocket kill flight distance must exceed Frag ({horiz_dist:.2}) yet stay within retail Halo CE (~4.1 wu), got dist={r_dist:.2} peak_z={r_peak_z:.2}"
        );
        assert!(
            (0.85..=1.55).contains(&r_peak_z),
            "Rocket kill arc height must stay within retail Halo CE (~1.1 wu), got peak_z={r_peak_z:.2}"
        );
        assert!(!wr.bipeds[0].death_flying && wr.bipeds[0].on_ground, "Rocket corpse must settle cleanly!");

        // Regression test: firing a Rocket Launcher steeply down at feet (`pitch = -1.15..-1.38`)
        // must ALWAYS detonate on the floor (never spawn underneath the terrain via `z_drop`!) and
        // launch the Spartan within the calibrated retail Halo CE distance/height bounds.
        for &pitch in &[-1.15f32, -1.20, -1.25, -1.38] {
            let mut wd = World::new([0.0, 0.0, 0.0], 0.0);
            wd.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
            wd.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::RocketLauncher, mag_ammo: 2, reserve_ammo: 8 };
            wd.bipeds[0].active_weapon = 0;
            wd.bipeds[0].pitch = pitch;
            let mut fire = ControlValues::default();
            fire.fire = true;
            wd.tick_controls_world(fire, col);
            for _ in 0..8 {
                wd.tick_controls_world(ControlValues::default(), col);
            }
            assert!(
                wd.bipeds[0].health <= 0.0,
                "Steep downward Rocket shot at pitch={pitch:.2} must detonate on the floor and kill shooter (never tunnel underground!)"
            );
            for _ in 0..64 {
                wd.tick_controls_world(ControlValues::default(), col);
            }
            let d = sqrtf_approx(wd.bipeds[0].pos[0] * wd.bipeds[0].pos[0] + wd.bipeds[0].pos[1] * wd.bipeds[0].pos[1]);
            assert!(
                d <= 5.4 && wd.bipeds[0].pos[2] >= -0.05,
                "Downward Rocket blast at pitch={pitch:.2} must stay grounded & bounded, got pos={:?} dist={d:.2}",
                wd.bipeds[0].pos
            );
        }
    }

    #[test]
    fn bullets_projectiles_blasts_and_ai_los_blocked_by_buildings_rocks_and_trees() {
        extern crate std;
        use pack_format::{PackCollisionCell, PackCollisionHeader, PackCollisionTri};

        // 1. Build a gridded BSP with a floor + a thin solid building wall at x = 4.0 (z: 0..4, y: -4..4)
        let floor1 = PackCollisionTri {
            v0: [-10.0, -10.0, 0.0], flags: 0,
            v1: [20.0, -10.0, 0.0], _p1: 0.0,
            v2: [20.0, 10.0, 0.0], _p2: 0.0,
            normal: [0.0, 0.0, 1.0], d: 0.0,
        };
        let floor2 = PackCollisionTri {
            v0: [-10.0, -10.0, 0.0], flags: 0,
            v1: [20.0, 10.0, 0.0], _p1: 0.0,
            v2: [-10.0, 10.0, 0.0], _p2: 0.0,
            normal: [0.0, 0.0, 1.0], d: 0.0,
        };
        let wall1 = PackCollisionTri {
            v0: [4.0, -4.0, 0.0], flags: 0,
            v1: [4.0, 4.0, 0.0], _p1: 0.0,
            v2: [4.0, 4.0, 4.0], _p2: 0.0,
            normal: [-1.0, 0.0, 0.0], d: 4.0,
        };
        let wall2 = PackCollisionTri {
            v0: [4.0, -4.0, 0.0], flags: 0,
            v1: [4.0, 4.0, 4.0], _p1: 0.0,
            v2: [4.0, -4.0, 4.0], _p2: 0.0,
            normal: [-1.0, 0.0, 0.0], d: 4.0,
        };
        let tris = [floor1, floor2, wall1, wall2];
        let cells = [PackCollisionCell { start: 0, count: 4 }; 16];
        let chdr = PackCollisionHeader {
            tri_count: 4,
            spawn_pos: [0.0, 0.0, 0.0],
            spawn_facing: 0.0,
            view_config: pack_format::ViewConfig::PILLAR_OF_AUTUMN,
            grid_min: [-12.0, -12.0],
            grid_inv_cell: [4.0 / 34.0, 4.0 / 24.0],
            grid_dim: 4,
        };
        let col = CollisionWorld::from_pack(&chdr, &cells, &tris);

        // Case A: Enemy standing RIGHT BEHIND thin building wall (wall at x=4.0, enemy at x=4.15)
        let mut w = World::new([1.0, 0.0, 0.0], 0.0);
        w.bipeds[0].yaw = 0.0;
        w.bipeds[0].pitch = 0.0;
        w.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::SniperRifle, mag_ammo: 4, reserve_ammo: 20 };
        let ei = w.spawn_enemy(3, [4.15, 0.0, 0.0], 0.0, None).unwrap();
        let sh0 = w.bipeds[ei].shield;
        let hp0 = w.bipeds[ei].health;
        let mut cv = ControlValues::default();
        cv.fire = true;
        w.tick_controls_world(cv, col);
        assert_eq!(w.bipeds[ei].shield, sh0, "Hitscan sniper MUST NOT penetrate thin building wall!");
        assert_eq!(w.bipeds[ei].health, hp0, "Hitscan sniper health damage MUST NOT penetrate thin building wall!");

        // Case B: High-speed enemy projectile hitting front of thin wall MUST NOT wall-bang player 0.16 wu behind wall
        let mut w2 = World::new([4.16, 0.0, 0.0], core::f32::consts::PI);
        let init_sh = w2.bipeds[0].shield;
        let bot = w2.spawn_enemy(3, [1.0, 0.0, 0.0], 0.0, None).unwrap();
        let _ = w2.spawn_projectile(ProjectileKind::Bullet, bot as u16, [1.5, 0.0, 0.55], [46.0, 0.0, 0.0], 30);
        for _ in 0..10 {
            w2.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w2.bipeds[0].shield, init_sh, "Fast bullet hitting front of building wall MUST NOT wall-bang player behind wall!");

        // Case C: Player pressed right against thin building wall (x = 3.85) firing Rocket Launcher MUST NOT teleport or splash through wall!
        let mut w3 = World::new([3.85, 0.0, 0.0], 0.0);
        w3.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::RocketLauncher, mag_ammo: 2, reserve_ammo: 6 };
        let ei3 = w3.spawn_enemy(3, [5.2, 0.0, 0.0], 0.0, None).unwrap();
        let sh3 = w3.bipeds[ei3].shield;
        let hp3 = w3.bipeds[ei3].health;
        let mut cv3 = ControlValues::default();
        cv3.fire = true;
        w3.tick_controls_world(cv3, col);
        for _ in 0..8 {
            w3.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w3.bipeds[ei3].shield, sh3, "Point-blank rocket into building wall MUST NOT teleport or splash through wall!");
        assert_eq!(w3.bipeds[ei3].health, hp3, "Point-blank rocket into building wall MUST NOT damage behind wall!");

        // Case D: Real Battle Creek & Blood Gulch rocks & trees MUST block short-range raycast_world (span <= 16) AND raycast_blocked_world!
        let base = std::env::var("HALO_TEST_PACKS").unwrap_or_else(|_| {
            std::format!("{}/.config/ppsspp/PSP/GAME/HALO/packs", std::env::var("HOME").unwrap())
        });
        let bc_bsp_path = std::format!("{base}/beavercreek/bsp0.hpak");
        let bc_prop_path = std::format!("{base}/beavercreek/props.hpak");
        if let (Ok(bsp_bytes), Ok(prop_bytes)) = (std::fs::read(bc_bsp_path), std::fs::read(bc_prop_path)) {
            let hdr = pack_format::parse_header(&bsp_bytes).unwrap();
            let (b_chdr, b_cells, b_tris) = pack_format::pack_collision(&bsp_bytes, hdr).unwrap();
            let bc_col = CollisionWorld::from_pack(b_chdr, b_cells, b_tris).with_props(&prop_bytes, 1);

            let phdr = pack_format::prop_pack::parse_prop_header(&prop_bytes).unwrap();
            let models = pack_format::prop_pack::prop_models(&prop_bytes, phdr);
            let placements = pack_format::prop_pack::prop_placements(&prop_bytes, phdr);

            let mut ferns_tested = 0usize;
            let mut legacy_solids = 0usize;
            let mut trees_tested = 0usize;
            for pl in placements {
                if pl.kind != 0 || (pl.bsp_mask & 1) == 0 || pl.model_index == u16::MAX {
                    continue;
                }
                let m = &models[pl.model_index as usize];
                if pl.model_index == 3 {
                    // Battle Creek slot 3 is a fern. Newer packs use cutout leaves.
                    let parts = pack_format::prop_pack::prop_parts(&prop_bytes, m);
                    assert!(!parts.is_empty());
                    if parts.iter().any(|p| p.blend == pack_format::prop_pack::PROP_BLEND_ALPHA_TEST) {
                        assert!(parts.iter().all(|p| p.blend != pack_format::prop_pack::PROP_BLEND_OPAQUE));
                        ferns_tested += 1;
                    } else {
                        // Older private profiles cooked this slot as an opaque mesh.
                        let orig = [pl.pos[0] - (m.radius + 1.2), pl.pos[1], pl.pos[2] + m.center[2]];
                        let max_t = m.radius * 2.0 + 2.4;
                        assert!(collision::raycast_world(orig, [1., 0., 0.], max_t, bc_col).is_some());
                        assert!(collision::raycast_blocked_world(orig, [1., 0., 0.], max_t, bc_col));
                        legacy_solids += 1;
                    }
                } else if pl.model_index == 0 || pl.model_index == 1 || pl.model_index == 2 {
                    // Pine and oak trunks must still block shots and sight lines.
                    let t_orig = [pl.pos[0] - 2.0, pl.pos[1], pl.pos[2] + 0.8];
                    let hit = collision::raycast_world(t_orig, [1.0, 0.0, 0.0], 4.0, bc_col);
                    assert!(hit.is_some(), "Short-range bullet MUST hit Battle Creek tree trunk m[{}] at {:?}", pl.model_index, pl.pos);
                    assert!(collision::raycast_blocked_world(t_orig, [1.0, 0.0, 0.0], 4.0, bc_col), "LOS MUST be blocked by Battle Creek tree trunk");
                    trees_tested += 1;
                }
            }
            assert!(ferns_tested + legacy_solids >= 5, "Expected at least five Battle Creek fern placements");
            assert!(trees_tested >= 3, "Expected >= 3 Battle Creek tree trunks verified, got {}", trees_tested);
        }
        let bg_bsp_path = std::format!("{base}/bloodgulch/bsp0.hpak");
        let bg_prop_path = std::format!("{base}/bloodgulch/props.hpak");
        if let (Ok(bsp_bytes), Ok(prop_bytes)) = (std::fs::read(bg_bsp_path), std::fs::read(bg_prop_path)) {
            let hdr = pack_format::parse_header(&bsp_bytes).unwrap();
            let (b_chdr, b_cells, b_tris) = pack_format::pack_collision(&bsp_bytes, hdr).unwrap();
            let bg_col = CollisionWorld::from_pack(b_chdr, b_cells, b_tris).with_props(&prop_bytes, 1);
            let phdr = pack_format::prop_pack::parse_prop_header(&prop_bytes).unwrap();
            let models = pack_format::prop_pack::prop_models(&prop_bytes, phdr);
            let placements = pack_format::prop_pack::prop_placements(&prop_bytes, phdr);
            let mut bg_rocks = 0usize;
            for pl in placements {
                if pl.kind != 0 || (pl.bsp_mask & 1) == 0 || pl.model_index == u16::MAX { continue; }
                let m = &models[pl.model_index as usize];
                let legacy_solid = pl.model_index == 5 && pack_format::prop_pack::prop_parts(&prop_bytes, m)
                    .iter().all(|p| p.blend != pack_format::prop_pack::PROP_BLEND_ALPHA_TEST);
                if matches!(pl.model_index, 0 | 1 | 2 | 3 | 7) || legacy_solid {
                    let orig = [pl.pos[0] - (m.radius + 1.2), pl.pos[1], pl.pos[2] + m.center[2]];
                    let max_t = m.radius * 2.0 + 2.4;
                    assert!(collision::raycast_world(orig, [1.0, 0.0, 0.0], max_t, bg_col).is_some(), "Bullet MUST hit Blood Gulch cover boulder m[{}] at {:?}", pl.model_index, pl.pos);
                    assert!(collision::raycast_blocked_world(orig, [1.0, 0.0, 0.0], max_t, bg_col), "LOS MUST be blocked by Blood Gulch cover boulder");
                    bg_rocks += 1;
                } else if pl.model_index == 5 {
                    let parts = pack_format::prop_pack::prop_parts(&prop_bytes, m);
                    assert!(
                        parts.iter().filter(|p| p.blend == pack_format::prop_pack::PROP_BLEND_ALPHA_TEST).count() >= 3,
                        "Blood Gulch plant_broadleaf_tall m[5] leaves must use alpha-test cutout"
                    );
                }
            }
            assert!(bg_rocks >= 10, "Expected >= 10 Blood Gulch boulders verified, got {}", bg_rocks);
        }
    }

    #[test]
    fn halo_ce_weapon_range_red_reticle_falloff_and_bloom_calibration() {
        let floor = [
            make_collision_tri([-150.0, -50.0, 0.0], [260.0, -50.0, 0.0], [260.0, 50.0, 0.0]),
            make_collision_tri([-150.0, -50.0, 0.0], [260.0, 50.0, 0.0], [-150.0, 50.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);

        // Helper: place player at origin facing +X with weapon `wk` and `zoom`, enemy at `[dist, 0, 0]`, tick once.
        let check_rrr = |wk: WeaponKind, zoom: u8, dist: f32| -> bool {
            let mut w = World::new([0.0, 0.0, 0.0], 0.0);
            w.bipeds[0].weapons[0] = WeaponSlot { kind: wk, mag_ammo: 60, reserve_ammo: 120 };
            w.bipeds[0].active_weapon = 0;
            w.bipeds[0].zoom_level = zoom;
            w.bipeds[0].scoped = zoom > 0;
            // Aim slightly down toward target chest (`z=0.42` vs eye `z=0.62`)
            w.bipeds[0].pitch = (-0.20f32 / dist).atan();
            let _ = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [dist, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
            w.tick_controls_world(ControlValues::default(), col);
            w.aim_assist_active
        };

        // 1. Tightened Halo CE Red Reticle Ranges (`0.5 * autoaim_range_wu * zoom_mag` per `aim_assist.c` + `hud_weapon.c:779`):
        // Assault Rifle: RRR = 7.5 wu -> RED at 6.5 wu, BLUE at 9.5 wu & 20 wu!
        assert!(check_rrr(WeaponKind::AssaultRifle, 0, 6.5), "AR reticle must be RED inside 7.5 wu");
        assert!(!check_rrr(WeaponKind::AssaultRifle, 0, 9.5), "AR reticle must be BLUE past 7.5 wu");
        assert!(!check_rrr(WeaponKind::AssaultRifle, 0, 20.0), "AR reticle must NEVER be red at 20 wu");

        // M6D Pistol (exact retail `bloodgulch.map`): RRR = 15.0 wu hip, 30.0 wu @ 2x scope!
        assert!(check_rrr(WeaponKind::Pistol, 0, 14.0), "Pistol hip reticle must be RED at 14 wu");
        assert!(!check_rrr(WeaponKind::Pistol, 0, 17.0), "Pistol hip reticle must be BLUE past 15 wu");
        assert!(check_rrr(WeaponKind::Pistol, 1, 28.0), "Pistol 2x scoped reticle must be RED at 28 wu");
        assert!(!check_rrr(WeaponKind::Pistol, 1, 33.0), "Pistol 2x scoped reticle must be BLUE past 30 wu");

        // Plasma Pistol: RRR = 10.0 wu; Needler: RRR = 12.5 wu
        assert!(check_rrr(WeaponKind::PlasmaPistol, 0, 9.0), "Plasma Pistol must be RED at 9 wu");
        assert!(!check_rrr(WeaponKind::PlasmaPistol, 0, 12.0), "Plasma Pistol must be BLUE past 10 wu");
        assert!(check_rrr(WeaponKind::Needler, 0, 11.0), "Needler must be RED at 11 wu");
        assert!(!check_rrr(WeaponKind::Needler, 0, 15.0), "Needler must be BLUE past 12.5 wu");

        // Rocket Launcher: RRR = 17.5 wu hip / 35.0 wu @ 2x scope
        assert!(check_rrr(WeaponKind::RocketLauncher, 0, 16.0), "Rocket hip must be RED at 16 wu");
        assert!(!check_rrr(WeaponKind::RocketLauncher, 0, 22.0), "Rocket hip must be BLUE at 22 wu");
        assert!(check_rrr(WeaponKind::RocketLauncher, 1, 30.0), "Rocket 2x must be RED at 30 wu");
        assert!(!check_rrr(WeaponKind::RocketLauncher, 1, 42.0), "Rocket 2x must be BLUE past 35 wu");

        // Sniper Rifle: RRR = 17.5 wu hip / 35.0 wu @ 2x / 175.0 wu @ 10x!
        assert!(!check_rrr(WeaponKind::SniperRifle, 0, 25.0), "Sniper UNSCOPED must be BLUE at 25 wu!");
        assert!(check_rrr(WeaponKind::SniperRifle, 1, 25.0), "Sniper 2x must be RED at 25 wu");
        assert!(!check_rrr(WeaponKind::SniperRifle, 1, 50.0), "Sniper 2x must be BLUE past 35 wu");
        assert!(check_rrr(WeaponKind::SniperRifle, 2, 120.0), "Sniper 10x must be RED at 120 wu across Blood Gulch!");

        // 2. Hard maximum firing range cutoffs (retail `.proj maximum_range`):
        // AR & Pistol CANNOT hit targets at 45 wu (`> 40.0 wu`), whereas Sniper hits cleanly at 95 wu!
        for wk in [WeaponKind::AssaultRifle, WeaponKind::Pistol] {
            let mut w = World::new([0.0, 0.0, 0.0], 0.0);
            w.bipeds[0].weapons[0] = WeaponSlot { kind: wk, mag_ammo: 60, reserve_ammo: 120 };
            w.bipeds[0].active_weapon = 0;
            w.bipeds[0].pitch = (-0.20f32 / 45.0).atan();
            let ti = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [45.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
            let sh0 = w.bipeds[ti].shield;
            for _ in 0..10 {
                w.bipeds[0].fire_cooldown = 0;
                w.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
                assert!(!w.last_shot_hit, "{:?} must NEVER hit beyond 40.0 wu max range!", wk);
            }
            assert!((w.bipeds[ti].shield - sh0).abs() < 0.01, "{:?} must deal 0 dmg past 40.0 wu!", wk);
        }
        // Sniper Rifle hits dead-on at 95 wu (cross-Blood-Gulch)!
        {
            let mut ws = World::new([0.0, 0.0, 0.0], 0.0);
            ws.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::SniperRifle, mag_ammo: 4, reserve_ammo: 16 };
            ws.bipeds[0].active_weapon = 0;
            ws.bipeds[0].zoom_level = 2;
            ws.bipeds[0].scoped = true;
            ws.bipeds[0].pitch = (-0.15f32 / 95.0).atan();
            let ti = ws.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [95.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
            ws.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
            assert!(!ws.last_shot_hit, "Sniper at 95 wu must NOT hit instantaneously on tick 0 (true Halo CE air travel!)");
            let mut hit_95 = false;
            for _ in 0..5 {
                ws.tick_controls_world(ControlValues::default(), col);
                hit_95 |= ws.last_shot_hit;
            }
            assert!(hit_95, "Sniper 10x must hit cleanly at 95 wu across Blood Gulch after ~3 ticks flight!");
            assert!(ws.bipeds[ti].shield < 1.0, "Sniper must deal full 75+ damage at 95 wu with zero falloff!");
        }

        // 3. Needler projectile hard flight cap (~20.3 wu, matching retail `20.0 wu`)!
        {
            let mut wn = World::new([0.0, 0.0, 0.0], 0.0);
            wn.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::Needler, mag_ammo: 20, reserve_ammo: 60 };
            wn.bipeds[0].active_weapon = 0;
            wn.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
            let mut max_x = 0.0f32;
            for _ in 0..60 {
                wn.tick_controls_world(ControlValues::default(), col);
                for p in &wn.projectiles {
                    if p.active && p.kind == ProjectileKind::Needle {
                        max_x = max_x.max(p.pos[0]);
                    }
                }
            }
            assert!(max_x >= 18.0 && max_x <= 22.0, "Needler must travel ~20 wu retail max range, got {:.1} wu", max_x);
            assert!(!wn.projectiles.iter().any(|p| p.active && p.kind == ProjectileKind::Needle), "Needler must despawn after ~20 wu!");
        }

        // 4. Distance damage falloff + sustained bloom ramp & decay!
        assert!((WEAPON_AR.distance_damage_scale(6.0) - 1.0).abs() < 1e-4, "AR full dmg inside 7.5 wu");
        assert!((WEAPON_AR.distance_damage_scale(22.0) - 0.25).abs() < 1e-4, "AR 25% dmg at 22 wu");
        assert!((WEAPON_PISTOL.distance_damage_scale(14.0) - 1.0).abs() < 1e-4, "Pistol full dmg inside 14 wu");
        assert!((WEAPON_PISTOL.distance_damage_scale(38.0) - 1.0).abs() < 1e-4, "Retail Halo CE Pistol keeps 100% dmg out to 40 wu!");
        assert!((WEAPON_PLASMA_RIFLE.distance_damage_scale(18.0) - 1.0).abs() < 1e-4, "PR full dmg inside 20 wu");
        assert!((WEAPON_PLASMA_RIFLE.distance_damage_scale(50.0) - 0.45).abs() < 1e-4, "PR 45% dmg at 50 wu");
        assert!((WEAPON_SNIPER.distance_damage_scale(180.0) - 1.0).abs() < 1e-4, "Sniper zero falloff");
        {
            let mut wb = World::new([0.0, 0.0, 0.0], 0.0);
            for _ in 0..10 {
                wb.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
            }
            assert!(wb.bipeds[0].weapon_bloom >= 0.85, "Sustained AR fire must bloom rapidly, got {}", wb.bipeds[0].weapon_bloom);
            for _ in 0..15 {
                wb.tick_controls_world(ControlValues::default(), col);
            }
            assert!(wb.bipeds[0].weapon_bloom <= 0.01, "Releasing trigger must decay bloom cleanly, got {}", wb.bipeds[0].weapon_bloom);
        }
    }

    #[test]
    fn grenade_blast_radius_and_falloff_match_retail_halo_ce() {
        let floor = [
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, -30.0, 0.0], [30.0, 30.0, 0.0]),
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, 30.0, 0.0], [-30.0, 30.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);

        // 1. Frag Grenade (`bloodgulch.map` cutoff = 2.50 wu):
        // - Underfoot (0.30 wu): lethal kill (`>= 150` total dmg)
        // - Mid splash (1.25 wu): strips shields & leaves full Spartan alive (iconic frag+pistol combo!)
        // - Outside 2.50 wu (2.60 wu): ZERO damage!
        {
            let mut w = World::new([-15.0, 0.0, 0.0], 0.0);
            let b_feet = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [0.30, 0.0, 0.0], 0.0, 0, 0).unwrap();
            let b_mid = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [1.25, 0.0, 0.0], 0.0, 0, 0).unwrap();
            let b_out = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [2.60, 0.0, 0.0], 0.0, 0, 0).unwrap();
            let _ = w.spawn_projectile(ProjectileKind::FragGrenade, 0, [0.0, 0.0, 0.12], [0.0; 3], 1);
            for _ in 0..4 {
                w.tick_controls_world(ControlValues::default(), col);
            }
            assert!(w.bipeds[b_feet].health <= 0.0, "Frag directly underfoot must kill!");
            assert!(w.bipeds[b_mid].shield <= 1.0 && w.bipeds[b_mid].health > 20.0,
                "Frag at 1.25 wu must strip shields without 1-shotting full Spartan! sh={} hp={}",
                w.bipeds[b_mid].shield, w.bipeds[b_mid].health);
            assert!((w.bipeds[b_out].shield - 75.0).abs() < 0.01 && (w.bipeds[b_out].health - 75.0).abs() < 0.01,
                "Frag outside retail 2.50 wu cutoff must deal ZERO damage! sh={} hp={}",
                w.bipeds[b_out].shield, w.bipeds[b_out].health);
        }

        // 2. Plasma Grenade (`bloodgulch.map` cutoff = 2.00 wu — tighter than Frag!):
        // - Direct stick: guaranteed kill (`260` dmg)
        // - Outside 2.00 wu (2.10 wu): ZERO damage!
        {
            let mut w = World::new([-15.0, 0.0, 0.0], 0.0);
            let b_stuck = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [0.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
            let b_out = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [2.10, 0.0, 0.0], 0.0, 0, 0).unwrap();
            let pi = w.spawn_projectile(ProjectileKind::PlasmaGrenade, 0, [0.0, 0.0, 0.40], [0.0; 3], 1).unwrap();
            w.projectiles[pi].stuck_biped = b_stuck as i16;
            w.projectiles[pi].stuck_offset = [0.0, 0.0, 0.40];
            for _ in 0..4 {
                w.tick_controls_world(ControlValues::default(), col);
            }
            assert!(w.bipeds[b_stuck].health <= 0.0, "Stuck Plasma Grenade must always kill!");
            assert!((w.bipeds[b_out].shield - 75.0).abs() < 0.01 && (w.bipeds[b_out].health - 75.0).abs() < 0.01,
                "Plasma Grenade outside retail 2.00 wu cutoff must deal ZERO damage! sh={} hp={}",
                w.bipeds[b_out].shield, w.bipeds[b_out].health);
        }
    }

    #[test]
    fn shoot_to_cancel_reload_fires_immediately_with_old_mag_ammo() {
        let floor = [
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, -30.0, 0.0], [30.0, 30.0, 0.0]),
            make_collision_tri([-30.0, -30.0, 0.0], [30.0, 30.0, 0.0], [-30.0, 30.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::AssaultRifle, mag_ammo: 18, reserve_ammo: 240 };
        w.bipeds[0].active_weapon = 0;

        // Start a tactical mid-mag reload (18 rounds left in mag)
        w.tick_controls_world(ControlValues { reload: true, ..ControlValues::default() }, col);
        assert!(w.bipeds[0].reload_timer > 40, "Reload must start cleanly");
        assert_eq!(w.fp_weapon.state, fp_weapon::FpAnimState::ReloadFull);
        for _ in 0..10 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert!(w.bipeds[0].reload_timer > 20, "Still mid-reload");

        // Pull trigger mid-reload -> MUST cancel reload immediately and shoot right away using OLD mag (18 -> 17)!
        w.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
        assert_eq!(w.bipeds[0].reload_timer, 0, "Firing mid-reload must immediately cancel reload!");
        assert_eq!(w.bipeds[0].weapons[0].mag_ammo, 17, "Cancelled reload must fire from OLD mag (18 -> 17), not full 60!");
        assert_eq!(w.bipeds[0].weapons[0].reserve_ammo, 240, "Cancelled reload must NOT consume reserve ammo!");
        assert_eq!(w.fp_weapon.state, fp_weapon::FpAnimState::Firing, "FP weapon must immediately transition to Firing!");

        // Empty-mag reload (`mag_ammo == 0`) must NOT cancel when pulling trigger!
        w.bipeds[0].weapons[0].mag_ammo = 0;
        w.bipeds[0].fire_cooldown = 0;
        w.tick_controls_world(ControlValues { reload: true, ..ControlValues::default() }, col);
        assert!(w.bipeds[0].reload_timer > 40);
        let rt_before = w.bipeds[0].reload_timer;
        w.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
        assert_eq!(w.bipeds[0].reload_timer, rt_before - 1, "Empty reload must keep counting down when fire is pressed");
    }

    #[test]
    fn shotgun_shell_by_shell_reload_enter_loop_exit_and_cancel() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        let col = CollisionWorld::EMPTY;
        w.bipeds[0].active_weapon = 0;
        w.bipeds[0].weapons[0] = WeaponSlot {
            kind: WeaponKind::Shotgun,
            mag_ammo: 10,
            reserve_ammo: 24,
        };
        w.fp_weapon = fp_weapon::FpWeaponController::new(WeaponKind::Shotgun);

        // 1. Reload with 2 shells missing (10/12): Enter(15f) -> 2x Loop(12f) -> ExitFull(24f)
        w.tick_controls_world(ControlValues { reload: true, ..ControlValues::default() }, col);
        assert_eq!(w.fp_weapon.state, fp_weapon::FpAnimState::ReloadEnter);
        assert_eq!(w.bipeds[0].shotgun_reload_stage, 1);
        assert_eq!(w.bipeds[0].reload_timer, 14); // 15 set then decremented once on start tick

        for _ in 0..14 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w.fp_weapon.state, fp_weapon::FpAnimState::ReloadLoop);
        assert_eq!(w.bipeds[0].shotgun_reload_stage, 2);
        assert_eq!(w.bipeds[0].weapons[0].mag_ammo, 10);

        // After 12 ticks: shell #1 inserted (10 -> 11), loops for shell #2!
        for _ in 0..12 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w.bipeds[0].weapons[0].mag_ammo, 11);
        assert_eq!(w.bipeds[0].weapons[0].reserve_ammo, 23);
        assert_eq!(w.fp_weapon.state, fp_weapon::FpAnimState::ReloadLoop);

        // After 12 more ticks: shell #2 inserted (11 -> 12), enters ExitFull (24f)!
        for _ in 0..12 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w.bipeds[0].weapons[0].mag_ammo, 12);
        assert_eq!(w.bipeds[0].weapons[0].reserve_ammo, 22);
        assert_eq!(w.fp_weapon.state, fp_weapon::FpAnimState::ReloadExitFull);
        assert_eq!(w.bipeds[0].shotgun_reload_stage, 3);

        // Finish ExitFull (24 ticks)
        for _ in 0..24 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w.bipeds[0].reload_timer, 0);
        assert_eq!(w.bipeds[0].shotgun_reload_stage, 0);

        // 2. Reload from empty (0/12) with 3 reserve shells: Enter(15) -> 3x Loop(36) -> ExitEmpty(42)
        w.bipeds[0].weapons[0].mag_ammo = 0;
        w.bipeds[0].weapons[0].reserve_ammo = 3;
        w.tick_controls_world(ControlValues { reload: true, ..ControlValues::default() }, col);
        for _ in 0..(14 + 12) {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w.bipeds[0].weapons[0].mag_ammo, 1, "first shell loaded from empty");
        // Finish remaining 2 shells -> must enter ExitEmpty (42f pump)
        for _ in 0..24 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w.bipeds[0].weapons[0].mag_ammo, 3);
        assert_eq!(w.bipeds[0].weapons[0].reserve_ammo, 0);
        assert_eq!(w.fp_weapon.state, fp_weapon::FpAnimState::ReloadExitEmpty);
        assert_eq!(w.bipeds[0].shotgun_reload_stage, 4);

        // 3. Shoot-to-cancel mid-ExitEmpty immediately cancels reload and fires!
        w.bipeds[0].fire_cooldown = 0;
        w.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
        assert_eq!(w.bipeds[0].reload_timer, 0);
        assert_eq!(w.bipeds[0].shotgun_reload_stage, 0);
        assert_eq!(w.bipeds[0].weapons[0].mag_ammo, 2);
        assert_eq!(w.fp_weapon.state, fp_weapon::FpAnimState::Firing);
    }

    #[test]
    fn shotgun_damage_curve_matches_halo_ce_cqb_and_falloff() {
        let col = CollisionWorld::EMPTY;
        let run_shots_to_kill = |dist_wu: f32| -> u32 {
            let mut w = World::new([0.0, 0.0, 0.0], 0.0);
            w.bipeds[0].active_weapon = 0;
            w.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::Shotgun, mag_ammo: 12, reserve_ammo: 48 };
            w.bipeds[0].team = 0;
            w.bipeds[1] = Biped::EMPTY;
            w.bipeds[1].active = true;
            w.bipeds[1].is_player = true;
            w.bipeds[1].model_id = 14;
            w.bipeds[1].team = 1;
            w.bipeds[1].pos = [dist_wu, 0.0, 0.0];
            w.bipeds[1].health = 75.0;
            w.bipeds[1].max_health = 75.0;
            w.bipeds[1].shield = 75.0;
            w.bipeds[1].max_shield = 75.0;
            let mut shots = 0u32;
            while w.bipeds[1].health > 0.0 && shots < 12 {
                w.bipeds[0].fire_cooldown = 0;
                w.bipeds[1].shield_delay_ticks = 180; // prevent shield regen during damage calibration test
                w.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
                shots += 1;
            }
            shots
        };

        let stk_4m = run_shots_to_kill(1.3); // ~4.0 m: 1-shot kill
        let stk_8m = run_shots_to_kill(2.6); // ~8.0 m: 2-3 shots
        let stk_18m = run_shots_to_kill(5.9); // ~18.0 m: 3+ shots
        assert_eq!(stk_4m, 1, "Shotgun must 1-shot kill full-shield Spartan at ~4 m, took {stk_4m}");
        assert!((2..=3).contains(&stk_8m), "Shotgun should take 2-3 shots at ~8 m, took {stk_8m}");
        assert!(stk_18m >= 3, "Shotgun should take >=3 shots at ~18 m, took {stk_18m}");
    }

    #[test]
    fn battlecreek_all_red_and_blue_teammates_exit_base_entrances_without_getting_stuck() {
        extern crate std;
        let bsp_path = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/beavercreek/bsp0.hpak";
        let Ok(bsp_bytes) = std::fs::read(bsp_path) else { return };
        let hdr = pack_format::parse_header(&bsp_bytes).unwrap();
        let (chdr, cells, tris) = pack_format::pack_collision(&bsp_bytes, hdr).unwrap();
        let col = CollisionWorld::from_pack(chdr, cells, tris);

        let mut w = World::new([22.50, 13.71, -0.18], core::f32::consts::PI);
        w.script_vm.mission_id = pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        w.mp_config.team1_bots = 4;
        w.mp_config.team2_bots = 4;
        w.spawn_battlecreek_bots();
        // Move player aside so player doesn't stand idle blocking Red Base front doorway during AI test
        w.bipeds[0].pos = [14.0, 13.7, -0.25];

        let mut red_exited = [false; MAX_BIPEDS];
        let mut blue_exited = [false; MAX_BIPEDS];
        let mut red_ids = std::vec::Vec::new();
        let mut blue_ids = std::vec::Vec::new();
        let mut red_starts = [[0.0f32; 3]; MAX_BIPEDS];
        for bi in 1..MAX_BIPEDS {
            if w.bipeds[bi].active {
                red_starts[bi] = w.bipeds[bi].pos;
                if w.bipeds[bi].team == 0 { red_ids.push(bi); } else { blue_ids.push(bi); }
            }
        }
        assert_eq!(red_ids.len(), 4);
        assert_eq!(blue_ids.len(), 4);

        for _ in 0..240 {
            let view = crate::ai::AiViewParams::from_player(&w);
            w.step_ai(col, &[], &[], view, false);
            w.tick_controls_world(ControlValues::default(), col);
            for &bi in &red_ids {
                if w.bipeds[bi].pos[0] < 20.5 { red_exited[bi] = true; }
            }
            for &bi in &blue_ids {
                // Blue Base exterior doorway plane is X=6.36 (mirror of Red Base X=20.95)
                if w.bipeds[bi].pos[0] > 6.9 { blue_exited[bi] = true; }
            }
        }
        for &bi in &red_ids {
            assert!(
                red_exited[bi],
                "Red teammate bot {} got stuck inside Red Base entrance! start={:?} final_pos={:?} beh={:?} patrol={} stuck={}",
                bi, red_starts[bi], w.bipeds[bi].pos, w.ai[bi].behavior, w.ai[bi].patrol_wp, w.ai[bi].stuck_ticks
            );
        }
        for &bi in &blue_ids {
            assert!(blue_exited[bi], "Blue bot {} got stuck inside Blue Base entrance! final_pos={:?}", bi, w.bipeds[bi].pos);
        }
    }

    #[test]
    fn nine_playtest_bugs_ranges_sniper_rocket_frag_warthog_ai_and_pickups() {
        let floor = [
            make_collision_tri([-60.0, -60.0, 0.0], [160.0, -60.0, 0.0], [160.0, 60.0, 0.0]),
            make_collision_tri([-60.0, -60.0, 0.0], [160.0, 60.0, 0.0], [-60.0, 60.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);

        // Retail M6D Pistol hits cleanly at 38 wu (inside exact 40.0 wu `.proj maximum_range`)!
        {
            let mut wp_far = World::new([0.0, 0.0, 0.0], 0.0);
            wp_far.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 108 };
            wp_far.bipeds[0].active_weapon = 0;
            wp_far.bipeds[0].scoped = true;
            wp_far.bipeds[0].zoom_level = 1;
            wp_far.bipeds[0].pitch = (-0.15f32 / 38.0).atan();
            let ti = wp_far.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [38.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
            wp_far.tick_controls_world(ControlValues { fire: true, ..Default::default() }, col);
            assert!(wp_far.last_shot_hit && wp_far.bipeds[ti].shield < 75.0, "Retail Halo CE Pistol must hit cleanly at 38 wu!");
        }
        // AR cuts off past 22 wu & Pistol cuts off past retail 40.0 wu!
        for (wk, dist) in [(WeaponKind::AssaultRifle, 24.0f32), (WeaponKind::Pistol, 42.5f32)] {
            let mut w = World::new([0.0, 0.0, 0.0], 0.0);
            w.bipeds[0].weapons[0] = WeaponSlot { kind: wk, mag_ammo: 60, reserve_ammo: 120 };
            w.bipeds[0].active_weapon = 0;
            w.bipeds[0].pitch = (-0.20f32 / dist).atan();
            let ti = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [dist, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
            for _ in 0..8 {
                w.bipeds[0].fire_cooldown = 0;
                w.tick_controls_world(ControlValues { fire: true, ..Default::default() }, col);
                assert!(!w.last_shot_hit, "{:?} must NOT hit at {} wu!", wk, dist);
            }
            assert!((w.bipeds[ti].shield - 75.0).abs() < 0.01);
        }

        // Bug #2: Sniper Rifle has ZERO bullet bending & ultra-tight helmet hitbox (`0.18 wu` off-center misses head!)
        {
            let mut ws = World::new([0.0, 0.0, 0.0], 0.0);
            ws.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::SniperRifle, mag_ammo: 4, reserve_ammo: 16 };
            ws.bipeds[0].active_weapon = 0;
            ws.bipeds[0].zoom_level = 2;
            ws.bipeds[0].scoped = true;
            let ti = ws.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [25.0, 0.18, 0.0], core::f32::consts::PI, 0, 0).unwrap();
            ws.bipeds[0].pitch = (-0.05f32 / 25.0).atan();
            ws.tick_controls_world(ControlValues { fire: true, ..Default::default() }, col);
            for _ in 0..3 { ws.tick_controls_world(ControlValues::default(), col); }
            assert!(!ws.last_shot_hit, "Sniper shot 0.18 wu wide of Spartan helmet must MISS!");
            assert_eq!(ws.bipeds[ti].shield, 75.0);
            ws.bipeds[ti].pos[1] = 0.0;
            ws.bipeds[0].fire_cooldown = 0;
            ws.tick_controls_world(ControlValues { fire: true, ..Default::default() }, col);
            for _ in 0..3 { ws.tick_controls_world(ControlValues::default(), col); }
            assert!(ws.bipeds[ti].health <= 0.0, "Dead-on scoped Sniper shot must 1-shot headshot kill!");
        }

        // Bug #3: Buffed Rocket Launcher kills nearby Spartan (`2.4 wu` away from impact)!
        {
            let mut wr = World::new([0.0, 0.0, 0.0], 0.0);
            wr.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::RocketLauncher, mag_ammo: 2, reserve_ammo: 6 };
            wr.bipeds[0].active_weapon = 0;
            wr.bipeds[0].pitch = -0.062;
            let ti = wr.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [10.0, 2.4, 0.0], core::f32::consts::PI, 0, 0).unwrap();
            wr.tick_controls_world(ControlValues { fire: true, ..Default::default() }, col);
            for _ in 0..45 {
                wr.tick_controls_world(ControlValues::default(), col);
            }
            assert!(wr.bipeds[ti].health <= 0.0, "Buffed Rocket blast 2.4 wu away must kill Spartan! hp={} sh={}", wr.bipeds[ti].health, wr.bipeds[ti].shield);
        }

        // Bug #8: Frag grenade thrown up high (`pitch = +1.05 rad`) soars > 6.5 wu high before landing & bouncing!
        {
            let mut wg = World::new([0.0, 0.0, 0.0], 0.0);
            wg.bipeds[0].pitch = 1.05;
            wg.bipeds[0].grenades = 2;
            wg.tick_controls_world(ControlValues { throw_grenade: true, ..Default::default() }, col);
            let mut max_z = 0.0f32;
            for _ in 0..90 {
                wg.tick_controls_world(ControlValues::default(), col);
                for pr in &wg.projectiles {
                    if pr.active && pr.kind == ProjectileKind::FragGrenade {
                        max_z = max_z.max(pr.pos[2]);
                    }
                }
            }
            assert!(max_z >= 6.5, "High-thrown Frag Grenade must soar >= 6.5 wu high like Halo CE, got {:.2} wu", max_z);
        }

        // Bug #4, #5 & #6: Warthog near_enterable_vehicle, WarthogEnter/RPM car effects, AND AI dodges oncoming Warthog!
        {
            let mut wv = World::new([0.0, 0.0, 0.0], 0.0);
            let vi = wv.spawn_vehicle(vehicle::VehicleKind::Warthog, [1.8, 0.0, 0.0], 0.0).unwrap();
            assert!(wv.near_enterable_vehicle(0), "Player 1.8 wu from Warthog must report near_enterable_vehicle!");
            let enemy_ai = wv.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [10.0, 0.3, 0.0], core::f32::consts::PI, 0, 0).unwrap();
            wv.tick_controls_world(ControlValues { use_action: true, ..Default::default() }, col);
            assert!(wv.biped_vehicle(0).is_some());
            assert!(wv.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::WarthogEnter));
            let view = ai::AiViewParams::from_player(&wv);
            let mut max_rpm = 0.0f32;
            for _ in 0..45 {
                wv.tick_controls_world(ControlValues { move_forward: 1.0, ..Default::default() }, col);
                wv.step_ai(col, &[], &[], view, false);
                max_rpm = max_rpm.max(wv.vehicles[vi].engine_rpm);
            }
            assert!(max_rpm > 0.45, "Warthog engine_rpm must rev up while driving, got {max_rpm}");
            assert!(wv.bipeds[enemy_ai].pos[1].abs() > 1.2, "Enemy AI must dodge sideways away from charging Warthog! pos={:?}", wv.bipeds[enemy_ai].pos);
        }

        // Bug #9: MP AI bot actively walks to & picks up nearby Rocket Launcher off the ground!
        {
            let mut wp = World::new([-40.0, 0.0, 0.0], 0.0);
            wp.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
            let bot = wp.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_HUMAN, 0, [0.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
            wp.pickups[0] = props::SimPickup {
                active: true,
                is_weapon: true,
                subtype: 6,
                model_index: 0,
                bsp_mask: 0xFFFF,
                pos: [4.0, 0.0, 0.0],
                spawn_pos: [4.0, 0.0, 0.0],
                yaw: 0.0,
                ammo_loaded: 2,
                ammo_reserve: 6,
                is_dynamic_drop: false,
                respawn_ticks: 0,
                grounded: true,
            };
            let view = ai::AiViewParams::from_player(&wp);
            for _ in 0..90 {
                wp.tick_controls_world(ControlValues::default(), col);
                wp.step_ai(col, &[], &[], view, false);
            }
            assert_eq!(wp.ai[bot].weapon_kind, 6, "MP AI bot must walk over and pick up nearby Rocket Launcher!");
            assert!(wp.pickups[0].respawn_ticks > 0, "Picked-up Rocket Launcher must start MP respawn timer!");
        }
    }

    #[test]
    fn bloodgulch_teleporters_and_sniper_ballistic_travel_lead_parity() {
        let floor = [
            make_collision_tri([-150.0, -200.0, 0.0], [200.0, -200.0, 0.0], [200.0, 100.0, 0.0]),
            make_collision_tri([-150.0, -200.0, 0.0], [200.0, 100.0, 0.0], [-150.0, 100.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);

        // 1. Blood Gulch Red Base rooftop teleporter `(95.58, -155.45, 1.81)` -> East Mid-Canyon `(82.83, -114.53)`!
        {
            let mut w = World::new([95.0, -157.5, 1.81], 1.587);
            w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
            w.mp_config.team1_bots = 0;
            w.mp_config.team2_bots = 0;
            w.spawn_bloodgulch_bots();
            assert_eq!(w.teleporter_count, 2);
            w.bipeds[0].pos = [95.58, -155.45, 1.81];
            w.bipeds[0].yaw = 1.587;
            w.tick_controls_world(ControlValues::default(), col);
            let p = w.player();
            assert!((p.pos[0] - 82.83).abs() < 0.25 && (p.pos[1] - (-114.53)).abs() < 0.25, "Player must warp to East Canyon pad! got {:?}", p.pos);
            assert!(w.teleport_flash_ticks >= 20, "Teleporter arrival must trigger Halo CE green screen flash!");
            assert!(w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::TeleporterActivate), "Teleporter must play retail TeleporterActivate sound!");
        }

        // 2. Battle Creek bidirectional teleporter warps cleanly & does NOT ping-pong!
        {
            let mut wb = World::new([22.5, 13.71, 0.0], core::f32::consts::PI);
            wb.script_vm.mission_id = pack_format::campaign::BATTLE_CREEK_MISSION_ID;
            wb.mp_config.team1_bots = 0;
            wb.mp_config.team2_bots = 0;
            wb.spawn_battlecreek_bots();
            assert_eq!(wb.teleporter_count, 2);
            wb.bipeds[0].pos = [31.24, 13.81, 0.0];
            wb.tick_controls_world(ControlValues::default(), col);
            assert!(wb.player().pos[0] < 0.0, "Must warp from Red rear (+31) to Blue rear (-3)! pos={:?}", wb.player().pos);
            for _ in 0..10 {
                wb.tick_controls_world(ControlValues::default(), col);
            }
            assert!(wb.player().pos[0] < 0.0, "Bidirectional teleporter must NEVER ping-pong immediately!");
        }

        // 3. True Halo CE Sniper Rifle ballistic travel (`33.33 wu/tick = 1000 wu/s`):
        //    - Target 90 wu away sprinting sideways at 3.2 wu/s -> shooting directly where they start MISSES behind them!
        //    - Leading ahead by 3 ticks (`0.10s * 3.2 = +0.32 wu`) HEADSHOT-KILLS them on arrival!
        {
            let mut wm = World::new([0.0, 0.0, 0.0], 0.0);
            wm.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::SniperRifle, mag_ammo: 4, reserve_ammo: 16 };
            wm.bipeds[0].active_weapon = 0;
            wm.bipeds[0].zoom_level = 2;
            wm.bipeds[0].scoped = true;
            let ti = wm.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [90.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
            wm.bipeds[0].pitch = (-0.05f32 / 90.0).atan();
            wm.tick_controls_world(ControlValues { fire: true, ..Default::default() }, col);
            assert!(!wm.last_shot_hit, "Sniper bullet must still be traveling in air on tick 0!");
            let mut hit_no_lead = false;
            for _ in 0..5 {
                wm.bipeds[ti].pos[1] += 3.2 * DT;
                wm.tick_controls_world(ControlValues::default(), col);
                hit_no_lead |= wm.last_shot_hit;
            }
            assert!(!hit_no_lead, "Shooting where a fast-running target 90 wu away WAS (without leading) must MISS!");

            wm.bipeds[ti].pos = [90.0, 0.0, 0.0];
            wm.bipeds[ti].health = 75.0;
            wm.bipeds[ti].shield = 75.0;
            wm.bipeds[0].fire_cooldown = 0;
            wm.bipeds[0].yaw = (0.32f32 / 90.0).atan();
            wm.tick_controls_world(ControlValues { fire: true, ..Default::default() }, col);
            for _ in 0..4 {
                wm.bipeds[ti].pos[1] += 3.2 * DT;
                wm.tick_controls_world(ControlValues::default(), col);
            }
            assert!(wm.bipeds[ti].health <= 0.0, "Leading a sprinting target 90 wu away must HEADSHOT-KILL when the Sniper bullet arrives!");
        }
    }

    #[test]
    fn mp_reticle_hover_name_fade_and_occlusion_parity() {
        let floor = [
            make_collision_tri([-40.0, -40.0, 0.0], [40.0, -40.0, 0.0], [40.0, 40.0, 0.0]),
            make_collision_tri([-40.0, -40.0, 0.0], [40.0, 40.0, 0.0], [-40.0, 40.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);

        // 1. Hovering a friendly teammate in Blood Gulch Team Slayer ramps alpha to 1.0 with friendly=true.
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        w.mp_config.mode = pack_format::campaign::MpMode::TeamSlayer;
        w.bipeds[0].team = 0;
        w.bipeds[0].yaw = 0.0;
        w.bipeds[0].pitch = 0.0;
        let ally = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 0, 0, [10.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        w.bipeds[ally].name_id = 3; // SIMMONS
        for _ in 0..4 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w.reticle_hover_name_id, 3, "Hovering ally must select SIMMONS name_id");
        assert!(w.reticle_hover_friendly, "Same-team bot must be flagged friendly");
        assert!((w.reticle_hover_alpha - 1.0).abs() < 1e-4, "Alpha must ramp to 1.0 while hovering, got {}", w.reticle_hover_alpha);

        // 2. Looking away holds briefly (~14 ticks), then smoothly fades out to 0.0!
        w.bipeds[0].yaw = core::f32::consts::FRAC_PI_2;
        for _ in 0..10 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert!((w.reticle_hover_alpha - 1.0).abs() < 1e-4, "Name must hold briefly before fading out, got {}", w.reticle_hover_alpha);
        for _ in 0..12 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert!(w.reticle_hover_alpha > 0.1 && w.reticle_hover_alpha < 0.9, "Name must be smoothly fading mid-out, got {}", w.reticle_hover_alpha);
        for _ in 0..25 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w.reticle_hover_alpha, 0.0, "Name must finish fading cleanly to 0.0 after looking away");

        // 3. Sweeping onto an enemy switches name_id & friendly=false immediately!
        let enemy = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 1, 0, [0.0, 14.0, 0.0], -core::f32::consts::FRAC_PI_2, 0, 0).unwrap();
        w.bipeds[enemy].name_id = 8; // CABOOSE
        w.bipeds[0].yaw = core::f32::consts::FRAC_PI_2;
        for _ in 0..4 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w.reticle_hover_name_id, 8, "Hovering enemy must select CABOOSE name_id");
        assert!(!w.reticle_hover_friendly, "Opposing-team bot must be flagged hostile");
        assert!((w.reticle_hover_alpha - 1.0).abs() < 1e-4);

        // 4. Solid cover wall blocks reticle hover detection (no name leak through walls!)
        let wall_and_floor = [
            floor[0],
            floor[1],
            make_collision_tri([-5.0, 7.0, 0.0], [5.0, 7.0, 0.0], [5.0, 7.0, 4.0]),
            make_collision_tri([-5.0, 7.0, 0.0], [5.0, 7.0, 4.0], [-5.0, 7.0, 4.0]),
        ];
        let mut w_occ = World::new([0.0, 0.0, 0.0], core::f32::consts::FRAC_PI_2);
        w_occ.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        w_occ.bipeds[0].team = 0;
        let e2 = w_occ.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 1, 0, [0.0, 14.0, 0.0], -core::f32::consts::FRAC_PI_2, 0, 0).unwrap();
        w_occ.bipeds[e2].name_id = 6;
        for _ in 0..5 {
            w_occ.tick_controls_world(ControlValues::default(), CollisionWorld::from_flat(&wall_and_floor));
        }
        assert_eq!(w_occ.reticle_hover_alpha, 0.0, "Solid wall cover must block player hover name!");

        // 5. Campaign maps must NOT display MP bot hover names.
        let mut w_camp = World::new([0.0, 0.0, 0.0], 0.0);
        w_camp.script_vm.mission_id = 1; // Halo (a30)
        let _m = w_camp.spawn_ai_actor(ai::ACTOR_MARINE, TEAM_HUMAN, 0, [8.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        for _ in 0..4 {
            w_camp.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w_camp.reticle_hover_alpha, 0.0, "Campaign NPCs must not trigger MP reticle player names");
    }

    #[test]
    fn hangemhigh_spawns_floor_sightlines_and_pickups_verified_against_bsp() {
        extern crate std;
        let bsp_path = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/hangemhigh/bsp0.hpak";
        let prop_path = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/hangemhigh/props.hpak";
        let Ok(bsp_bytes) = std::fs::read(bsp_path) else {
            return;
        };
        let hdr = pack_format::parse_header(&bsp_bytes).expect("hangemhigh bsp header");
        let (ch, cells, tris) = pack_format::pack_collision(&bsp_bytes, hdr).expect("hangemhigh bsp collision");
        let col = CollisionWorld::from_pack(ch, cells, tris);
        let (_pf_hdr, nav_nodes, _pf_edges) = pack_format::pack_pathfinding(&bsp_bytes, hdr).expect("hangemhigh navmesh");
        assert!(nav_nodes.len() >= 400, "Hang 'Em High must have cooked multi-tier navmesh, got {}", nav_nodes.len());

        let mut w = World::new([14.54, 9.36, -3.36], -1.09);
        w.script_vm.mission_id = pack_format::campaign::HANG_EM_HIGH_MISSION_ID;
        w.mp_config.team1_bots = 8;
        w.mp_config.team2_bots = 8;
        if let Ok(pb) = std::fs::read(prop_path) {
            let (_mach, pks) = w.load_props_pack(&pb, false);
            assert!(pks >= 25, "Hang 'Em High must load retail pickups! got {pks}");
        }
        let spawned = w.spawn_hangemhigh_bots();
        assert_eq!(spawned, 16, "Hang 'Em High must spawn all 16 bots cleanly");

        // Verify EVERY active player & bot spawn sits over solid BSP floor AND has >= 3.0 wu forward sightline (never facing a wall!)
        for (bi, b) in w.bipeds.iter().enumerate() {
            if !b.active {
                continue;
            }
            let floor_hit = collision::raycast_world([b.pos[0], b.pos[1], b.pos[2] + 0.85], [0.0, 0.0, -1.0], 2.2, col);
            assert!(
                floor_hit.is_some_and(|h| h.normal[2] >= 0.55),
                "Hang 'Em High biped[{bi}] at {:?} has no solid floor!",
                b.pos
            );
            let (sy, cy) = sim_sin_cos(b.yaw);
            let eye = [b.pos[0], b.pos[1], b.pos[2] + 0.52];
            let clear_t = collision::raycast_world(eye, [cy, sy, 0.0], 10.0, col).map_or(10.0, |h| h.t);
            assert!(
                clear_t >= 3.0,
                "Hang 'Em High biped[{bi}] at {:?} yaw={:.2} faces wall only {:.2} wu away!",
                b.pos, b.yaw, clear_t
            );
        }

        // Run 60 ticks of live multi-tier AI combat on real Hang 'Em High BSP & verify zero wall crossings & zero falls out of world!
        w.mp_config.team1_bots = 4;
        w.mp_config.team2_bots = 4;
        let _ = w.spawn_hangemhigh_bots();
        let view = ai::AiViewParams::from_player(&w);
        for _ in 0..60 {
            w.tick_controls_world(ControlValues::default(), col);
            w.step_ai(col, nav_nodes, &[], view, false);
            w.step_multiplayer_slayer_with_col(Some(col));
        }
        assert_eq!(w.wall_crossings, 0, "Hang 'Em High must have 0 wall crossings during 60 ticks!");
        assert!(w.bipeds[0].pos[2] > -10.0, "Player must not fall through Hang 'Em High floor: {:?}", w.bipeds[0].pos);
    }

    #[test]
    fn chillout_spawns_floor_teleporters_and_pickups_verified_against_bsp() {
        extern crate std;
        let bsp_path = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/chillout/bsp0.hpak";
        let prop_path = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/chillout/props.hpak";
        let Ok(bsp_bytes) = std::fs::read(bsp_path) else {
            return;
        };
        let hdr = pack_format::parse_header(&bsp_bytes).expect("chillout bsp header");
        let (ch, cells, tris) = pack_format::pack_collision(&bsp_bytes, hdr).expect("chillout bsp collision");
        let col = CollisionWorld::from_pack(ch, cells, tris);
        let (_pf_hdr, nav_nodes, _pf_edges) = pack_format::pack_pathfinding(&bsp_bytes, hdr).expect("chillout navmesh");
        assert!(nav_nodes.len() >= 200, "Chill Out must have cooked multi-tier navmesh, got {}", nav_nodes.len());

        let mut w = World::new([6.46, 1.23, 2.38], -0.785);
        w.script_vm.mission_id = pack_format::campaign::CHILL_OUT_MISSION_ID;
        w.mp_config.team1_bots = 8;
        w.mp_config.team2_bots = 8;
        if let Ok(pb) = std::fs::read(prop_path) {
            let (_mach, pks) = w.load_props_pack(&pb, false);
            assert!(pks >= 20, "Chill Out must load retail pickups! got {pks}");
        }
        let spawned = w.spawn_chillout_bots();
        assert_eq!(spawned, 16, "Chill Out must spawn all 16 bots cleanly");
        assert_eq!(w.teleporter_count, 3, "Chill Out must configure all 3 retail Covenant teleporters");

        // Verify EVERY active player & bot spawn sits over solid BSP floor.
        for (bi, b) in w.bipeds.iter().enumerate() {
            if !b.active {
                continue;
            }
            let floor_hit = collision::raycast_world([b.pos[0], b.pos[1], b.pos[2] + 0.85], [0.0, 0.0, -1.0], 2.2, col);
            assert!(
                floor_hit.is_some_and(|h| h.normal[2] >= 0.55),
                "Chill Out biped[{bi}] at {:?} has no solid floor!",
                b.pos
            );
        }

        // Verify all 3 teleporter destinations sit over solid BSP floor and stepping into each teleports the player!
        for ti in 0..3 {
            let tp = w.teleporters[ti];
            assert!(tp.active);
            let exit_floor = collision::raycast_world([tp.to_pos[0], tp.to_pos[1], tp.to_pos[2] + 0.85], [0.0, 0.0, -1.0], 2.2, col);
            assert!(
                exit_floor.is_some_and(|h| h.normal[2] >= 0.55),
                "Chill Out teleporter[{ti}] exit {:?} has no solid floor!",
                tp.to_pos
            );
            w.bipeds[0].pos = tp.from_pos;
            w.bipeds[0].teleporter_lock = 0;
            w.tick_controls_world(ControlValues::default(), col);
            let dx = w.bipeds[0].pos[0] - tp.to_pos[0];
            let dy = w.bipeds[0].pos[1] - tp.to_pos[1];
            assert!(
                dx * dx + dy * dy < 1.0,
                "Chill Out teleporter[{ti}] failed to warp player from {:?} to {:?}, ended at {:?}",
                tp.from_pos, tp.to_pos, w.bipeds[0].pos
            );
        }

        // Run 360 ticks (12s) of live multi-tier AI Team Slayer on real Chill Out BSP under BOTH
        // `scheduler_enabled = false` (dedicated server) and `scheduler_enabled = true` (PSP runtime):
        // verify EVERY Team 1 (player's team!) and Team 2 bot actively navigates ramps & rooms cleanly
        // with 0 wall crossings & 0 floor falls!
        for &sched in &[false, true] {
            let mut sim = World::new([6.46, 1.23, 2.38], 1.57);
            sim.script_vm.mission_id = pack_format::campaign::CHILL_OUT_MISSION_ID;
            sim.mp_config.mode = pack_format::campaign::MpMode::TeamSlayer;
            sim.mp_config.team1_bots = 3;
            sim.mp_config.team2_bots = 4;
            let _ = sim.spawn_chillout_bots();
            let mut start_pos = [[0.0f32; 3]; MAX_BIPEDS];
            let mut max_disp = [0.0f32; MAX_BIPEDS];
            let mut max_stuck = [0u8; MAX_BIPEDS];
            for bi in 1..MAX_BIPEDS {
                if sim.bipeds[bi].active {
                    start_pos[bi] = sim.bipeds[bi].pos;
                }
            }
            let view = ai::AiViewParams::from_player(&sim);
            for _ in 0..360 {
                sim.tick_controls_world(ControlValues::default(), col);
                sim.step_ai(col, nav_nodes, &[], view, sched);
                sim.step_multiplayer_slayer_with_col(Some(col));
                for bi in 1..MAX_BIPEDS {
                    if sim.bipeds[bi].active && sim.bipeds[bi].health > 0.0 {
                        let dx = sim.bipeds[bi].pos[0] - start_pos[bi][0];
                        let dy = sim.bipeds[bi].pos[1] - start_pos[bi][1];
                        let dz = sim.bipeds[bi].pos[2] - start_pos[bi][2];
                        let d = (dx * dx + dy * dy + dz * dz).sqrt();
                        if d > max_disp[bi] {
                            max_disp[bi] = d;
                        }
                        if sim.ai[bi].stuck_ticks > max_stuck[bi] {
                            max_stuck[bi] = sim.ai[bi].stuck_ticks;
                        }
                    }
                }
            }
            assert_eq!(sim.wall_crossings, 0, "Chill Out (sched={sched}) must have 0 wall crossings!");
            assert!(sim.bipeds[0].pos[2] > -5.0, "Player must not fall through Chill Out floor: {:?}", sim.bipeds[0].pos);
            for bi in 1..=7 {
                assert!(
                    max_disp[bi] >= 4.0,
                    "Chill Out (sched={sched}) bot[{bi}] (team={}) barely moved (max_disp={:.2}, pos={:?}, max_stuck={})!",
                    sim.bipeds[bi].team,
                    max_disp[bi],
                    sim.bipeds[bi].pos,
                    max_stuck[bi],
                );
            }
        }
    }

    #[test]
    fn mp_ai_warthog_rare_boarding_dismount_and_fair_gunner_balance() {
        let floor = [
            make_collision_tri([-40.0, -40.0, 0.0], [140.0, -40.0, 0.0], [140.0, 40.0, 0.0]),
            make_collision_tri([-40.0, -40.0, 0.0], [140.0, 40.0, 0.0], [-40.0, 40.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);

        // 1. Bots do NOT immediately steal the Warthog in the first 6 seconds (`tick_count < 180`).
        let mut w = World::new([80.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        let vi = w.spawn_vehicle(vehicle::VehicleKind::Warthog, [0.0, 0.0, 0.0], 0.0).unwrap();
        let drv = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 0, 0, [1.2, 0.0, 0.0], 0.0, 0, 0).unwrap();
        for _ in 0..90 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w.vehicles[vi].seats[0], -1, "Bots must not steal Warthogs during opening 6 seconds!");

        // 2. When an AI bot IS driving a Warthog and its shields break, it bails out immediately & starts 20s cooldown!
        w.vehicles[vi].seats[0] = drv as i16;
        let gun = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 0, 0, [-1.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
        w.vehicles[vi].seats[1] = gun as i16;
        w.bipeds[drv].shield = 10.0;
        w.tick_controls_world(ControlValues::default(), col);
        assert_eq!(w.vehicles[vi].seats[0], -1, "Shield-broken AI driver must bail out of Warthog immediately!");
        assert!(w.vehicles[vi].ai_board_cd >= 590, "Warthog must enter 20s AI board cooldown after exit!");

        // 3. Gunner dismounts quickly (< 1s) once the AI driver hops out!
        for _ in 0..25 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w.vehicles[vi].seats[1], -1, "MP AI gunner must dismount quickly after driver exits!");

        // 4. Even with full shields & open road, AI driver automatically hops off after ~9s max ride!
        let mut w2 = World::new([120.0, 0.0, 0.0], 0.0);
        w2.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        let vi2 = w2.spawn_vehicle(vehicle::VehicleKind::Warthog, [0.0, 0.0, 0.0], 0.0).unwrap();
        let d2 = w2.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 0, 0, [0.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
        let g2 = w2.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 0, 0, [-1.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
        w2.vehicles[vi2].seats[0] = d2 as i16;
        w2.vehicles[vi2].seats[1] = g2 as i16;
        for _ in 0..280 {
            w2.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(w2.vehicles[vi2].seats[0], -1, "AI Warthog driver must dismount cleanly after ~9s ride!");
        assert!(w2.vehicles[vi2].ai_board_cd > 500);
    }


    #[test]
    fn opence_warthog_speed_bounce_steer_flip_and_wall_safety() {
        use collision::{make_collision_tri, CollisionWorld};
        use controls::ControlValues;
        use vehicle::VehicleKind;

        // 1. Speed & Timing (flat floor): heavy slower cruise (~6.1-6.8 wu/s) and settles flush on ground!
        {
            let mut w = World::new([-5.0, 0.0, 0.0], 0.0);
            let vi = w.spawn_vehicle(VehicleKind::Warthog, [0.0, 0.0, 0.05], 0.0).unwrap();
            w.vehicles[vi].seats[0] = 0;
            w.bipeds[0].yaw = 0.0;
            let mut max_spd = 0.0f32;
            for _ in 0..90 {
                w.tick_controls(ControlValues { move_forward: 1.0, ..Default::default() }, &[]);
                let v = &w.vehicles[vi];
                let s = sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
                if s > max_spd { max_spd = s; }
            }
            assert!(max_spd >= 5.8 && max_spd <= 7.2, "Warthog flat top speed must be heavy & controlled (5.8..7.2 wu/s), got {max_spd:.2}");
            assert!(w.vehicles[vi].pos[0] > 12.0, "Warthog must cover > 12 wu in 3s, got {:.2}", w.vehicles[vi].pos[0]);
            assert!(w.vehicles[vi].pos[2].abs() < 0.08, "Warthog tires must ride flush on floor, z={:.3}", w.vehicles[vi].pos[2]);
        }

        // 2. Suspension Bounce: dropping from z = 3.0 wu rebounds cleanly via damped spring-damper and settles flush!
        {
            let mut w = World::new([-10.0, 0.0, 0.0], 0.0);
            let vi = w.spawn_vehicle(VehicleKind::Warthog, [0.0, 0.0, 3.0], 0.0).unwrap();
            let mut hit_ground = false;
            let mut peak_rebound_vz = 0.0f32;
            let mut heard_susp = false;
            for _ in 0..140 {
                w.tick_controls(ControlValues::default(), &[]);
                if w.vehicles[vi].on_ground { hit_ground = true; }
                if hit_ground && w.vehicles[vi].vel[2] > peak_rebound_vz {
                    peak_rebound_vz = w.vehicles[vi].vel[2];
                }
                if w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::WarthogSuspension) {
                    heard_susp = true;
                }
            }
            assert!(hit_ground, "Dropped Warthog must hit floor");
            assert!(peak_rebound_vz > 0.25, "Warthog suspension must rebound cleanly after drop, got peak vz={peak_rebound_vz:.3}");
            assert!(heard_susp, "Hard Warthog drop must trigger WarthogSuspension clunk sound");
            assert!(w.vehicles[vi].pos[2] > -0.05 && w.vehicles[vi].pos[2] < 0.08, "Warthog must settle flush on floor, z={:.3}", w.vehicles[vi].pos[2]);
        }

        // 3. 4-Wheel Counter-Steering + Handbrake Powerslide Drift: turns cleanly toward camera look yaw & skids on handbrake!
        {
            let mut w = World::new([-5.0, 0.0, 0.0], 0.0);
            let vi = w.spawn_vehicle(VehicleKind::Warthog, [0.0, 0.0, 0.05], 0.0).unwrap();
            w.vehicles[vi].seats[0] = 0;
            w.bipeds[0].yaw = 0.0;
            for _ in 0..40 {
                w.tick_controls(ControlValues { move_forward: 1.0, ..Default::default() }, &[]);
            }
            // Look 90° left and hold handbrake + turn -> Warthog swings left with lateral drift & body roll!
            w.bipeds[0].yaw = core::f32::consts::FRAC_PI_2;
            let mut max_roll = 0.0f32;
            let mut heard_skid = false;
            for t in 0..35 {
                let hb = t < 15;
                w.tick_controls(ControlValues { move_forward: 1.0, jump: hb, ..Default::default() }, &[]);
                max_roll = max_roll.max(w.vehicles[vi].roll.abs());
                if w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::WarthogSkid) {
                    heard_skid = true;
                }
            }
            assert!(w.vehicles[vi].yaw > 0.65, "4-wheel steering must turn Warthog strongly left, yaw={:.3}", w.vehicles[vi].yaw);
            assert!(max_roll > 0.025, "Hard turn must induce real suspension body roll, max_roll={max_roll:.4}");
            assert!(heard_skid, "Handbrake powerslide must trigger WarthogSkid audio");
        }

        // 4. Explosion Flip + Auto-Eject + "Press Use to Flip Warthog" Upending Recovery!
        {
            let mut w = World::new([-6.0, 0.0, 0.0], 0.0);
            let vi = w.spawn_vehicle(VehicleKind::Warthog, [0.0, 0.0, 0.05], 0.0).unwrap();
            w.vehicles[vi].seats[0] = 0; // Player seated inside
            // Off-center blast right beneath the right side of the Warthog -> launches & flips it!
            w.vehicles[vi].apply_explosion_impulse([0.0, -0.85, 0.05], 9.0, 6.2, 5.4);
            let mut ever_flipped = false;
            for _ in 0..110 {
                w.tick_controls(ControlValues::default(), &[]);
                if w.vehicles[vi].is_flipped() {
                    ever_flipped = true;
                }
            }
            assert!(ever_flipped, "Off-center explosion must impart real roll torque and flip Warthog! up={:?}", w.vehicles[vi].up);
            // Force settled upside-down state to test auto-eject & player flip-upright deterministically
            w.vehicles[vi].pos = [0.0, 0.0, 1.05];
            w.vehicles[vi].forward = [1.0, 0.0, 0.0];
            w.vehicles[vi].up = [0.0, 0.0, -1.0];
            w.vehicles[vi].vel = [0.0; 3];
            w.vehicles[vi].ang_vel = [0.0; 3];
            w.vehicles[vi].at_rest = false;
            w.vehicles[vi].seats[0] = 0;
            for _ in 0..20 {
                w.tick_controls(ControlValues::default(), &[]);
            }
            assert_eq!(w.biped_vehicle(0), None, "Flipped Warthog must auto-eject driver (OpenCE bipeds.c:4248)");
            assert!(w.vehicles[vi].is_flipped(), "Upside-down Warthog must remain flipped on turret/rollcage");
            // Walk player beside flipped Warthog and press Use -> flips back upright onto wheels!
            let com = w.vehicles[vi].com_world();
            w.bipeds[0].pos = [com[0], com[1] + 1.8, 0.0];
            assert_eq!(w.near_flippable_warthog(0), Some(vi), "Player beside flipped Warthog must see flip prompt");
            w.tick_controls(ControlValues { use_action: true, ..Default::default() }, &[]);
            assert_eq!(w.biped_vehicle(0), None, "Pressing Use on flipped Warthog must flip it, NOT enter it!");
            assert!(w.vehicles[vi].upending_ticks > 0, "Pressing Use must start OpenCE upending roll torque");
            for _ in 0..70 {
                w.tick_controls(ControlValues::default(), &[]);
            }
            assert!(w.vehicles[vi].up[2] > 0.85, "Upending flip must roll Warthog cleanly back upright! up={:?}", w.vehicles[vi].up);
        }

        // 5. High-Speed Wall Slam: Zero Tunneling + Chunky Metallic Impact Bounce!
        {
            let geom = [
                // Wide flat floor at z = 0
                make_collision_tri([-20.0, -20.0, 0.0], [20.0, -20.0, 0.0], [20.0, 20.0, 0.0]),
                make_collision_tri([-20.0, -20.0, 0.0], [20.0, 20.0, 0.0], [-20.0, 20.0, 0.0]),
                // Solid vertical wall at x = 12.0 facing -X
                make_collision_tri([12.0, -20.0, 0.0], [12.0, -20.0, 8.0], [12.0, 20.0, 8.0]),
                make_collision_tri([12.0, -20.0, 0.0], [12.0, 20.0, 8.0], [12.0, 20.0, 0.0]),
            ];
            let col = CollisionWorld::from_flat(&geom);
            let mut w = World::new([-5.0, 0.0, 0.0], 0.0);
            let vi = w.spawn_vehicle(VehicleKind::Warthog, [0.0, 0.0, 0.05], 0.0).unwrap();
            w.vehicles[vi].seats[0] = 0;
            w.bipeds[0].yaw = 0.0;
            let mut heard_impact = false;
            for _ in 0..95 {
                w.tick_controls_world(ControlValues { move_forward: 1.0, ..Default::default() }, col);
                if w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::WarthogImpact) {
                    heard_impact = true;
                }
                assert!(
                    w.vehicles[vi].pos[0] < 11.35,
                    "Warthog MUST NEVER clip through solid vertical wall at x=12.0! pos={:?}",
                    w.vehicles[vi].pos
                );
            }
            assert!(heard_impact, "Full-speed wall slam must trigger metallic WarthogImpact audio");
        }
    }

    #[test]
    fn grenade_throw_cancels_shooting_and_needler_melee_plays_full_48f() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.bipeds[0].grenades = 2;
        w.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::AssaultRifle, mag_ammo: 60, reserve_ammo: 120 };
        w.bipeds[0].active_weapon = 0;

        // Fire 1 round first
        w.tick_controls(ControlValues { fire: true, ..Default::default() }, &[]);
        let ammo_after_shot1 = w.bipeds[0].weapons[0].mag_ammo;
        assert_eq!(ammo_after_shot1, 59, "AR should fire 1 round on first tick");

        // Now throw a grenade WHILE continuing to hold Fire -> shooting MUST immediately cancel!
        w.tick_controls(ControlValues { fire: true, throw_grenade: true, ..Default::default() }, &[]);
        assert_eq!(w.bipeds[0].grenades, 1, "Grenade must be thrown");
        assert_eq!(w.bipeds[0].weapons[0].mag_ammo, ammo_after_shot1, "Throwing grenade while firing MUST cancel shooting immediately!");
        assert_eq!(w.fp_weapon.state, fp_weapon::FpAnimState::ThrowGrenade);

        // Hold fire for next 12 ticks while throw animation is active -> still must NOT shoot!
        for _ in 0..12 {
            w.tick_controls(ControlValues { fire: true, ..Default::default() }, &[]);
        }
        assert_eq!(w.bipeds[0].weapons[0].mag_ammo, ammo_after_shot1, "Must not shoot during active grenade throw animation!");

        // After throw lock finishes, holding fire resumes shooting cleanly
        for _ in 0..10 {
            w.tick_controls(ControlValues { fire: true, ..Default::default() }, &[]);
        }
        assert!(w.bipeds[0].weapons[0].mag_ammo < ammo_after_shot1, "Firing must resume after grenade throw finishes");

        // Needler melee clip duration must match retail 48f (not cut short at 34f!)
        assert_eq!(
            fp_weapon::FpWeaponController::clip_duration(WeaponKind::Needler, fp_weapon::FpAnimState::Melee),
            48,
            "Needler melee must play all 48 retail frames"
        );
    }

    #[test]
    fn b30_normal_beach_combat_marines_and_player_survive() {
        extern crate std;
        let base = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/b30";
        let (Ok(bsp_bytes), Ok(scr_bytes), Ok(pr_bytes), Ok(sh_bytes)) = (
            std::fs::read(std::format!("{}/bsp0.hpak", base)),
            std::fs::read(std::format!("{}/scripts.hpak", base)),
            std::fs::read(std::format!("{}/props.hpak", base)),
            std::fs::read(std::format!("{}/shared.hpak", base)),
        ) else {
            return;
        };
        let sa_bytes = std::fs::read(std::format!("{}/script_audio.hpak", base)).unwrap_or_default();
        let bhdr = pack_format::parse_header(&bsp_bytes).expect("b30 bsp hdr");
        let (chdr, cells, ctris) = pack_format::pack_collision(&bsp_bytes, bhdr).expect("b30 col");
        let col = CollisionWorld::from_pack(chdr, cells, ctris);
        let phdr = pack_format::prop_pack::parse_prop_header(&pr_bytes).expect("b30 prop hdr");
        let obj_names = pack_format::prop_pack::prop_names(&pr_bytes, phdr);
        let prop_pls = pack_format::prop_pack::prop_placements(&pr_bytes, phdr);
        let shdr = pack_format::parse_shared_header(&sh_bytes).expect("b30 shared hdr");
        let (encs, squads, spawns, fps) = pack_format::shared_encounters(&sh_bytes, shdr).expect("b30 encs");
        let sa_entries = pack_format::parse_script_audio_header(&sa_bytes).map(|(_, e)| e).unwrap_or(&[]);

        let mut w = World::new(chdr.spawn_pos, chdr.spawn_facing);
        w.script_vm.mission_id = 3;
        w.difficulty = pack_format::campaign::Difficulty::Normal;
        assert!(w.load_script_pack(&scr_bytes));

        let nav_nodes = pack_format::pack_pathfinding(&bsp_bytes, bhdr).map_or(&[][..], |(_, n, _)| n);
        // Skip intro at t=60 to land immediately on beach, then run 360 ticks (12 seconds) of full live beach combat!
        for t in 0..420u32 {
            let skip = t == 60;
            let _acts = w.step_hs_vm_with_assets(&scr_bytes, encs, squads, spawns, fps, obj_names, prop_pls, sa_entries, 16, skip);
            w.snap_hs_bipeds_and_riders(&col, &scr_bytes, prop_pls);
            if !w.hs_vm.cinematic_active && !w.hs_vm.camera_control {
                let mut av = ai::AiViewParams::from_player(&w);
                av.far_plane_wu = 140.0;
                let _ = w.step_ai(col, nav_nodes, fps, av, true);
                w.tick_controls_world(ControlValues::default(), col);
            }
        }
        let alive_marines = w.bipeds.iter().skip(1).filter(|b| b.active && b.health > 0.0 && b.team == ai::TEAM_HUMAN).count();
        let total_marines = w.bipeds.iter().skip(1).filter(|b| b.active && b.team == ai::TEAM_HUMAN).count();
        std::println!(
            "[b30 beach combat] player hp={:.1} sh={:.1} | alive_marines={}/{}",
            w.player().health, w.player().shield, alive_marines, total_marines
        );
        assert!(w.player().health > 0.0, "Player must not instantly die on Normal b30 beach!");
        assert!(alive_marines >= 4, "At least 4 beach Marines should survive 12s of Normal beach landing, got {}/{}", alive_marines, total_marines);

        // Also test watching the full Echo 419 insertion cutscene without skipping (t=0..1350):
        // verify neither player nor beach Marines instantly die on Pelican drop!
        let mut w2 = World::new(chdr.spawn_pos, chdr.spawn_facing);
        w2.script_vm.mission_id = 3;
        w2.difficulty = pack_format::campaign::Difficulty::Normal;
        assert!(w2.load_script_pack(&scr_bytes));
        let mut prev_seat = false;
        for _t in 0..1350u32 {
            let _acts = w2.step_hs_vm_with_assets(&scr_bytes, encs, squads, spawns, fps, obj_names, prop_pls, sa_entries, 16, false);
            w2.snap_hs_bipeds_and_riders(&col, &scr_bytes, prop_pls);
            if w2.hs_vm.player_in_cryotube && w2.hs_vm.cryotube_name_idx >= 0 {
                if let Some(o) = w2.hs_vm.get_obj_override(w2.hs_vm.cryotube_name_idx as u16) {
                    if o.has_pos {
                        let pi = w2.player_index;
                        w2.bipeds[pi].pos = [o.pos[0], o.pos[1], o.pos[2] + 0.44];
                        w2.bipeds[pi].vel = [0.0; 3];
                        w2.bipeds[pi].on_ground = true;
                    }
                }
            }
            let cur_seat = w2.hs_vm.player_in_cryotube;
            if prev_seat && !cur_seat {
                let pi = w2.player_index;
                let p = w2.bipeds[pi].pos;
                if let Some(hit) = collision::raycast_world([p[0], p[1], p[2] + 4.5], [0.0, 0.0, -1.0], 14.0, col) {
                    w2.bipeds[pi].pos[2] = (hit.point[2] + 0.08).max(p[2]);
                    w2.bipeds[pi].vel = [0.0; 3];
                    w2.bipeds[pi].on_ground = true;
                }
            }
            prev_seat = cur_seat;
            if !w2.hs_vm.cinematic_active && !w2.hs_vm.camera_control {
                let mut av = ai::AiViewParams::from_player(&w2);
                av.far_plane_wu = 140.0;
                let _ = w2.step_ai(col, nav_nodes, fps, av, true);
                w2.tick_controls_world(ControlValues::default(), col);
            }
        }
        let alive_m2 = w2.bipeds.iter().skip(1).filter(|b| b.active && b.health > 0.0 && b.team == ai::TEAM_HUMAN).count();
        let total_m2 = w2.bipeds.iter().skip(1).filter(|b| b.active && b.team == ai::TEAM_HUMAN).count();
        std::println!(
            "[b30 full cutscene->beach] player hp={:.1} sh={:.1} pos=({:.1},{:.1},{:.1}) | alive_marines={}/{}",
            w2.player().health, w2.player().shield, w2.player().pos[0], w2.player().pos[1], w2.player().pos[2], alive_m2, total_m2
        );
        assert!(w2.player().health > 0.0, "Player must not die after full b30 Pelican landing!");
        assert!(alive_m2 >= 4, "Beach Marines must not die after full b30 Pelican landing ({}/{})", alive_m2, total_m2);
    }

    #[test]
    fn v8_bullet_and_plasma_burn_decals_deterministic_spawn_tick() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.tick_count = 42;
        let rng_before = w.rng_state;
        w.add_decal_kind([1.0, 2.0, 3.0], [0.0, 1.0, 0.0], DECAL_BULLET, 0.08);
        assert_eq!(w.rng_state, rng_before, "add_decal_kind must not mutate RNG state (MP determinism)");
        assert!(w.decals[0].active);
        assert_eq!(w.decals[0].kind, DECAL_BULLET);
        assert_eq!(w.decals[0].spawn_tick, 42);

        w.tick_count = 100;
        w.add_decal([4.0, 5.0, 6.0], [1.0, 0.0, 0.0]);
        w.mark_last_decal_plasma();
        assert_eq!(w.rng_state, rng_before, "add_decal + mark_last_decal_plasma must preserve RNG state");
        assert!(w.decals[1].active);
        assert_eq!(w.decals[1].kind, DECAL_PLASMA_BURN);
        assert_eq!(w.decals[1].spawn_tick, 100);
        assert!(w.decals[1].radius >= 0.11);
        assert_ne!(w.decals[0].angle, w.decals[1].angle, "Distinct decals should get distinct deterministic angles");
    }

    #[test]
    fn mp_bot_finite_rocket_ammo_reload_shotgun_and_respawn_reset() {
        let floor = [
            make_collision_tri([-40.0, -40.0, 0.0], [40.0, -40.0, 0.0], [40.0, 40.0, 0.0]),
            make_collision_tri([-40.0, -40.0, 0.0], [40.0, 40.0, 0.0], [-40.0, 40.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        w.difficulty = pack_format::campaign::Difficulty::Heroic;
        // Give player huge HP so we can count exact rockets fired by the bot.
        w.bipeds[0].health = 99999.0;
        w.bipeds[0].max_health = 99999.0;
        w.bipeds[0].shield = 99999.0;
        w.bipeds[0].max_shield = 99999.0;

        // 1. Spawn a Spartan Bot with a Rocket Launcher (2 loaded + 4 reserve = 6 rockets total).
        let bi = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 1, 6, [12.0, 0.0, 0.0], core::f32::consts::PI, 0, 0).unwrap();
        assert_eq!(w.bipeds[bi].weapons[0].kind, WeaponKind::RocketLauncher);
        assert_eq!(w.bipeds[bi].weapons[0].mag_ammo, 2);
        assert_eq!(w.bipeds[bi].weapons[0].reserve_ammo, 4);
        w.ai[bi].react_ticks = 0;
        w.ai[bi].fire_cd = 0;

        let mut rockets_spawned = 0usize;
        let mut prev_proj = [false; MAX_PROJECTILES];
        let mut saw_reload_delay = false;
        for _ in 0..900 {
            w.bipeds[bi].pos = [12.0, 0.0, 0.0];
            w.bipeds[bi].vel = [0.0; 3];
            w.bipeds[bi].yaw = core::f32::consts::PI;
            w.bipeds[0].pos = [0.0, 0.0, 0.0];
            let av = ai::AiViewParams::from_player(&w);
            let _ = w.step_ai(col, &[], &[], av, true);
            for pi in 0..MAX_PROJECTILES {
                let active_r = w.projectiles[pi].active && w.projectiles[pi].kind == ProjectileKind::Rocket;
                if active_r && !prev_proj[pi] {
                    rockets_spawned += 1;
                    if rockets_spawned == 2 && w.ai[bi].fire_cd >= 100 {
                        saw_reload_delay = true;
                    }
                }
                prev_proj[pi] = active_r;
            }
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert_eq!(rockets_spawned, 6, "MP bot with 2+4 Rocket Launcher MUST fire at most 6 rockets, got {}", rockets_spawned);
        assert!(saw_reload_delay, "MP bot MUST wait the ~111-tick reload after firing 2 rockets!");
        assert_ne!(w.ai[bi].weapon_kind, 6, "MP bot MUST swap back to sidearm after spending all 6 rockets!");
        assert!(
            matches!(w.bipeds[bi].weapons[0].kind, WeaponKind::AssaultRifle | WeaponKind::Pistol),
            "MP bot sidearm fallback must be AR or Pistol, got {:?}",
            w.bipeds[bi].weapons[0].kind
        );

        // 2. Picking up an M90 Shotgun (subtype 7) MUST equip Shotgun (7), NEVER Rocket Launcher (6)!
        let mut w2 = World::new([0.0, 0.0, 0.0], 0.0);
        w2.script_vm.mission_id = pack_format::campaign::CHILL_OUT_MISSION_ID;
        let bi2 = w2.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 1, 0, [6.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
        w2.pickups[0] = props::SimPickup {
            active: true,
            is_weapon: true,
            subtype: 7, // M90 Shotgun
            pos: [6.2, 0.0, 0.0],
            spawn_pos: [6.2, 0.0, 0.0],
            ammo_loaded: 12,
            ammo_reserve: 24,
            ..props::SimPickup::EMPTY
        };
        let av2 = ai::AiViewParams::from_player(&w2);
        let _ = w2.step_ai(col, &[], &[], av2, true);
        assert_eq!(w2.ai[bi2].weapon_kind, 7, "Shotgun pickup MUST set weapon_kind=7, NOT clamp to Rocket Launcher (6)!");
        assert_eq!(w2.bipeds[bi2].weapons[0].kind, WeaponKind::Shotgun);

        // 3. Dead Rocket Launcher bot MUST respawn with standard AR/Pistol (NOT Rocket Launcher!).
        w2.ai[bi2].weapon_kind = 6;
        w2.bipeds[bi2].weapons[0] = WeaponSlot { kind: WeaponKind::RocketLauncher, mag_ammo: 2, reserve_ammo: 4 };
        w2.bipeds[bi2].health = 0.0;
        for _ in 0..95 {
            w2.step_multiplayer_slayer();
        }
        assert!(w2.bipeds[bi2].health > 0.0, "Bot should respawn after 90 ticks");
        assert_ne!(w2.ai[bi2].weapon_kind, 6, "Respawned bot MUST NOT keep picked-up Rocket Launcher!");
        assert!(matches!(w2.bipeds[bi2].weapons[0].kind, WeaponKind::AssaultRifle | WeaponKind::Pistol));
    }

    #[test]
    fn wizard_and_damnation_spawns_teleporters_pickups_and_zero_wall_clip_verified() {
        extern crate std;
        for (code, mid, exp_teles, min_z) in [
            ("wizard", pack_format::campaign::WIZARD_MISSION_ID, 4usize, -6.5f32),
            ("damnation", pack_format::campaign::DAMNATION_MISSION_ID, 2usize, -2.5f32),
        ] {
            let bsp_path = std::format!("<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/{code}/bsp0.hpak");
            let prop_path = std::format!("<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/{code}/props.hpak");
            let Ok(bsp_bytes) = std::fs::read(&bsp_path) else {
                continue;
            };
            let hdr = pack_format::parse_header(&bsp_bytes).expect("bsp header");
            let (ch, cells, tris) = pack_format::pack_collision(&bsp_bytes, hdr).expect("bsp collision");
            let col = CollisionWorld::from_pack(ch, cells, tris);
            let (_pf_hdr, nav_nodes, _pf_edges) = pack_format::pack_pathfinding(&bsp_bytes, hdr).expect("navmesh");
            assert!(nav_nodes.len() >= 150, "{code} must have cooked navmesh, got {}", nav_nodes.len());

            let mut w = World::new(ch.spawn_pos, ch.spawn_facing);
            w.script_vm.mission_id = mid;
            w.mp_config.team1_bots = 8;
            w.mp_config.team2_bots = 8;
            if let Ok(pb) = std::fs::read(&prop_path) {
                let (_mach, pks) = w.load_props_pack(&pb, false);
                assert!(pks >= 15, "{code} must load retail pickups! got {pks}");
            }
            let spawned = if mid == pack_format::campaign::WIZARD_MISSION_ID {
                w.spawn_wizard_bots()
            } else {
                w.spawn_damnation_bots()
            };
            assert_eq!(spawned, 16, "{code} must spawn all 16 bots cleanly");
            assert_eq!(w.teleporter_count as usize, exp_teles, "{code} teleporter count");

            // Every active player & bot spawn must sit over solid BSP floor.
            for (bi, b) in w.bipeds.iter().enumerate() {
                if !b.active {
                    continue;
                }
                let floor_hit = collision::raycast_world([b.pos[0], b.pos[1], b.pos[2] + 0.85], [0.0, 0.0, -1.0], 2.2, col);
                assert!(
                    floor_hit.is_some_and(|h| h.normal[2] >= 0.55),
                    "{code} biped[{bi}] at {:?} has no solid floor!",
                    b.pos
                );
            }

            // Test teleporter pair 0 fires cleanly when player walks onto from_pos.
            let t0 = w.teleporters[0];
            w.bipeds[0].pos = t0.from_pos;
            w.bipeds[0].vel = [0.0; 3];
            w.tick_controls_world(ControlValues::default(), col);
            let d2 = (w.bipeds[0].pos[0] - t0.to_pos[0]).powi(2) + (w.bipeds[0].pos[1] - t0.to_pos[1]).powi(2);
            assert!(d2 < 1.5 * 1.5, "{code} teleporter 0 did not warp player! pos={:?} to={:?}", w.bipeds[0].pos, t0.to_pos);

            // Run 90 ticks of 4v4 AI combat on real BSP and assert wall_crossings == 0 and no floor falls.
            w.mp_config.team1_bots = 4;
            w.mp_config.team2_bots = 4;
            let _ = if mid == pack_format::campaign::WIZARD_MISSION_ID {
                w.spawn_wizard_bots()
            } else {
                w.spawn_damnation_bots()
            };
            let mut bstarts = [[0.0f32; 3]; MAX_BIPEDS];
            for bi in 0..MAX_BIPEDS {
                bstarts[bi] = w.bipeds[bi].pos;
            }
            w.wall_crossings = 0;
            let view = ai::AiViewParams::from_player(&w);
            for tick in 0..90 {
                w.tick_controls_world(ControlValues::default(), col);
                w.step_ai(col, nav_nodes, &[], view, false);
                w.step_multiplayer_slayer_with_col(Some(col));
                for (bi, b) in w.bipeds.iter().enumerate() {
                    if b.active && b.health > 0.0 {
                        assert!(
                            b.pos[2] > min_z,
                            "{code} tick={tick} biped[{bi}] fell below floor! start={:?} pos={:?} vel={:?} beh={:?} node={}",
                            bstarts[bi], b.pos, b.vel, w.ai[bi].behavior, w.ai[bi].nav_node
                        );
                    }
                }
            }
            assert_eq!(w.wall_crossings, 0, "{code} must have 0 wall crossings during 90 ticks!");
        }
    }

    #[test]
    fn damnation_ladders_and_all_routes_clear() {
        extern crate std;
        let base = std::env::var("HALO_TEST_PACKS").unwrap_or_else(|_| {
            std::format!("{}/.config/ppsspp/PSP/GAME/HALO/packs", std::env::var("HOME").unwrap_or_default())
        });
        let path = std::format!("{base}/damnation/bsp0.hpak");
        let Ok(bsp_bytes) = std::fs::read(&path) else {
            return;
        };
        let hdr = pack_format::parse_header(&bsp_bytes).unwrap();
        let (ch, cells, tris) = pack_format::pack_collision(&bsp_bytes, hdr).unwrap();
        let col = CollisionWorld::from_pack(ch, cells, tris);
        let (_pf_hdr, nav_nodes, _pf_edges) = pack_format::pack_pathfinding(&bsp_bytes, hdr).unwrap();

        // 1. Both physical Damnation ladders must climb cleanly onto their upper decks.
        for (label, pos, yaw, min_ladder_ticks, min_max_z, min_end_z) in [
            ("L1_west_face_east", [2.10, -3.82, 0.05], 0.0, 30u32, 3.35f32, 3.30f32),
            ("L2_east_face_west", [2.65, 5.93, 0.05], core::f32::consts::PI, 10, 1.18, 1.15),
        ] {
            let mut w = World::new(pos, yaw);
            w.script_vm.mission_id = pack_format::campaign::DAMNATION_MISSION_ID;
            let cv = ControlValues { move_forward: 1.0, ..Default::default() };
            let mut max_z = pos[2];
            let mut ladder_ticks = 0u32;
            for _ in 0..90 {
                w.tick_controls_world(cv, col);
                if w.bipeds[0].on_ladder {
                    ladder_ticks += 1;
                }
                if w.bipeds[0].pos[2] > max_z {
                    max_z = w.bipeds[0].pos[2];
                }
            }
            assert!(
                ladder_ticks >= min_ladder_ticks && max_z >= min_max_z && w.bipeds[0].pos[2] >= min_end_z && w.bipeds[0].on_ground,
                "{label} failed to climb cleanly: ladder_ticks={ladder_ticks} max_z={max_z:.2} end={:?} g={}",
                w.bipeds[0].pos, w.bipeds[0].on_ground
            );
        }

        // 2. Live 6v6 Damnation match (NavEdgeOverlay + scheduler_enabled=true) has zero prolonged stalls.
        let mut w = World::new(ch.spawn_pos, ch.spawn_facing);
        w.script_vm.mission_id = pack_format::campaign::DAMNATION_MISSION_ID;
        w.mp_config.team1_bots = 6;
        w.mp_config.team2_bots = 6;
        let _ = w.spawn_damnation_bots();
        let mut nav_overlay = ai::NavEdgeOverlay::EMPTY;
        let tps_arr = w.teleporters;
        let tps = &tps_arr[..(w.teleporter_count as usize).min(MAX_TELEPORTERS)];
        nav_overlay.rebuild(nav_nodes, col, tps);
        let col_ov = col.with_nav_overlay(&nav_overlay);
        for (bi, pos) in [(1usize, [1.12, 7.45, 3.45]), (2, [4.5, 4.0, 3.45]), (3, [8.47, 2.83, 3.45]), (4, [-1.5, 4.0, 3.45])] {
            w.bipeds[bi].pos = pos;
            w.ai[bi].nav_node = -1;
            w.ai[bi].has_waypoint = false;
            w.ai[bi].patrol_wp = (bi as u8 + 4) % 8;
        }
        let mut anchor = [[0.0f32; 3]; MAX_BIPEDS];
        let mut stuck_runs = [0u32; MAX_BIPEDS];
        for bi in 0..MAX_BIPEDS {
            anchor[bi] = w.bipeds[bi].pos;
        }
        let view = ai::AiViewParams::from_player(&w);
        for tick in 0..900 {
            w.tick_controls_world(ControlValues::default(), col_ov);
            w.step_ai(col_ov, nav_nodes, &[], view, true);
            w.step_multiplayer_slayer_with_col(Some(col_ov));
            if tick % 45 == 44 {
                for bi in 1..MAX_BIPEDS {
                    if !w.bipeds[bi].active || w.bipeds[bi].health <= 0.0 {
                        continue;
                    }
                    let d = ((w.bipeds[bi].pos[0] - anchor[bi][0]).powi(2)
                        + (w.bipeds[bi].pos[1] - anchor[bi][1]).powi(2)
                        + (w.bipeds[bi].pos[2] - anchor[bi][2]).powi(2))
                    .sqrt();
                    let moving = w.bipeds[bi].vel[0] * w.bipeds[bi].vel[0]
                        + w.bipeds[bi].vel[1] * w.bipeds[bi].vel[1]
                        > 0.09;
                    if d < 0.70 && (moving || w.ai[bi].behavior != ai::AiBehavior::TakeCover) {
                        stuck_runs[bi] += 1;
                        assert!(
                            stuck_runs[bi] < 3,
                            "bot={bi} stuck {} windows at {:?} (beh={:?}, node={}, wp={:?})",
                            stuck_runs[bi], w.bipeds[bi].pos, w.ai[bi].behavior, w.ai[bi].nav_node, w.ai[bi].next_waypoint
                        );
                    } else {
                        stuck_runs[bi] = 0;
                    }
                    anchor[bi] = w.bipeds[bi].pos;
                }
            }
        }

        // 3. All 56 directed control-point pairs on Damnation route cleanly with zero 2s stalls.
        let pts = [
            ([10.85, -13.40, 6.75], "CovTop"),
            ([8.47, -7.40, 3.45],   "EastRamp"),
            ([8.47, 2.83, 3.45],    "EastWalk"),
            ([1.12, 7.45, 3.45],    "BridgeN"),
            ([-3.72, 12.59, 3.45],  "BlueUp"),
            ([-2.84, 12.51, 1.25],  "BlueLow"),
            ([-12.44, 9.61, -0.35], "HydroNW"),
            ([-6.57, -5.64, -0.15], "Basin"),
        ];
        for (si, &(start, slabel)) in pts.iter().enumerate() {
            for (gi, &(goal, glabel)) in pts.iter().enumerate() {
                if si == gi {
                    continue;
                }
                let mut w2 = World::new([0.0, 0.0, -50.0], 0.0);
                w2.script_vm.mission_id = pack_format::campaign::DAMNATION_MISSION_ID;
                w2.bipeds[0].active = false;
                w2.bipeds[1] = Biped::human(start, 0.0);
                w2.bipeds[1].team = 1;
                w2.ai[1].enabled = true;
                w2.ai[1].nav_node = -1;
                let mut stuck_t = 0u32;
                let mut prev = start;
                let mut tp_cd = 0u32;
                for t in 0..450 {
                    tp_cd = tp_cd.saturating_sub(1);
                    let mut n = w2.ai[1].nav_node;
                    let wp = ai::compute_nav_waypoint_full(w2.bipeds[1].pos, goal, nav_nodes, &w2.machines, tps, &mut n, col_ov);
                    w2.ai[1].nav_node = n;
                    let dx = wp[0] - w2.bipeds[1].pos[0];
                    let dy = wp[1] - w2.bipeds[1].pos[1];
                    let d = (dx * dx + dy * dy).sqrt().max(1e-4);
                    let gd = ((goal[0] - w2.bipeds[1].pos[0]).powi(2)
                        + (goal[1] - w2.bipeds[1].pos[1]).powi(2)
                        + (goal[2] - w2.bipeds[1].pos[2]).powi(2))
                    .sqrt();
                    if gd < 1.5 {
                        break;
                    }
                    let mut b = w2.bipeds[1];
                    b.vel[0] = dx / d * 2.0;
                    b.vel[1] = dy / d * 2.0;
                    b.vel[2] -= 0.08;
                    let next = [b.pos[0] + b.vel[0] / 30.0, b.pos[1] + b.vel[1] / 30.0, b.pos[2] + b.vel[2] / 30.0];
                    let (res, _) = crate::collision::sweep_and_resolve_biped_world(b.pos, next, b.vel, 0.24, 0.70, 4, col_ov);
                    b.pos = res.pos;
                    b.vel = res.vel;
                    b.on_ground = res.on_ground;
                    b.on_ladder = res.on_ladder;
                    if b.on_ladder {
                        b.vel[2] = 2.0;
                    }
                    if tp_cd == 0 {
                        for tp in tps {
                            if !tp.active {
                                continue;
                            }
                            let td2 = (b.pos[0] - tp.from_pos[0]).powi(2)
                                + (b.pos[1] - tp.from_pos[1]).powi(2)
                                + (b.pos[2] - tp.from_pos[2]).powi(2);
                            if td2 < 0.85 * 0.85 {
                                b.pos = tp.to_pos;
                                w2.ai[1].nav_node = -1;
                                tp_cd = 45;
                                break;
                            }
                        }
                    }
                    w2.bipeds[1] = b;
                    if t % 30 == 29 {
                        let md = ((b.pos[0] - prev[0]).powi(2)
                            + (b.pos[1] - prev[1]).powi(2)
                            + (b.pos[2] - prev[2]).powi(2))
                        .sqrt();
                        if md < 0.45 {
                            stuck_t += 1;
                            assert!(
                                stuck_t < 2,
                                "route {slabel}->{glabel} stuck {stuck_t}s at {:?} (n={n}, wp={wp:?})",
                                b.pos
                            );
                        } else {
                            stuck_t = 0;
                        }
                        prev = b.pos;
                    }
                }
            }
        }
    }

    #[test]
    fn wave2b_slayer_variants_loadouts_shields_and_pickup_rules() {
        use pack_format::campaign::MpVariant;
        use pack_format::prop_pack::{EQIP_SUB_FRAG_GRENADE, EQIP_SUB_HEALTH_PACK, EQIP_SUB_OVERSHIELD};

        for variant in MpVariant::ALL {
            let mut w = World::new([0.0, 0.0, 0.0], 0.0);
            w.script_vm.mission_id = pack_format::campaign::BATTLE_CREEK_MISSION_ID;
            w.mp_config.variant = variant;
            w.mp_config.team1_bots = 2;
            w.mp_config.team2_bots = 2;
            // Seed synthetic weapon, grenade, overshield, and health pickups before spawning
            w.pickups[0] = props::SimPickup { active: true, is_weapon: true, subtype: 6, bsp_mask: 1, ..props::SimPickup::EMPTY };
            w.pickups[1] = props::SimPickup { active: true, is_weapon: false, subtype: EQIP_SUB_FRAG_GRENADE, bsp_mask: 1, ..props::SimPickup::EMPTY };
            w.pickups[2] = props::SimPickup { active: true, is_weapon: false, subtype: EQIP_SUB_OVERSHIELD, bsp_mask: 1, ..props::SimPickup::EMPTY };
            w.pickups[3] = props::SimPickup { active: true, is_weapon: false, subtype: EQIP_SUB_HEALTH_PACK, bsp_mask: 1, ..props::SimPickup::EMPTY };

            let spawned = w.spawn_battlecreek_bots();
            assert_eq!(spawned, 4);

            let p = w.player();
            match variant {
                MpVariant::Classic => {
                    assert_eq!(p.weapons[0].kind, WeaponKind::AssaultRifle);
                    assert_eq!(p.weapons[1].kind, WeaponKind::Pistol);
                    assert!(p.max_shield >= 75.0 && p.shield >= 75.0);
                    assert!(w.pickups[0].active && w.pickups[1].active && w.pickups[2].active && w.pickups[3].active);
                }
                MpVariant::ShottySnipers => {
                    assert_eq!(p.weapons[0].kind, WeaponKind::SniperRifle);
                    assert_eq!(p.weapons[1].kind, WeaponKind::Shotgun);
                    assert!(!w.pickups[0].active, "weapon pickups stripped");
                    assert!(w.pickups[1].active && w.pickups[2].active && w.pickups[3].active);
                }
                MpVariant::Rockets => {
                    assert_eq!(p.weapons[0].kind, WeaponKind::RocketLauncher);
                    assert_eq!(p.weapons[1].kind, WeaponKind::Pistol);
                    assert!(!w.pickups[0].active);
                }
                MpVariant::PistolsOnly => {
                    assert_eq!(p.weapons[0].kind, WeaponKind::Pistol);
                    assert_eq!(p.weapons[1].kind, WeaponKind::Pistol);
                    assert!(!w.pickups[0].active);
                }
                MpVariant::Swat => {
                    assert_eq!(p.weapons[0].kind, WeaponKind::Pistol);
                    assert_eq!(p.max_shield, 0.0);
                    assert_eq!(p.shield, 0.0);
                    assert_eq!(p.grenades, 0);
                    assert_eq!(p.plasma_grenades, 0);
                    assert!(!w.pickups[0].active && !w.pickups[1].active && !w.pickups[2].active);
                    assert!(w.pickups[3].active, "health pack stays active in SWAT");
                    // Verify SWAT shield stays 0 after 60 ticks and bots also have 0 shield & pistol
                    for bi in 1..=4 {
                        assert_eq!(w.bipeds[bi].max_shield, 0.0);
                        assert_eq!(w.bipeds[bi].shield, 0.0);
                        assert_eq!(w.ai[bi].weapon_kind, 1);
                    }
                    // Verify 1-shot M6D Pistol headshot instant kill in SWAT!
                    w.bipeds[0].pos = [0.0, 0.0, 0.0];
                    w.bipeds[0].yaw = 0.0;
                    w.bipeds[0].pitch = 0.0;
                    w.bipeds[1].pos = [3.0, 0.0, 0.0];
                    w.bipeds[1].team = 1;
                    let col = CollisionWorld::from_flat(&[]);
                    w.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
                    assert!(w.bipeds[1].health <= 0.0, "SWAT Pistol headshot must 1-shot kill!");
                    assert_eq!(w.bipeds[0].shield, 0.0, "SWAT shield must never regenerate");
                }
            }
        }
    }

    #[test]
    fn wave3_ctf_and_koth_full_lifecycle_and_wire_roundtrip() {
        use pack_format::campaign::{MpMode, BLOOD_GULCH_MISSION_ID};
        use halo_net::play::objective::{FLAG_AT_BASE, FLAG_CARRIED, FLAG_DROPPED, HILL_CONTESTED, HILL_NEUTRAL};

        // --- 1. Capture the Flag on Blood Gulch ---
        let mut w = World::new([0.0; 3], 0.0);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        w.mp_config.mode = MpMode::CaptureTheFlag;
        w.mp_config.score_limit = 3;
        w.mp_config.team1_bots = 1;
        w.mp_config.team2_bots = 1;
        let _ = w.spawn_bloodgulch_bots();
        let bases = objective::ctf_flag_bases(BLOOD_GULCH_MISSION_ID);
        assert_eq!(w.mp_objective.flags[0].state, FLAG_AT_BASE);
        assert_eq!(w.mp_objective.flags[1].state, FLAG_AT_BASE);

        // Player (team 0 = Red) moves onto Blue flag base -> picks up Blue flag!
        w.bipeds[0].pos = bases[1];
        w.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        assert_eq!(w.mp_objective.flags[1].state, FLAG_CARRIED);
        assert_eq!(w.mp_objective.flags[1].carrier, 0);
        assert_eq!(w.mp_objective.is_carrying_flag(0), Some(1));

        // Carrying flag uses authentic retail Xbox Halo CE flag melee (`weapons\flag\melee.jpt!`):
        // 40f FP anim, 30-tick cooldown, 6-tick keyframe hit delay, 80.0 dmg front (2-hit kill), 1-hit backsmack!
        let blue_bot = (1..MAX_BIPEDS).find(|&i| w.bipeds[i].active && w.bipeds[i].team == 1).unwrap();
        w.bipeds[0].pos = [50.0, -100.0, 0.0];
        w.bipeds[0].yaw = 0.0;
        w.bipeds[0].pitch = 0.0;
        w.bipeds[blue_bot].pos = [50.9, -100.0, 0.0];
        w.bipeds[blue_bot].yaw = core::f32::consts::PI; // facing attacker (front melee!)
        w.bipeds[blue_bot].shield = 75.0;
        w.bipeds[blue_bot].health = 75.0;
        let _ = w.player_melee(0, w.bipeds[0].eye_pos(), [1.0, 0.0, 0.0], CollisionWorld::from_flat(&[]));
        assert_eq!(w.bipeds[0].melee_cooldown, FLAG_MELEE_COOLDOWN_TICKS);
        assert_eq!(w.bipeds[0].melee_hit_delay, FLAG_MELEE_HIT_DELAY_TICKS);
        for _ in 0..FLAG_MELEE_HIT_DELAY_TICKS {
            let _ = w.tick_pending_flag_melee(0, CollisionWorld::from_flat(&[]));
        }
        assert_eq!(w.bipeds[blue_bot].shield, 0.0, "1st front Halo CE flag melee must strip all 75 shield");
        assert!((w.bipeds[blue_bot].health - 70.0).abs() < 0.1, "1st front Halo CE flag melee must leave 70 HP (80 dmg), got {}", w.bipeds[blue_bot].health);
        // 2nd front hit kills (2-hit front kill, matching retail Halo CE `weapons\flag\melee.jpt!`)
        w.bipeds[0].melee_cooldown = 0;
        w.bipeds[blue_bot].pos = [50.9, -100.0, 0.0];
        let _ = w.player_melee(0, w.bipeds[0].eye_pos(), [1.0, 0.0, 0.0], CollisionWorld::from_flat(&[]));
        for _ in 0..FLAG_MELEE_HIT_DELAY_TICKS {
            let _ = w.tick_pending_flag_melee(0, CollisionWorld::from_flat(&[]));
        }
        assert!(w.bipeds[blue_bot].health <= 0.0, "2nd front Halo CE flag melee must kill full-shielded Spartan!");

        // Manual drop -> FLAG_DROPPED, then friendly Blue bot touch -> instant return to base!
        assert!(w.drop_carried_flag(0, None));
        assert_eq!(w.mp_objective.flags[1].state, FLAG_DROPPED);
        w.bipeds[blue_bot].health = 75.0;
        w.bipeds[blue_bot].pos = w.mp_objective.flags[1].pos;
        w.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        assert_eq!(w.mp_objective.flags[1].state, FLAG_AT_BASE, "Friendly touch must return dropped flag immediately");

        // Capture 3 times -> Red wins CTF!
        w.bipeds[blue_bot].pos = [10.0, 10.0, 0.0];
        for cap in 1..=3u16 {
            w.bipeds[0].pos = bases[1];
            w.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
            assert_eq!(w.mp_objective.flags[1].state, FLAG_CARRIED);
            w.bipeds[0].pos = bases[0];
            w.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
            assert_eq!(w.mp_objective.ctf_scores[0], cap);
            assert_eq!(w.mp_objective.flags[1].state, FLAG_AT_BASE);
        }
        assert_eq!(w.mp_winner, 0, "Red team must win CTF at 3 captures");

        // Wire round-trip to client replica
        let wire = w.mp_objective.to_wire(MpMode::CaptureTheFlag, 4);
        let mut client = World::new([0.0; 3], 0.0);
        client.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        client.mp_config.mode = MpMode::CaptureTheFlag;
        client.mp_config.score_limit = 3;
        client.apply_wire_objective(false, wire);
        assert_eq!(client.mp_objective.ctf_scores, [3, 0]);
        assert_eq!(client.mp_winner, 0);

        // --- 2. Classic King of the Hill (STATIONARY, 120s default win) on Blood Gulch ---
        let mut k = World::new([0.0; 3], 0.0);
        k.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        k.mp_config.mode = MpMode::KingOfTheHill;
        k.mp_config.score_limit = MpMode::KingOfTheHill.default_score_limit();
        assert_eq!(k.mp_config.score_limit, 120, "Classic FFA King of the Hill must default to 120s win");
        k.mp_config.team1_bots = 1;
        k.mp_config.team2_bots = 0;
        let _ = k.spawn_bloodgulch_bots();
        let h0 = k.mp_objective.active_hill(BLOOD_GULCH_MISSION_ID).nav_target;
        assert_eq!(k.mp_objective.hill_owner, HILL_NEUTRAL);
        assert_eq!(k.mp_objective.hill_move_ticks, 0, "Classic King has no hill-move countdown");

        // Sole player stands in hill for 90 ticks (3 seconds) -> +3 hill seconds
        k.bipeds[0].pos = h0;
        k.bipeds[1].pos = [0.0, 0.0, 0.0];
        for _ in 0..90 {
            k.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        }
        assert_eq!(k.mp_objective.hill_owner, 0);
        assert_eq!(k.mp_objective.hill_seconds[0], 3);

        // Enemy enters same hill -> CONTESTED, scoring pauses!
        k.bipeds[1].pos = h0;
        for _ in 0..60 {
            k.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        }
        assert_eq!(k.mp_objective.hill_owner, HILL_CONTESTED);
        assert_eq!(k.mp_objective.hill_seconds[0], 3, "Contested hill must pause scoring");

        // Classic King MUST remain stationary on Hill 0 even past 60s (1800+ ticks)!
        for _ in 0..1900 {
            k.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        }
        assert_eq!(k.mp_objective.hill_index, 0, "Classic King hill must stay stationary on Hill 0");
        assert_eq!(k.mp_objective.hill_move_ticks, 0);
        assert_ne!(k.mp_objective.banner, crate::objective::OBJ_BANNER_HILL_MOVED);

        // Reaching 120s wins Classic FFA King of the Hill!
        k.bipeds[1].pos = [0.0, 0.0, 0.0];
        k.mp_objective.hill_seconds[0] = 119;
        k.mp_objective.hill_sub_ticks[0] = 29;
        k.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        assert_eq!(k.mp_objective.hill_seconds[0], 120);
        assert_eq!(k.mp_winner, 0, "Reaching 120s must win Classic FFA King of the Hill");

        // --- 3. Crazy King (MOVING every 60s, 120s default win) on Blood Gulch ---
        let mut ck = World::new([0.0; 3], 0.0);
        ck.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        ck.mp_config.mode = MpMode::CrazyKing;
        ck.mp_config.score_limit = MpMode::CrazyKing.default_score_limit();
        assert_eq!(ck.mp_config.score_limit, 120, "Crazy King FFA must default to 120s win");
        ck.mp_config.team1_bots = 1;
        ck.mp_config.team2_bots = 0;
        let _ = ck.spawn_bloodgulch_bots();
        assert_eq!(ck.mp_objective.hill_move_ticks, crate::objective::KOTH_HILL_MOVE_TICKS);
        ck.mp_objective.hill_move_ticks = 1;
        ck.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        assert_eq!(ck.mp_objective.hill_index, 1, "Crazy King must rotate cleanly to next retail zone");
        assert_eq!(ck.mp_objective.hill_move_ticks, crate::objective::KOTH_HILL_MOVE_TICKS);
        assert_eq!(ck.mp_objective.banner, crate::objective::OBJ_BANNER_HILL_MOVED);

        // Wire sync round-trip for Crazy King preserves hill_index, move_secs, and triggers client HILL MOVED!
        let ck_wire = ck.mp_objective.to_wire(MpMode::CrazyKing, 4);
        let mut ck_cli = World::new([0.0; 3], 0.0);
        ck_cli.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        ck_cli.mp_config.mode = MpMode::CrazyKing;
        ck_cli.mp_config.score_limit = 120;
        ck_cli.init_mp_objective();
        ck_cli.apply_wire_objective(false, ck_wire);
        assert_eq!(ck_cli.mp_objective.hill_index, 1);
        assert_eq!(ck_cli.mp_objective.banner, crate::objective::OBJ_BANNER_HILL_MOVED);
        assert_eq!(ck_cli.mp_objective.hill_move_ticks, 60 * 30);
    }

    #[test]
    fn koth_and_ctf_ai_bots_play_objectives_offline_and_online() {
        use crate::objective::{BotObjectiveRole, koth_hills};
        use halo_net::play::objective::{FLAG_CARRIED, FLAG_DROPPED};
        use pack_format::campaign::{
            MpMode, BLOOD_GULCH_MISSION_ID, HANG_EM_HIGH_MISSION_ID,
        };

        // 1. Capture the Flag AI role split & priorities
        let mut ctf = World::new([0.0; 3], 0.0);
        ctf.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        ctf.mp_config.mode = MpMode::CaptureTheFlag;
        ctf.mp_config.team1_bots = 2;
        ctf.mp_config.team2_bots = 2;
        let _ = ctf.spawn_bloodgulch_bots();
        // Force distinct known teams on bipeds 1 (Red attacker), 2 (Red defender), 3 (Blue enemy)
        ctf.bipeds[1].team = 0;
        ctf.bipeds[2].team = 0;
        ctf.bipeds[3].team = 1;
        ctf.bipeds[1].pos = [65.0, -115.0, 0.2];
        ctf.bipeds[2].pos = [85.0, -145.0, 0.2];
        ctf.bipeds[3].pos = [72.0, -125.0, 0.2];

        // 1a. Red attacker (biped 1) pushes enemy Blue flag when both flags at base
        let p_att = ctf.mp_objective_bot_plan(1);
        assert_eq!(p_att.role, BotObjectiveRole::CtfAttackFlag);
        assert_eq!(p_att.goal, ctf.mp_objective.flags[1].base_pos);
        assert!(p_att.commit_to_goal);

        // 1b. Red flag dropped -> Red defender (biped 2) immediately rushes to touch-return it!
        ctf.mp_objective.flags[0].state = FLAG_DROPPED;
        ctf.mp_objective.flags[0].pos = [82.0, -140.0, 0.2];
        let p_ret = ctf.mp_objective_bot_plan(2);
        assert_eq!(p_ret.role, BotObjectiveRole::CtfReturnDropped);
        assert_eq!(p_ret.goal, [82.0, -140.0, 0.2]);
        assert!(p_ret.commit_to_goal);

        // 1c. Blue enemy (biped 3) picks up Red flag -> Red defender intercepts carrier as priority enemy!
        ctf.mp_objective.flags[0].state = FLAG_CARRIED;
        ctf.mp_objective.flags[0].carrier = 3;
        let p_int = ctf.mp_objective_bot_plan(2);
        assert_eq!(p_int.role, BotObjectiveRole::CtfInterceptCarrier);
        assert_eq!(p_int.priority_enemy, Some(3));
        assert!(p_int.commit_to_goal);

        // 1d. Red attacker (biped 1) carries Blue flag -> sprints home (`CtfCarryHome`)!
        ctf.mp_objective.flags[1].state = FLAG_CARRIED;
        ctf.mp_objective.flags[1].carrier = 1;
        let p_car = ctf.mp_objective_bot_plan(1);
        assert_eq!(p_car.role, BotObjectiveRole::CtfCarryHome);
        assert_eq!(p_car.goal, ctf.mp_objective.flags[0].base_pos);
        assert!(p_car.commit_to_goal);

        // 2. King of the Hill AI push, hold, hill-holder focus-fire, and rotation
        let mut koth = World::new([0.0; 3], 0.0);
        koth.script_vm.mission_id = HANG_EM_HIGH_MISSION_ID;
        koth.mp_config.mode = MpMode::KingOfTheHill;
        koth.mp_config.team1_bots = 2;
        koth.mp_config.team2_bots = 0;
        let _ = koth.spawn_hangemhigh_bots();
        let hill0 = koth_hills(HANG_EM_HIGH_MISSION_ID)[0];
        let hill1 = koth_hills(HANG_EM_HIGH_MISSION_ID)[1];
        // Bot 1 outside hill, Player 0 inside hill -> Bot 1 pushes hill & prioritizes Player 0!
        koth.bipeds[0].pos = hill0.nav_target;
        koth.bipeds[1].pos = [20.0, 10.0, -7.95];
        let p_push = koth.mp_objective_bot_plan(1);
        assert_eq!(p_push.role, BotObjectiveRole::KothPushHill);
        assert_eq!(p_push.goal, hill0.nav_target);
        assert_eq!(p_push.priority_enemy, Some(0));
        assert!(p_push.commit_to_goal);

        // Bot 1 enters hill -> switches to `KothHoldHill` anchored inside the hill!
        koth.bipeds[1].pos = hill0.nav_target;
        let p_hold = koth.mp_objective_bot_plan(1);
        assert_eq!(p_hold.role, BotObjectiveRole::KothHoldHill);
        assert!(!p_hold.commit_to_goal);

        // Hill rotates to Hill[1] -> Bot 1 immediately switches to `KothPushHill` targeting Hill[1]!
        koth.mp_objective.hill_index = 1;
        let p_rot = koth.mp_objective_bot_plan(1);
        assert_eq!(p_rot.role, BotObjectiveRole::KothPushHill);
        assert_eq!(p_rot.goal, hill1.nav_target);

        // 3. Live multi-tick simulation verification:
        //    (a) CTF defender bot walks onto a dropped friendly flag and touch-returns it even with an enemy in sight!
        //    (b) KotH bot walks into active hill and stays inside scoring seconds!
        let mut live_ctf = World::new([0.0; 3], 0.0);
        live_ctf.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        live_ctf.mp_config.mode = MpMode::CaptureTheFlag;
        live_ctf.mp_config.team1_bots = 1;
        live_ctf.mp_config.team2_bots = 1;
        let _ = live_ctf.spawn_bloodgulch_bots();
        live_ctf.bipeds[0].pos = [120.0, -180.0, 4.0]; // Player out of the way
        live_ctf.bipeds[1].team = 0; // Red defender (idx=2 or 1 — use idx 2 so (idx&1)==0 is defender)
        live_ctf.bipeds[2].team = 0;
        live_ctf.bipeds[2].active = true;
        live_ctf.bipeds[2].health = 75.0;
        live_ctf.bipeds[2].pos = [67.0, -116.0, 0.2];
        live_ctf.ai[2].enabled = true;
        live_ctf.ai[2].actor_kind = crate::ai::ACTOR_SPARTAN_BOT;
        live_ctf.mp_objective.flags[0].state = FLAG_DROPPED;
        live_ctf.mp_objective.flags[0].pos = [67.0, -120.0, 0.2];
        live_ctf.mp_objective.flags[0].reset_ticks = 600;
        let empty_col = CollisionWorld::EMPTY;
        for _ in 0..90 {
            let v = crate::ai::AiViewParams::from_player(&live_ctf);
            live_ctf.step_ai(empty_col, &[], &[], v, false);
            for bi in 1..4 {
                if live_ctf.bipeds[bi].active {
                    live_ctf.bipeds[bi].pos[0] += live_ctf.bipeds[bi].vel[0] * (1.0 / 30.0);
                    live_ctf.bipeds[bi].pos[1] += live_ctf.bipeds[bi].vel[1] * (1.0 / 30.0);
                }
            }
            live_ctf.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
            if live_ctf.mp_objective.flags[0].state == halo_net::play::objective::FLAG_AT_BASE {
                break;
            }
        }
        assert_eq!(
            live_ctf.mp_objective.flags[0].state,
            halo_net::play::objective::FLAG_AT_BASE,
            "CTF defender bot must walk onto dropped friendly flag and instantly touch-return it!"
        );

        let mut live_koth = World::new([0.0; 3], 0.0);
        live_koth.script_vm.mission_id = HANG_EM_HIGH_MISSION_ID;
        live_koth.mp_config.mode = MpMode::KingOfTheHill;
        live_koth.mp_config.team1_bots = 1;
        live_koth.mp_config.team2_bots = 0;
        let _ = live_koth.spawn_hangemhigh_bots();
        live_koth.bipeds[0].pos = [5.0, 5.0, -6.4]; // Player far away
        live_koth.bipeds[1].pos = [hill0.nav_target[0] - 4.0, hill0.nav_target[1], hill0.nav_target[2]];
        for _ in 0..120 {
            let v = crate::ai::AiViewParams::from_player(&live_koth);
            live_koth.step_ai(empty_col, &[], &[], v, false);
            live_koth.bipeds[1].pos[0] += live_koth.bipeds[1].vel[0] * (1.0 / 30.0);
            live_koth.bipeds[1].pos[1] += live_koth.bipeds[1].vel[1] * (1.0 / 30.0);
            live_koth.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        }
        assert!(
            live_koth.mp_objective.hill_seconds[1] >= 1,
            "KotH bot must converge onto active hill and stay inside scoring seconds (got {}s, pos={:?})",
            live_koth.mp_objective.hill_seconds[1],
            live_koth.bipeds[1].pos
        );
    }

    #[test]
    fn all_six_mp_maps_koth_hills_are_valid_convex_and_reachable_on_bsp() {
        use crate::objective::koth_hills;
        use pack_format::campaign::{
            BATTLE_CREEK_MISSION_ID, BLOOD_GULCH_MISSION_ID, CHILL_OUT_MISSION_ID,
            DAMNATION_MISSION_ID, HANG_EM_HIGH_MISSION_ID, WIZARD_MISSION_ID,
        };
        let maps: [(u8, &str); 6] = [
            (BLOOD_GULCH_MISSION_ID, "bloodgulch"),
            (BATTLE_CREEK_MISSION_ID, "beavercreek"),
            (HANG_EM_HIGH_MISSION_ID, "hangemhigh"),
            (CHILL_OUT_MISSION_ID, "chillout"),
            (WIZARD_MISSION_ID, "wizard"),
            (DAMNATION_MISSION_ID, "damnation"),
        ];
        // Pure geometry checks (always run, even without retail packs on CI!)
        for (mid, name) in maps {
            let hills = koth_hills(mid);
            assert!(hills.len() >= 4, "{name} must have >= 4 retail KotH hills");
            for (hi, h) in hills.iter().enumerate() {
                assert!(h.pts.len() >= 4, "{name} hill {hi} must have >= 4 polygon verts");
                assert!(
                    h.contains_point(h.nav_target),
                    "{name} hill {hi} nav_target {:?} must lie inside hill polygon!",
                    h.nav_target
                );
                // Verify strict CCW convex winding on every edge
                for i in 0..h.pts.len() {
                    let a = h.pts[i];
                    let b = h.pts[(i + 1) % h.pts.len()];
                    let c = h.pts[(i + 2) % h.pts.len()];
                    let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
                    assert!(
                        cross >= -1e-3,
                        "{name} hill {hi} edge {i} must be convex CCW (cross={cross})"
                    );
                }
            }
        }

        // Pack-backed BSP collision + navmesh floor support check when HALO_TEST_PACKS is available
        extern crate std;
        let Ok(packs_root) = std::env::var("HALO_TEST_PACKS") else {
            return;
        };
        let mut checked_maps = 0usize;
        for (mid, name) in maps {
            let bsp_path = std::path::Path::new(&packs_root).join(name).join("bsp0.hpak");
            if !bsp_path.exists() {
                continue;
            }
            checked_maps += 1;
            let bytes = std::fs::read(&bsp_path).expect("read mp bsp0.hpak");
            let hdr = pack_format::parse_header(&bytes).expect("parse mp pack header");
            let (chdr, cells, tris) = pack_format::pack_collision(&bytes, hdr).expect("mp collision");
            let col = CollisionWorld::from_pack(chdr, cells, tris);
            let (_, nav_nodes, _) = pack_format::pack_pathfinding(&bytes, hdr).expect("mp navmesh");
            assert!(!nav_nodes.is_empty(), "{name} must have navmesh nodes");
            for (hi, h) in koth_hills(mid).iter().enumerate() {
                // 1. Solid walkable floor directly under `nav_target` (never an open drop-pit or air gap!)
                let hit = collision::raycast_world(
                    [h.nav_target[0], h.nav_target[1], h.nav_target[2] + 0.75],
                    [0.0, 0.0, -1.0],
                    1.60,
                    col,
                );
                assert!(
                    hit.is_some(),
                    "{name} hill {hi} nav_target {:?} has NO solid floor underneath!",
                    h.nav_target
                );
                // 2. Navmesh node exists right at `nav_target` inside the hill!
                let has_nav = nav_nodes.iter().any(|n| {
                    let dx = n.centroid[0] - h.nav_target[0];
                    let dy = n.centroid[1] - h.nav_target[1];
                    let dz = (n.centroid[2] - h.nav_target[2]).abs();
                    dx * dx + dy * dy <= 0.65 * 0.65 && dz <= 0.45
                });
                assert!(
                    has_nav,
                    "{name} hill {hi} nav_target {:?} is missing a cooked navmesh node!",
                    h.nav_target
                );
            }
        }
        assert_eq!(checked_maps, 6, "Expected all 6 cooked MP bsp0.hpak files under HALO_TEST_PACKS");
    }

    #[test]
    fn wave4_banshee_and_scorpion_physics_and_arena_sync() {
        use crate::collision::CollisionWorld;
        use crate::controls::ControlValues;
        use crate::vehicle::{SeatRole, VehicleKind};
        use pack_format::campaign::BLOOD_GULCH_MISSION_ID;

        let empty_col = CollisionWorld::EMPTY;
        let mut w = World::new([95.0, -172.0, 1.0], 1.61);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        w.spawn_bloodgulch_mp_vehicles();

        // 1. All 8 Blood Gulch vehicles spawn cleanly (2 Warthogs, 2 Ghosts, 2 Scorpions, 2 Banshees)
        assert_eq!(w.vehicles.iter().filter(|v| v.active && v.kind == VehicleKind::Warthog).count(), 2);
        assert_eq!(w.vehicles.iter().filter(|v| v.active && v.kind == VehicleKind::Ghost).count(), 2);
        assert_eq!(w.vehicles.iter().filter(|v| v.active && v.kind == VehicleKind::Scorpion).count(), 2);
        assert_eq!(w.vehicles.iter().filter(|v| v.active && v.kind == VehicleKind::Banshee).count(), 2);
        // Unmanned Ghosts must hover on ground and NEVER self-raycast into outer space!
        for _ in 0..60 {
            w.step_vehicles(ControlValues::default(), empty_col);
        }
        for v in &w.vehicles {
            if v.active && v.kind == VehicleKind::Ghost {
                assert!(v.pos[2] < 2.5, "Unmanned Ghost must not levitate (z={:.2})", v.pos[2]);
            }
        }

        // 2. Scorpion Tank: enter, tread drive, independent turret slew, 90mm cannon + coaxial MG, 3 seats!
        let scorp_i = w.vehicles.iter().position(|v| v.active && v.kind == VehicleKind::Scorpion).unwrap();
        assert_eq!(w.vehicles[scorp_i].max_seats(), 3);
        w.bipeds[0].pos = w.vehicles[scorp_i].pos;
        assert!(w.enter_nearest_vehicle(0), "Player must board Scorpion");
        assert_eq!(w.biped_vehicle(0), Some((scorp_i, SeatRole::Driver)));
        let start_pos = w.vehicles[scorp_i].pos;
        let start_turret = w.vehicles[scorp_i].turret_yaw;
        w.bipeds[0].yaw = start_turret + 0.90; // Aim turret right independently of hull
        w.bipeds[0].pitch = 0.25;
        let mut cv = ControlValues::default();
        cv.move_forward = 1.0;
        cv.fire = true;          // [R]: 90mm main tank shell
        cv.throw_grenade = true; // [L]: coaxial 7.62mm MG
        // Retail 20-ton Scorpion: `accel = 0.002 wu/tick^2` (heavy), so allow ~1 s to build speed.
        for _ in 0..30 {
            w.step_vehicles(cv, empty_col);
        }
        let moved = ((w.vehicles[scorp_i].pos[0] - start_pos[0]).powi(2)
            + (w.vehicles[scorp_i].pos[1] - start_pos[1]).powi(2))
            .sqrt();
        assert!(moved > 0.35, "Scorpion must drive forward on treads (moved={:.2})", moved);
        assert!(
            (w.vehicles[scorp_i].turret_yaw - start_turret).abs() > 0.35,
            "Scorpion turret must slew independently toward look yaw"
        );
        assert!(w.vehicles[scorp_i].turret_pitch > 0.12, "Scorpion cannon must elevate");
        assert!(
            w.projectiles.iter().any(|p| p.active && p.kind == ProjectileKind::Rocket),
            "Scorpion [R] must fire 90mm explosive shell"
        );
        assert!(
            w.projectiles.iter().any(|p| p.active && p.kind == ProjectileKind::Bullet),
            "Scorpion [L] must fire coaxial machine gun"
        );
        // Seat cycling inside Scorpion moves between Driver -> Left Tread -> Right Tread
        assert!(w.cycle_vehicle_seat(0));
        assert_eq!(w.biped_vehicle(0), Some((scorp_i, SeatRole::Gunner)));
        assert!(w.exit_vehicle(0));

        // 3. Banshee: enter, 3D climb + boost + twin plasma + Fuel Rod secondary + ceiling clamp!
        let ban_i = w.vehicles.iter().position(|v| v.active && v.kind == VehicleKind::Banshee).unwrap();
        w.bipeds[0].pos = w.vehicles[ban_i].pos;
        assert!(w.enter_nearest_vehicle(0), "Player must board Banshee");
        w.bipeds[0].pitch = 0.55; // Pitch nose upward to climb!
        let ban_z0 = w.vehicles[ban_i].pos[2];
        let mut bcv = ControlValues::default();
        bcv.move_forward = 1.0;
        bcv.jump = true;          // Boost surge
        bcv.fire = true;          // [R] Twin plasma cannons
        bcv.throw_grenade = true; // [L] Fuel Rod Mortar
        // Blam! Banshee spools up at `accel = 0.008 wu/tick^2`; `jump` is no Halo-2 boost surge any more.
        for _ in 0..50 {
            w.step_vehicles(bcv, empty_col);
        }
        assert!(
            w.vehicles[ban_i].pos[2] > ban_z0 + 1.5,
            "Banshee must climb in 3D when pitched up (z0={:.2} -> z={:.2})",
            ban_z0,
            w.vehicles[ban_i].pos[2]
        );
        assert!(
            w.projectiles.iter().any(|p| p.active && p.kind == ProjectileKind::PlasmaBolt),
            "Banshee [R] must fire twin plasma cannons"
        );
        assert!(
            w.projectiles.iter().any(|p| p.active && p.kind == ProjectileKind::FuelRod),
            "Banshee [L] must fire secondary Fuel Rod Cannon"
        );
        // Ceiling clamp keeps Banshee inside canyon skybox
        w.vehicles[ban_i].pos[2] = 23.4;
        for _ in 0..10 {
            w.step_vehicles(bcv, empty_col);
        }
        assert!(w.vehicles[ban_i].pos[2] <= 23.51, "Banshee altitude must obey skybox ceiling clamp");

        // 4. Full 8-vehicle ArenaSnapshot wire sync round-trip (Warthogs, Ghosts, Scorpions, Banshees)
        let snap = w.snapshot_arena_vehicles();
        assert!(snap.valid());
        assert_eq!(snap.0.iter().flatten().count(), 8);
        let mut client = World::new([0.0; 3], 0.0);
        client.restore_arena_vehicles(&snap);
        assert_eq!(client.vehicles[scorp_i].kind, VehicleKind::Scorpion);
        assert_eq!(client.vehicles[ban_i].kind, VehicleKind::Banshee);
        assert!((client.vehicles[scorp_i].turret_yaw - w.vehicles[scorp_i].turret_yaw).abs() < 0.05);
        assert!((client.vehicles[ban_i].pitch - w.vehicles[ban_i].pitch).abs() < 0.05);
    }

    #[test]
    fn pre_beta_all_six_mp_maps_ai_pathfinding_zero_wall_clip_and_finite_ammo() {
        extern crate std;
        let Ok(packs) = std::env::var("HALO_TEST_PACKS") else {
            return;
        };
        let maps: [(&str, u8); 6] = [
            ("bloodgulch", 10),
            ("beavercreek", 11),
            ("hangemhigh", 12),
            ("chillout", 13),
            ("wizard", 14),
            ("damnation", 15),
        ];
        for (code, mid) in maps {
            let bsp = std::fs::read(std::format!("{packs}/{code}/bsp0.hpak")).unwrap();
            let props = std::fs::read(std::format!("{packs}/{code}/props.hpak")).unwrap();
            let hdr = pack_format::validate_bsp(&bsp).unwrap();
            let (ch, cells, tris) = pack_format::pack_collision(&bsp, hdr).unwrap();
            let col = CollisionWorld::from_pack(ch, cells, tris).with_props(&props, 1);
            let (_, nav_nodes, _) = pack_format::pack_pathfinding(&bsp, hdr).expect("cooked navmesh");
            assert!(nav_nodes.len() >= 100, "{code} must have a cooked navmesh");

            let mut w = World::new(ch.spawn_pos, ch.spawn_facing);
            w.script_vm.mission_id = mid;
            w.mp_config.mode = pack_format::campaign::MpMode::TeamSlayer;
            w.mp_config.variant = pack_format::campaign::MpVariant::Classic;
            w.mp_config.team1_bots = 2;
            w.mp_config.team2_bots = 3;
            w.mp_config.score_limit = 50;
            let (_m, _p) = w.load_props_pack(&props, false);
            match mid {
                10 => { w.spawn_bloodgulch_bots(); }
                11 => { w.spawn_battlecreek_bots(); }
                12 => { w.spawn_hangemhigh_bots(); }
                13 => { w.spawn_chillout_bots(); }
                14 => { w.spawn_wizard_bots(); }
                15 => { w.spawn_damnation_bots(); }
                _ => unreachable!(),
            }
            // Give bot #1 a Rocket Launcher with 2 shells & 0 reserve to verify finite ammo + sidearm swap!
            let rocket_bot = (1..MAX_BIPEDS)
                .find(|&bi| w.bipeds[bi].active && w.ai[bi].enabled)
                .expect("map must spawn active MP bots");
            w.bipeds[rocket_bot].weapons[0] = WeaponSlot {
                kind: WeaponKind::RocketLauncher,
                mag_ammo: 2,
                reserve_ammo: 0,
            };
            w.bipeds[rocket_bot].weapons[1] = WeaponSlot {
                kind: WeaponKind::AssaultRifle,
                mag_ammo: 60,
                reserve_ammo: 300,
            };
            w.bipeds[rocket_bot].active_weapon = 0;
            w.ai[rocket_bot].weapon_kind = 5;

            let mut start_pos = [[0.0f32; 3]; MAX_BIPEDS];
            let mut max_disp = [0.0f32; MAX_BIPEDS];
            for bi in 0..MAX_BIPEDS {
                start_pos[bi] = w.bipeds[bi].pos;
            }
            let mut rockets_fired_by_bot = 0u32;
            let mut seen_rockets = 0usize;
            let view = ai::AiViewParams::from_player(&w);

            for _ in 0..450 {
                w.tick_controls_world(ControlValues::default(), col);
                w.step_ai(col, nav_nodes, &[], view, false);
                w.step_multiplayer_slayer_with_col(Some(col));
                let cur_rockets = w
                    .projectiles
                    .iter()
                    .filter(|p| p.active && p.kind == ProjectileKind::Rocket && p.owner_biped as usize == rocket_bot)
                    .count();
                if cur_rockets > seen_rockets {
                    rockets_fired_by_bot += (cur_rockets - seen_rockets) as u32;
                }
                seen_rockets = cur_rockets;
                for bi in 1..MAX_BIPEDS {
                    if w.bipeds[bi].active && w.bipeds[bi].health > 0.0 {
                        let dx = w.bipeds[bi].pos[0] - start_pos[bi][0];
                        let dy = w.bipeds[bi].pos[1] - start_pos[bi][1];
                        let d = sqrtf_approx(dx * dx + dy * dy);
                        if d > max_disp[bi] {
                            max_disp[bi] = d;
                        }
                    }
                }
            }
            assert_eq!(
                w.wall_crossings, 0,
                "{code}: AI bot pathfinding MUST have wall_crossings == 0 (got {})",
                w.wall_crossings
            );
            let moving_bots = (1..MAX_BIPEDS)
                .filter(|&bi| w.bipeds[bi].active && max_disp[bi] > 2.0)
                .count();
            assert!(
                moving_bots >= 4,
                "{code}: at least 4/5 bots must actively roam >2.0 wu without stalling (moving={moving_bots})"
            );
            assert!(
                rockets_fired_by_bot <= 2,
                "{code}: Rocket bot with 2 shells + 0 reserve must NEVER fire >2 rockets (fired={rockets_fired_by_bot})"
            );
        }
    }

    #[test]
    fn all_cooked_sound_banks_fit_psp_audio_bank_cap() {
        extern crate std;
        let Some(root) = std::env::var_os("HALO_TEST_PACKS") else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let maps = ["beavercreek", "bloodgulch", "hangemhigh", "chillout", "wizard", "damnation"];
        for code in maps {
            let p = root.join(code).join("sounds.hbnk");
            if !p.exists() {
                continue;
            }
            let data = std::fs::read(&p).expect("read sounds.hbnk");
            assert!(
                data.len() <= pack_format::SOUND_BANK_MAX_BYTES,
                "{code}/sounds.hbnk ({} B) exceeds PSP SOUND_BANK_MAX_BYTES ({} B)!",
                data.len(),
                pack_format::SOUND_BANK_MAX_BYTES
            );
            let (_hdr, entries) = pack_format::parse_sound_bank(&data)
                .expect("valid HBNK sound bank");
            assert!(
                entries.len() >= 60,
                "{code}/sounds.hbnk must contain all MP weapon/announcer/SFX entries (got {})",
                entries.len()
            );
            assert!(
                entries.iter().any(|e| e.sound_id == pack_format::SoundId::AssaultRifleFire as u16),
                "{code}/sounds.hbnk must include AssaultRifleFire"
            );
            assert!(
                entries.iter().any(|e| e.sound_id == pack_format::SoundId::FlagMelee as u16),
                "{code}/sounds.hbnk must include authentic retail FlagMelee audio"
            );
            assert!(
                entries.iter().any(|e| e.sound_id == pack_format::SoundId::FlagReady as u16),
                "{code}/sounds.hbnk must include authentic retail FlagReady audio"
            );
        }
    }

    #[test]
    fn halo_ce_flag_melee_exact_retail_parity() {
        use pack_format::campaign::{MpMode, BLOOD_GULCH_MISSION_ID};
        use pack_format::SoundId;

        let mut w = World::new([0.0; 3], 0.0);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        w.mp_config.mode = MpMode::CaptureTheFlag;
        w.mp_config.score_limit = 3;
        w.mp_config.team1_bots = 0;
        w.mp_config.team2_bots = 1;
        let _ = w.spawn_bloodgulch_bots();
        let bases = objective::ctf_flag_bases(BLOOD_GULCH_MISSION_ID);
        let col = CollisionWorld::from_flat(&[]);

        // Hold Plasma Pistol (33f gun melee) to verify flag melee NEVER inherits the hidden gun's duration!
        w.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::PlasmaPistol, mag_ammo: 100, reserve_ammo: 0 };
        w.bipeds[0].active_weapon = 0;
        w.bipeds[0].grenades = 2;

        // 1. Pick up enemy flag -> exact retail 21-frame Ready clip + FlagReady audio!
        w.audio_queue.clear_tick();
        w.bipeds[0].pos = bases[1];
        w.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        assert_eq!(w.mp_objective.is_carrying_flag(0), Some(1));
        assert_eq!(w.fp_weapon.state, fp_weapon::FpAnimState::Ready);
        assert_eq!(w.fp_weapon.state_duration, 21, "weapons\\flag\\fp\\fp.antr Ready must be 21f");
        assert!(w.fp_weapon.carrying_flag);
        assert!(
            w.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::FlagReady),
            "Picking up CTF flag must play retail FlagReady audio"
        );

        // 2. Grenade throwing MUST be blocked while carrying flag (`_weapon_prevents_grenade_throwing_bit`)!
        let enemy = (1..MAX_BIPEDS).find(|&i| w.bipeds[i].active && w.bipeds[i].team == 1).unwrap();
        w.bipeds[0].pos = [50.0, -100.0, 0.0];
        w.bipeds[0].yaw = 0.0;
        w.bipeds[0].pitch = 0.0;
        w.bipeds[enemy].pos = [50.95, -100.0, 0.0];
        w.bipeds[enemy].yaw = core::f32::consts::PI; // facing carrier (front)
        w.bipeds[enemy].shield = 150.0; // Overshield!
        w.bipeds[enemy].health = 75.0;
        w.tick_controls_world(ControlValues { throw_grenade: true, ..ControlValues::default() }, col);
        assert_eq!(w.bipeds[0].grenades, 2, "Cannot throw grenades while carrying the CTF flag in Halo CE");

        // 3. Initiate Flag Melee -> exact 40f FP Melee clip, 30-tick cooldown, 6-tick hit delay, FlagMelee audio!
        w.audio_queue.clear_tick();
        w.bipeds[0].pos = [50.0, -100.0, 0.0];
        w.bipeds[enemy].pos = [50.95, -100.0, 0.0];
        w.bipeds[enemy].shield = 150.0; // Overshield (freshly set right before swing)
        w.bipeds[enemy].health = 75.0;
        let _ = w.player_melee(0, w.bipeds[0].eye_pos(), [1.0, 0.0, 0.0], col);
        assert_eq!(w.fp_weapon.state, fp_weapon::FpAnimState::Melee);
        assert_eq!(w.fp_weapon.state_duration, 40, "weapons\\flag\\fp\\fp.antr Melee must be 40f (not hidden gun's 33f!)");
        assert_eq!(w.bipeds[0].melee_cooldown, 30, "bipeds.c: 40 - (40 >> 2) = 30 ticks");
        assert_eq!(w.bipeds[0].melee_hit_delay, 6, "weapons\\flag\\fp\\fp.antr key_frame_index = 6");
        assert!(
            w.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::FlagMelee),
            "Frame 0 of flag swing must play FlagMelee sound"
        );
        // Zero damage before keyframe 6!
        for _ in 0..5 {
            assert!(!w.tick_pending_flag_melee(0, col));
            assert_eq!(w.bipeds[enemy].shield, 150.0, "Damage must not apply before keyframe 6!");
        }
        // Frame 6 connects: exact 80.0 damage (Overshield drops 150 -> 70, NOT insta-killed!)
        w.audio_queue.clear_tick();
        assert!(w.tick_pending_flag_melee(0, col));
        assert!((w.bipeds[enemy].shield - 70.0).abs() < 0.1, "Overshield must absorb exact 80.0 flag melee damage");
        assert_eq!(w.bipeds[enemy].health, 75.0, "Overshielded enemy must survive front flag melee!");
        assert_eq!(w.bipeds[enemy].vel[2], 0.0, "Halo CE flag melee must stay grounded (no sky-launch!)");
        assert!(
            w.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::MeleeImpact),
            "Contact at keyframe 6 must play armor impact thud"
        );

        // 4. Backsmack from behind with Flag -> 1-hit lethal kill (`_damage_side_effect_lethal_to_the_unsuspecting`)!
        w.bipeds[0].melee_cooldown = 0;
        w.bipeds[enemy].pos = [50.95, -100.0, 0.0];
        w.bipeds[enemy].yaw = 0.0; // facing AWAY from carrier!
        w.bipeds[enemy].shield = 75.0;
        w.bipeds[enemy].health = 75.0;
        let _ = w.player_melee(0, w.bipeds[0].eye_pos(), [1.0, 0.0, 0.0], col);
        for _ in 0..FLAG_MELEE_HIT_DELAY_TICKS {
            let _ = w.tick_pending_flag_melee(0, col);
        }
        assert!(w.bipeds[enemy].health <= 0.0, "Flag melee from behind must be a 1-hit backsmack kill!");
        assert_eq!(w.bipeds[0].last_kill_flags, halo_net::play::KILL_FLAG_BACKSMACK);
        assert_eq!(w.mp_kill_feed[0].cause, KILL_CAUSE_MELEE);

        // 5. Dropping the flag mid-swing cancels pending damage and readies the player's equipped weapon!
        w.bipeds[enemy].active = true;
        w.bipeds[enemy].health = 75.0;
        w.bipeds[enemy].shield = 75.0;
        w.bipeds[enemy].pos = [50.95, -100.0, 0.0];
        w.bipeds[0].melee_cooldown = 0;
        let _ = w.player_melee(0, w.bipeds[0].eye_pos(), [1.0, 0.0, 0.0], col);
        assert_eq!(w.bipeds[0].melee_hit_delay, 6);
        assert!(w.drop_carried_flag(0, None));
        assert_eq!(w.bipeds[0].melee_hit_delay, 0, "Dropping flag mid-swing must cancel pending hit!");
        assert!(!w.fp_weapon.carrying_flag);
        assert_eq!(w.fp_weapon.state, fp_weapon::FpAnimState::Ready, "Dropping flag must ready equipped weapon!");
        for _ in 0..6 {
            assert!(!w.tick_pending_flag_melee(0, col));
        }
        assert_eq!(w.bipeds[enemy].shield, 75.0, "Cancelled flag melee must deal zero damage");
    }

    #[test]
    fn retail_per_weapon_melee_cooldowns_hit_delays_and_fp_unlock_parity() {
        use fp_weapon::{FpAnimState, FpWeaponController};

        let table: [(WeaponKind, u16, u8, u8); 8] = [
            (WeaponKind::PlasmaPistol, 33, 25, 4),
            (WeaponKind::PlasmaRifle, 36, 27, 6),
            (WeaponKind::SniperRifle, 36, 27, 6),
            (WeaponKind::Shotgun, 36, 27, 4),
            (WeaponKind::AssaultRifle, 37, 28, 3),
            (WeaponKind::Pistol, 45, 34, 4),
            (WeaponKind::Needler, 48, 36, 6),
            (WeaponKind::RocketLauncher, 52, 39, 4),
        ];

        // 1. Verify exact retail Xbox `bloodgulch.map` `fp.antr` formula `frames - (frames >> 2)` + `key_frame_index`
        for &(wk, frames, exp_cd, exp_delay) in &table {
            let clip_frames = FpWeaponController::clip_duration(wk, FpAnimState::Melee);
            assert_eq!(clip_frames, frames, "{wk:?} fp.antr melee frames");
            let retail_cd = (frames - (frames >> 2)) as u8;
            assert_eq!(retail_cd, exp_cd);
            assert_eq!(weapon_melee_cooldown_ticks(wk), exp_cd, "{wk:?} cooldown");
            assert_eq!(weapon_melee_hit_delay_ticks(wk), exp_delay, "{wk:?} hit_delay");
            assert!(
                is_in_melee_hit_window(wk, false, exp_cd - exp_delay),
                "{wk:?} hit frame must be in melee hit window"
            );
        }
        // CTF Flag parity check too
        let flag_frames = FpWeaponController::flag_clip_duration(FpAnimState::Melee);
        assert_eq!(flag_frames, 40);
        assert_eq!(FLAG_MELEE_COOLDOWN_TICKS, (flag_frames - (flag_frames >> 2)) as u8);
        assert_eq!(FLAG_MELEE_HIT_DELAY_TICKS, 6);

        // 2. Every weapon must deal ZERO damage before its retail keyframe and connect ON its exact keyframe,
        //    block firing while `melee_cooldown > 0`, and unlock firing/next-melee at 75% (`melee_cooldown == 0`)!
        let col = CollisionWorld::from_flat(&[]);
        for &(wk, frames, exp_cd, exp_delay) in &table {
            let mut w = World::new([0.0, 0.0, 0.0], 0.0);
            w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
            w.mp_config.mode = pack_format::campaign::MpMode::SlayerFfa;
            w.fp_weapon.set_unarmed(false, wk);
            w.bipeds[0].active = true;
            w.bipeds[0].team = 0;
            w.bipeds[0].pos = [0.0, 0.0, 0.0];
            w.bipeds[0].yaw = 0.0;
            w.bipeds[0].pitch = 0.0;
            w.bipeds[0].active_weapon = 0;
            w.bipeds[0].weapons[0] = WeaponSlot { kind: wk, mag_ammo: 12, reserve_ammo: 48 };
            w.bipeds[0].fire_anim_ticks = 10; // simulate shoot-then-melee combo

            let enemy = 1usize;
            w.bipeds[enemy].active = true;
            w.bipeds[enemy].team = 1;
            w.bipeds[enemy].pos = [0.90, 0.0, 0.0];
            w.bipeds[enemy].yaw = core::f32::consts::PI; // front melee
            w.bipeds[enemy].shield = 75.0;
            w.bipeds[enemy].health = 75.0;

            let hit_now = w.player_melee(0, w.bipeds[0].eye_pos(), [1.0, 0.0, 0.0], col);
            assert!(!hit_now, "{wk:?} melee must not resolve on frame 0");
            assert_eq!(w.bipeds[0].melee_cooldown, exp_cd);
            assert_eq!(w.bipeds[0].melee_hit_delay, exp_delay);
            assert_eq!(w.bipeds[0].fire_anim_ticks, 0, "Melee must cancel active fire_anim_ticks");
            assert_eq!(w.fp_weapon.state, FpAnimState::Melee);
            assert_eq!(w.fp_weapon.state_duration, frames);

            // Step ticks 1..(exp_delay - 1): zero damage!
            for t in 1..exp_delay {
                w.bipeds[0].melee_cooldown = w.bipeds[0].melee_cooldown.saturating_sub(1);
                assert!(!w.tick_pending_melee(0, col), "{wk:?} must not hit on tick {t} < {exp_delay}");
                assert_eq!(w.bipeds[enemy].shield, 75.0, "{wk:?} shield untouched before keyframe {exp_delay}");
            }
            // Exact retail keyframe tick: connects!
            w.bipeds[0].melee_cooldown = w.bipeds[0].melee_cooldown.saturating_sub(1);
            assert!(w.tick_pending_melee(0, col), "{wk:?} must connect on exact keyframe {exp_delay}");
            assert_eq!(w.bipeds[enemy].shield, 0.0, "{wk:?} front melee must strip 75 shield");
            assert!(w.bipeds[enemy].health < 75.0, "{wk:?} front melee must deal bleedthrough HP damage");

            // While melee_cooldown > 0, firing is blocked; once melee_cooldown hits 0 (75% of fp.antr), firing unlocks!
            let ammo_before = w.bipeds[0].weapons[0].mag_ammo;
            w.bipeds[0].fire_cooldown = 0;
            w.bipeds[0].pos = [0.0, 0.0, 0.0];
            w.bipeds[enemy].pos = [10.0, 0.0, 0.0];
            w.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
            assert_eq!(w.bipeds[0].weapons[0].mag_ammo, ammo_before, "{wk:?} cannot fire during melee_cooldown");

            // Advance remaining cooldown ticks until melee_cooldown == 1 -> next tick decrements to 0 and unlocks fire!
            w.bipeds[0].melee_cooldown = 1;
            w.bipeds[0].fire_cooldown = 0;
            w.fp_weapon.state = FpAnimState::Melee;
            w.fp_weapon.state_ticks = exp_cd as u16;
            w.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
            assert_eq!(w.bipeds[0].melee_cooldown, 0);
            if wk != WeaponKind::PlasmaPistol {
                assert!(
                    w.bipeds[0].weapons[0].mag_ammo < ammo_before,
                    "{wk:?} must unlock firing immediately when melee_cooldown reaches 0"
                );
                assert_eq!(
                    w.fp_weapon.state,
                    FpAnimState::Firing,
                    "{wk:?} firing at 75% must cleanly interrupt FP melee recovery tail"
                );
            }
        }
    }

    #[test]
    fn all_four_mp_vehicles_take_damage_smoke_explode_kill_occupants_and_respawn() {
        use pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        use pack_format::SoundId;
        use vehicle::VehicleKind;

        // 1. Durable vehicle health & destructible flags (fits u8 * 2.0 <= 510 wire field cleanly!)
        assert_eq!(VehicleKind::Banshee.max_health(), 240.0);
        assert_eq!(VehicleKind::Ghost.max_health(), 340.0);
        assert_eq!(VehicleKind::Warthog.max_health(), 450.0);
        assert_eq!(VehicleKind::Scorpion.max_health(), 510.0);
        assert!(VehicleKind::Banshee.is_destructible());
        assert!(VehicleKind::Ghost.is_destructible());
        assert!(VehicleKind::Warthog.is_destructible());
        assert!(VehicleKind::Scorpion.is_destructible());
        assert!(!VehicleKind::Pelican.is_destructible());
        assert!(!VehicleKind::CovenantDropship.is_destructible());

        let col = CollisionWorld::from_flat(&[]);

        // 2. Small-arms hitscan (M6D Pistol) & Sniper Rifle damage vehicles and trigger damage smoke (<55% HP)
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        w.mp_config.mode = pack_format::campaign::MpMode::SlayerFfa;
        let vi_hog = w.spawn_vehicle(VehicleKind::Warthog, [8.0, 0.0, 0.0], 0.0).unwrap();
        assert_eq!(w.vehicles[vi_hog].health, 450.0);
        w.bipeds[0].pos = [0.0, 0.0, 0.0];
        w.bipeds[0].yaw = 0.0;
        w.bipeds[0].pitch = -0.04;
        w.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 60 };
        w.bipeds[0].active_weapon = 0;
        w.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
        assert!(
            w.vehicles[vi_hog].health < 450.0,
            "Hitscan Pistol fire must damage Warthog hull, got hp={}",
            w.vehicles[vi_hog].health
        );
        // Sniper ballistic bullet damages vehicle
        let hp_before_sniper = w.vehicles[vi_hog].health;
        w.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::SniperRifle, mag_ammo: 4, reserve_ammo: 24 };
        w.bipeds[0].fire_cooldown = 0;
        w.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col);
        for _ in 0..3 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert!(
            w.vehicles[vi_hog].health < hp_before_sniper - 10.0,
            "Sniper bullet must damage Warthog hull (before={}, after={})",
            hp_before_sniper,
            w.vehicles[vi_hog].health
        );
        // Smoke/sparks emit when hull < 55% HP
        w.vehicles[vi_hog].health = 100.0; // ~22% critical!
        w.particles = [Particle::EMPTY; MAX_PARTICLES];
        for _ in 0..6 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        assert!(
            w.particles.iter().any(|pt| pt.active),
            "Critically damaged vehicle (<28% HP) must emit smoke & fire sparks"
        );

        // 3. Direct Rockets: 1-shots Banshee (240 HP), 2-shots Ghost (340 HP) & Warthog (450 HP), killing occupants!
        for (kind, rockets_needed) in [
            (VehicleKind::Banshee, 1usize),
            (VehicleKind::Ghost, 2usize),
            (VehicleKind::Warthog, 2usize),
        ] {
            let mut rw = World::new([0.0, 0.0, 0.0], 0.0);
            rw.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
            rw.mp_config.mode = pack_format::campaign::MpMode::SlayerFfa;
            let vi = rw.spawn_vehicle(kind, [10.0, 0.0, 0.0], 0.0).unwrap();
            let occ = rw.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 1, 0, [10.0, 0.0, 0.0], 0.0, 0, 0).unwrap();
            rw.vehicles[vi].seats[0] = occ as i16;
            rw.bipeds[0].pos = [0.0, 0.0, 0.0];
            rw.bipeds[0].yaw = 0.0;
            rw.bipeds[0].pitch = 0.0;
            let mut saw_boom = false;
            for shot in 0..rockets_needed {
                let _ = rw.spawn_projectile(ProjectileKind::Rocket, 0, [6.0, 0.0, 0.45], [14.5, 0.0, 0.0], 60);
                for _ in 0..20 {
                    rw.tick_controls_world(ControlValues::default(), col);
                    if rw.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::FragExplode) {
                        saw_boom = true;
                    }
                }
                if shot + 1 < rockets_needed {
                    assert!(rw.vehicles[vi].active, "{:?} must survive {} direct Rocket(s)!", kind, shot + 1);
                }
            }
            assert!(!rw.vehicles[vi].active, "{:?} must be destroyed after {} direct Rocket(s)!", kind, rockets_needed);
            assert!(saw_boom, "{:?} destruction must emit explosion audio!", kind);
            assert!(
                rw.bipeds[occ].health <= 0.0,
                "Seated occupant in {:?} must die when the vehicle explodes!",
                kind
            );
            assert!(
                rw.bipeds[0].kills >= 1,
                "Attacker must be credited with killing {:?} occupant (kills={})",
                kind,
                rw.bipeds[0].kills
            );
            assert!(
                rw.vehicles[vi].respawn_ticks > 0,
                "Destroyed MP {:?} must arm respawn countdown (got {})",
                kind,
                rw.vehicles[vi].respawn_ticks
            );
        }

        // 4. Scorpion (510 HP, 0.48x explosive) survives 3 direct Rockets and explodes on the 4th,
        //    then respawns cleanly at spawn_pos with full 510 HP after 20s (600 ticks)!
        let mut sw = World::new([0.0, 0.0, 0.0], 0.0);
        sw.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        sw.mp_config.mode = pack_format::campaign::MpMode::SlayerFfa;
        let vi_tank = sw.spawn_vehicle(VehicleKind::Scorpion, [12.0, 0.0, 0.0], 0.0).unwrap();
        for shot in 0..3 {
            let _ = sw.spawn_projectile(ProjectileKind::Rocket, 0, [8.0, 0.0, 0.55], [14.5, 0.0, 0.0], 60);
            for _ in 0..20 {
                sw.tick_controls_world(ControlValues::default(), col);
            }
            assert!(sw.vehicles[vi_tank].active, "Scorpion (510 HP) must survive {} direct Rocket(s)!", shot + 1);
        }
        assert!(
            sw.vehicles[vi_tank].health > 5.0 && sw.vehicles[vi_tank].health < 100.0,
            "Scorpion after 3 direct Rockets should be critically damaged, got {}",
            sw.vehicles[vi_tank].health
        );
        let _ = sw.spawn_projectile(ProjectileKind::Rocket, 0, [8.0, 0.0, 0.55], [14.5, 0.0, 0.0], 60);
        for _ in 0..20 {
            sw.tick_controls_world(ControlValues::default(), col);
        }
        assert!(!sw.vehicles[vi_tank].active, "Scorpion must explode on the 4th direct Rocket!");
        assert!(sw.vehicles[vi_tank].respawn_ticks > 0);
        // Advance 610 ticks -> Scorpion respawns cleanly at original spawn_pos with full 510 HP!
        for _ in 0..610 {
            sw.tick_controls_world(ControlValues::default(), col);
        }
        assert!(sw.vehicles[vi_tank].active, "Destroyed MP Scorpion must respawn after 20s!");
        assert_eq!(sw.vehicles[vi_tank].health, 510.0);
        assert!((sw.vehicles[vi_tank].pos[0] - 12.0).abs() < 0.25);

        // 5. Plasma Grenade sticks to a moving Ghost, rides along with it, heavily damages it, and a 2nd destroys it!
        let mut pw = World::new([0.0, 0.0, 0.0], 0.0);
        pw.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        let vi_ghost = pw.spawn_vehicle(VehicleKind::Ghost, [6.0, 0.0, 0.36], 0.0).unwrap();
        let _ = pw.spawn_projectile(ProjectileKind::PlasmaGrenade, 0, [4.2, 0.0, 0.45], [8.0, 0.0, 0.3], 60);
        let mut stuck_to_ghost = false;
        for _ in 0..80 {
            if pw.vehicles[vi_ghost].active {
                pw.vehicles[vi_ghost].pos[1] += 0.04; // simulate moving vehicle
            }
            pw.tick_controls_world(ControlValues::default(), col);
            if pw.projectiles.iter().any(|pr| pr.active && pr.stuck_biped == -10 - (vi_ghost as i16)) {
                stuck_to_ghost = true;
            }
        }
        assert!(stuck_to_ghost, "Plasma Grenade must stick onto moving Ghost chassis!");
        assert!(pw.vehicles[vi_ghost].active && pw.vehicles[vi_ghost].health < 160.0, "1 stuck Plasma Grenade must heavily damage Ghost (340 HP), got {}", pw.vehicles[vi_ghost].health);
        let gp = pw.vehicles[vi_ghost].pos;
        let _ = pw.spawn_projectile(ProjectileKind::PlasmaGrenade, 0, [gp[0] - 1.2, gp[1], gp[2] + 0.15], [6.0, 0.0, 0.3], 60);
        for _ in 0..80 {
            pw.tick_controls_world(ControlValues::default(), col);
        }
        assert!(!pw.vehicles[vi_ghost].active, "2nd stuck Plasma Grenade must destroy Ghost (340 HP)!");

        // 6. Campaign Dropships stay indestructible; Online guest restore_arena_vehicles plays explosion FX on destroy!
        let mut cw = World::new([0.0, 0.0, 0.0], 0.0);
        let vi_pel = cw.spawn_vehicle(VehicleKind::Pelican, [10.0, 0.0, 2.0], 0.0).unwrap();
        assert!(!cw.damage_vehicle(vi_pel, 9999.0, 0, [10.0, 0.0, 2.0], true, col));
        assert!(cw.vehicles[vi_pel].active, "Scripted Pelican dropship must stay indestructible");

        let mut gw = World::new([0.0, 0.0, 0.0], 0.0);
        gw.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        let _ = gw.spawn_vehicle(VehicleKind::Warthog, [8.0, 0.0, 0.0], 0.0).unwrap();
        gw.audio_queue.clear_tick();
        gw.particles = [Particle::EMPTY; MAX_PARTICLES];
        gw.restore_arena_vehicles(&halo_net::play::vehicles::ArenaVehicles::default());
        assert!(!gw.vehicles[0].active);
        assert!(
            gw.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::FragExplode),
            "Online guest must hear vehicle explosion when authoritative snapshot destroys a vehicle!"
        );
        assert!(
            gw.particles.iter().any(|pt| pt.active),
            "Online guest must see fireball/smoke explosion particles when vehicle is destroyed!"
        );
    }

    #[test]
    fn ai_smart_anti_air_banshee_detection_and_distribution() {
        use crate::collision::CollisionWorld;
        use crate::controls::ControlValues;
        use crate::vehicle::VehicleKind;
        use pack_format::campaign::{Difficulty, MpMode, BLOOD_GULCH_MISSION_ID};

        let col = CollisionWorld::from_flat(&[]);
        let mut w = World::new([0.0, 0.0, 10.0], 0.0);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        w.mp_config.mode = MpMode::TeamSlayer;
        w.difficulty = Difficulty::Normal;
        w.bipeds[0].team = 0;

        // Player piloting a Banshee hovering 10 wu up in the sky (150 HP)
        let vi_ban = w.spawn_vehicle(VehicleKind::Banshee, [0.0, 0.0, 10.0], 0.0).unwrap();
        w.vehicles[vi_ban].seats[0] = 0;
        w.bipeds[0].pos = [0.0, 0.0, 10.0];

        // 5 enemy bots on the ground 24..28 wu away facing the Banshee: Sniper(4), Rocket(6), AR(0), Pistol(1), Shotgun(7)
        // Put Sniper & Rocket in open overwatch (`y = +5, +8`), and AR/Pistol/Shotgun brawling ground allies (`y = -4..-10`)!
        let specs: [(u8, [f32; 3]); 5] = [
            (4, [24.0, 5.0, 0.0]),
            (6, [25.0, 8.0, 0.0]),
            (0, [24.0, -4.0, 0.0]),
            (1, [25.0, -7.0, 0.0]),
            (7, [26.0, -10.0, 0.0]),
        ];
        let mut enemy_ids = [0usize; 5];
        for (k, &(wk, pos)) in specs.iter().enumerate() {
            let bi = w
                .spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 1, wk, pos, core::f32::consts::PI, 0, 0)
                .unwrap();
            enemy_ids[k] = bi;
        }
        // Plus 2 friendly ground allies actively engaging the CQB flank (`< 6 wu` from AR/Pistol/Shotgun)!
        for k in 0..2 {
            let _ = w
                .spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 0, 0, [20.5, -5.5 - (k as f32) * 3.5, 0.0], 0.0, 0, 0)
                .unwrap();
        }

        let mut max_aa_simultaneous = 0usize;
        let mut ever_targeted_banshee = false;
        let mut shotgun_locked_high_flyer = false;
        for _ in 0..90 {
            // Keep Banshee hovering smoothly in the sky above the arena
            w.vehicles[vi_ban].pos = [0.0, 0.0, 10.0];
            w.vehicles[vi_ban].vel = [0.0, 0.0, 0.0];
            let av = ai::AiViewParams::from_player(&w);
            w.tick_controls_world(ControlValues::default(), col);
            let _ = w.step_ai(col, &[], &[], av, false);
            let aa_now = enemy_ids
                .iter()
                .filter(|&&bi| w.bipeds[bi].active && w.bipeds[bi].health > 0.0 && w.ai[bi].target_idx == 0)
                .count();
            if aa_now > 0 {
                ever_targeted_banshee = true;
            }
            if aa_now > max_aa_simultaneous {
                max_aa_simultaneous = aa_now;
            }
            let sg_bi = enemy_ids[4];
            if w.bipeds[sg_bi].active && w.ai[sg_bi].target_idx == 0 {
                shotgun_locked_high_flyer = true;
            }
        }
        assert!(ever_targeted_banshee, "AI bots must detect and engage a player-piloted Banshee in the sky!");
        assert!(
            max_aa_simultaneous <= 3,
            "Smart squad AA cap must stop all 5 bots from dogpiling the sky Banshee (peak AA={})",
            max_aa_simultaneous
        );
        assert!(
            !shotgun_locked_high_flyer,
            "CQB Shotgun bot must ignore a distant high-altitude Banshee unless strafed!"
        );
        assert!(
            w.vehicles[vi_ban].health < 150.0,
            "Anti-air bots must actively shoot and damage the overhead Banshee (hp={})",
            w.vehicles[vi_ban].health
        );

        // Online `--bot-backfill` (`Duel::sample_bot_movement`) AA parity & capped squad distribution on real Blood Gulch BSP:
        extern crate std;
        if let Ok(packs_dir) = std::env::var("HALO_TEST_PACKS") {
            let bsp_p = std::path::Path::new(&packs_dir).join("bloodgulch/bsp0.hpak");
            let props_p = std::path::Path::new(&packs_dir).join("bloodgulch/props.hpak");
            if let (Ok(bsp_bytes), Ok(props_bytes)) = (std::fs::read(&bsp_p), std::fs::read(&props_p)) {
                let mut mw = World::new([68.0, -120.0, 12.0], 0.0);
                let rules = halo_net::lobby::Rules {
                    map: halo_net::lobby::Map::BloodGulch,
                    mode: MpMode::TeamSlayer,
                    variant: pack_format::campaign::MpVariant::Classic,
                    score_limit: 25,
                    bots: halo_net::lobby::Bots::Off,
                    friendly_fire: false,
                };
                // team_mask bit=1 => Blue team (seats 2..=5), bit=0 => Red team (seats 0..=1)
                let team_mask = 0b0011_1100u8;
                let mut duel = multiplayer::Duel::from_map_arena(
                    &mut mw,
                    rules,
                    6,
                    0,
                    team_mask,
                    &bsp_bytes,
                    &props_bytes,
                )
                .expect("Blood Gulch Duel arena init");
                for seat in 2..=5 {
                    duel.set_seat_bot(seat, true);
                }
                {
                    let wref = duel.world_mut();
                    // Seat 0 flies one of Blood Gulch's existing Banshees high over central canyon (`z = 11.0`)
                    let mban = wref
                        .vehicles
                        .iter()
                        .position(|v| v.active && v.kind == VehicleKind::Banshee)
                        .expect("Blood Gulch Duel must spawn Banshees");
                    wref.vehicles[mban].pos = [68.0, -120.0, 11.0];
                    wref.vehicles[mban].vel = [0.0, 0.0, 0.0];
                    wref.vehicles[mban].seats[0] = 0;
                    wref.bipeds[0].pos = [68.0, -120.0, 11.0];
                    // Seat 1 is a friendly Red Spartan on open central grass nearby (above terrain!)
                    wref.bipeds[1].pos = [68.0, -110.0, 2.2];
                    // Seats 2..=5 = 4 Blue bots on open central ridge (Sniper, Rocket, AR, Shotgun)
                    let bot_weaps = [
                        WeaponKind::SniperRifle,
                        WeaponKind::RocketLauncher,
                        WeaponKind::AssaultRifle,
                        WeaponKind::Shotgun,
                    ];
                    for (idx, wk) in bot_weaps.iter().enumerate() {
                        let seat = idx + 2;
                        wref.bipeds[seat].pos = [62.0 + (idx as f32) * 3.5, -96.0, 2.5];
                        wref.bipeds[seat].yaw = -core::f32::consts::FRAC_PI_2;
                        wref.bipeds[seat].pitch = 0.0;
                        wref.bipeds[seat].weapons[0] = WeaponSlot {
                            kind: *wk,
                            mag_ammo: 12,
                            reserve_ammo: 48,
                        };
                        wref.bipeds[seat].active_weapon = 0;
                    }
                }
                let mut aa_tracking_bots = 0usize;
                let mut ground_fighting_bots = 0usize;
                for seat in 2..=5 {
                    let mut cache = -1i16;
                    let inp = duel.sample_bot_movement(seat, &[], &mut cache, 10);
                    // AA-assigned bots slew pitch sharply UPWARD (`+80`) toward the overhead Banshee
                    if inp.pitch > 40 {
                        aa_tracking_bots += 1;
                    } else {
                        ground_fighting_bots += 1;
                    }
                }
                assert!(
                    (1..=2).contains(&aa_tracking_bots),
                    "Online bot-backfill must assign 1..=2 best-armed AA bots to aim up at sky Banshee (got aa={} ground={})",
                    aa_tracking_bots,
                    ground_fighting_bots
                );
                assert!(ground_fighting_bots >= 2, "Remaining online bots must keep fighting ground threats!");
            }
        }
    }

    #[test]
    fn koth_vehicle_holder_gets_focus_fired_and_destroyed_offline_and_online() {
        use crate::collision::CollisionWorld;
        use crate::controls::ControlValues;
        use crate::objective::koth_hills;
        use crate::vehicle::VehicleKind;
        use pack_format::campaign::{Difficulty, MpMode, BLOOD_GULCH_MISSION_ID};

        let hill = koth_hills(BLOOD_GULCH_MISSION_ID)[0];
        let hz = hill.nav_target[2];
        let floor = [
            PackCollisionTri {
                v0: [hill.center[0] - 40.0, hill.center[1] - 40.0, hz],
                v1: [hill.center[0] + 40.0, hill.center[1] - 40.0, hz],
                v2: [hill.center[0] + 40.0, hill.center[1] + 40.0, hz],
                normal: [0.0, 0.0, 1.0],
                flags: 0,
                _p1: 0.0,
                _p2: 0.0,
                d: -hz,
            },
            PackCollisionTri {
                v0: [hill.center[0] - 40.0, hill.center[1] - 40.0, hz],
                v1: [hill.center[0] + 40.0, hill.center[1] + 40.0, hz],
                v2: [hill.center[0] - 40.0, hill.center[1] + 40.0, hz],
                normal: [0.0, 0.0, 1.0],
                flags: 0,
                _p1: 0.0,
                _p2: 0.0,
                d: -hz,
            },
        ];
        let col = CollisionWorld::from_flat(&floor);

        // 1. Offline Local Practice KotH: 4 enemy bots vs stationary Warthog/Ghost/Scorpion/Banshee inside hill!
        for kind in [
            VehicleKind::Warthog,
            VehicleKind::Ghost,
            VehicleKind::Scorpion,
            VehicleKind::Banshee,
        ] {
            let mut w = World::new(hill.nav_target, 0.0);
            w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
            w.mp_config.mode = MpMode::KingOfTheHill;
            w.mp_objective.hill_index = 0;
            w.difficulty = Difficulty::Normal;
            w.bipeds[0].team = 0;

            let vz = if kind == VehicleKind::Banshee { hz + 0.85 } else { hz + 0.15 };
            let vpos = [hill.nav_target[0], hill.nav_target[1], vz];
            let vi = w.spawn_vehicle(kind, vpos, 0.0).unwrap();
            w.vehicles[vi].seats[0] = 0;
            w.bipeds[0].pos = vpos;
            assert!(
                hill.contains_point(w.bipeds[0].pos),
                "Test setup: {:?} occupant must sit inside active hill",
                kind
            );
            let start_hp = w.vehicles[vi].health;

            // Place 4 enemy bots 11..13 wu around the hill (including a Shotgun bot to verify Banshee CQB-skip lift!).
            let bot_specs: [(u8, [f32; 3]); 4] = [
                (0, [hill.nav_target[0] + 11.5, hill.nav_target[1] + 2.0, hz]),
                (1, [hill.nav_target[0] - 11.5, hill.nav_target[1] + 2.0, hz]),
                (2, [hill.nav_target[0] + 2.0, hill.nav_target[1] + 12.0, hz]),
                (7, [hill.nav_target[0] - 2.0, hill.nav_target[1] - 12.0, hz]),
            ];
            let mut bot_ids = [0usize; 4];
            for (k, &(wk, bpos)) in bot_specs.iter().enumerate() {
                let bi = w.spawn_ai_actor(ai::ACTOR_SPARTAN_BOT, 1, wk, bpos, 0.0, 0, 0).unwrap();
                w.bipeds[bi].grenades = 4;
                if wk == 0 {
                    w.bipeds[bi].weapons[0] = WeaponSlot { kind: WeaponKind::AssaultRifle, mag_ammo: 60, reserve_ammo: 240 };
                } else if wk == 1 {
                    w.bipeds[bi].weapons[0] = WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 96 };
                } else if wk == 2 {
                    w.bipeds[bi].weapons[0] = WeaponSlot { kind: WeaponKind::PlasmaRifle, mag_ammo: 100, reserve_ammo: 100 };
                }
                bot_ids[k] = bi;
            }

            let mut total_grenades = 0usize;
            let mut max_locked = 0usize;
            let mut destroyed_or_killed_tick: Option<u32> = None;
            for tick in 0..360u32 {
                if kind == VehicleKind::Banshee {
                    w.vehicles[vi].pos = vpos;
                    w.vehicles[vi].vel = [0.0; 3];
                }
                let av = ai::AiViewParams::from_player(&w);
                w.tick_controls_world(ControlValues::default(), col);
                let st = w.step_ai(col, &[], &[], av, false);
                total_grenades += st.grenades_thrown;
                let locked = bot_ids
                    .iter()
                    .filter(|&&bi| w.bipeds[bi].active && w.bipeds[bi].health > 0.0 && w.ai[bi].target_idx == 0)
                    .count();
                if locked > max_locked {
                    max_locked = locked;
                }
                if w.vehicles[vi].health <= 0.0 || !w.vehicles[vi].active || w.bipeds[0].health <= 0.0 {
                    destroyed_or_killed_tick = Some(tick);
                    break;
                }
            }
            assert!(
                total_grenades >= 2,
                "Offline KotH bots must aggressively grenade {:?} in hill (thrown={})",
                kind,
                total_grenades
            );
            assert!(
                max_locked >= 3,
                "Offline KotH bots must focus-fire {:?} in hill without AA/dogpile capping (max_locked={})",
                kind,
                max_locked
            );
            assert!(
                destroyed_or_killed_tick.is_some() || w.vehicles[vi].health < start_hp * 0.35,
                "Offline KotH bots must rapidly kill or heavily cripple {:?} in hill (hp={:.1}/{:.1}, grenades={}, killed_at={:?})",
                kind,
                w.vehicles[vi].health,
                start_hp,
                total_grenades,
                destroyed_or_killed_tick
            );
        }

        // 2. Online `--bot-backfill` (`Duel::sample_bot_movement`) KotH on real Blood Gulch BSP: verifies focus-fire,
        //    AA-cap lift, rocket swap, extended engagement range, and upward-compensated grenade throwing vs hill vehicle!
        extern crate std;
        if let Ok(packs_dir) = std::env::var("HALO_TEST_PACKS") {
            let bsp_p = std::path::Path::new(&packs_dir).join("bloodgulch/bsp0.hpak");
            let props_p = std::path::Path::new(&packs_dir).join("bloodgulch/props.hpak");
            if let (Ok(bsp_bytes), Ok(props_bytes)) = (std::fs::read(&bsp_p), std::fs::read(&props_p)) {
                let mut mw = World::new(hill.nav_target, 0.0);
                let rules = halo_net::lobby::Rules {
                    map: halo_net::lobby::Map::BloodGulch,
                    mode: MpMode::KingOfTheHill,
                    variant: pack_format::campaign::MpVariant::Classic,
                    score_limit: 120,
                    bots: halo_net::lobby::Bots::Off,
                    friendly_fire: false,
                };
                let mut duel = multiplayer::Duel::from_map_arena(
                    &mut mw,
                    rules,
                    6,
                    0,
                    0b0011_1100u8,
                    &bsp_bytes,
                    &props_bytes,
                )
                .expect("Blood Gulch KotH Duel arena init");
                for seat in 2..=5 {
                    duel.set_seat_bot(seat, true);
                }
                {
                    let wref = duel.world_mut();
                    wref.mp_objective.hill_index = 0;
                    // Seat 0 (Red): Banshee hovering low inside active center hill (z_mid = hz + 1.50 <= max_z + 1.05)!
                    let bpos = [hill.center[0], hill.center[1], hz + 1.15];
                    let mban = wref
                        .vehicles
                        .iter()
                        .position(|v| v.active && v.kind == VehicleKind::Banshee)
                        .expect("Blood Gulch Duel must spawn Banshees");
                    wref.vehicles[mban].pos = bpos;
                    wref.vehicles[mban].vel = [0.0; 3];
                    wref.vehicles[mban].seats[0] = 0;
                    wref.bipeds[0].pos = bpos;
                    wref.bipeds[0].health = 100.0;
                    wref.bipeds[0].team = 0;
                    // Seat 1 (Red): closer distraction on foot OUTSIDE the hill!
                    wref.bipeds[1].pos = [hill.center[0] + 6.0, hill.center[1] - 4.0, hz + 0.4];
                    wref.bipeds[1].health = 100.0;
                    wref.bipeds[1].team = 0;
                    // Seats 2..=5 (Blue/FFA bots): spaced around the open central canyon clearing around hill 0
                    let online_bot_spots: [[f32; 3]; 4] = [
                        [hill.center[0] + 7.5, hill.center[1] + 5.5, hz + 1.2],
                        [hill.center[0] - 7.5, hill.center[1] - 5.5, hz + 1.2],
                        [hill.center[0] - 7.5, hill.center[1] + 5.5, hz + 1.2],
                        [hill.center[0] + 7.5, hill.center[1] - 5.5, hz + 1.2],
                    ];
                    for (k, seat) in (2..=5usize).enumerate() {
                        let bpos_k = online_bot_spots[k];
                        let byaw_k = lib_atan2(hill.center[1] - bpos_k[1], hill.center[0] - bpos_k[0]);
                        wref.bipeds[seat].pos = bpos_k;
                        wref.bipeds[seat].health = 100.0;
                        wref.bipeds[seat].team = 1;
                        wref.bipeds[seat].yaw = byaw_k;
                        wref.bipeds[seat].pitch = 0.0;
                        wref.bipeds[seat].grenades = 2;
                        wref.bipeds[seat].grenade_cd = 0;
                        wref.bipeds[seat].weapons[0] = WeaponSlot { kind: WeaponKind::AssaultRifle, mag_ammo: 60, reserve_ammo: 240 };
                        wref.bipeds[seat].weapons[1] = if seat == 2 {
                            WeaponSlot { kind: WeaponKind::RocketLauncher, mag_ammo: 2, reserve_ammo: 4 }
                        } else {
                            WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 48 }
                        };
                        wref.bipeds[seat].active_weapon = 0;
                    }
                }
                // Seat 2 holding AR with Rocket secondary must swap to Rocket against the hill vehicle!
                let mut c2 = -1i16;
                let inp_swap = duel.sample_bot_movement(2, &[], &mut c2, 15);
                assert!(inp_swap.change_weapon, "Online bot must swap to Rocket Launcher vs vehicle controlling KotH hill");
                // Complete the weapon swap on seat 2 so the firing check sees the newly drawn Rocket Launcher.
                duel.world_mut().bipeds[2].active_weapon = 1;

                // All 4 bots must actively fire at the Banshee inside the hill (AA cap lifted!) and throw grenades!
                let mut grenade_thrown = false;
                let mut engaged_count = 0usize;
                for seat in 2..=5 {
                    let mut cache = -1i16;
                    let mut fired = false;
                    for t in 0..45u32 {
                        let gi = duel.sample_bot_movement(seat, &[], &mut cache, t);
                        if gi.fire {
                            fired = true;
                        }
                        if gi.throw_grenade {
                            grenade_thrown = true;
                            assert!(gi.pitch > 0, "Online anti-vehicle grenade must pitch upward for ballistic arc");
                        }
                    }
                    if fired {
                        engaged_count += 1;
                    }
                }
                assert!(
                    engaged_count >= 3,
                    "Online KotH bots must lift AA cap vs Banshee holding the active hill (engaged={}/4)",
                    engaged_count
                );
                assert!(grenade_thrown, "Online KotH bots must throw grenades against vehicle controlling the active hill");
            }
        }
    }

    #[test]
    fn ghost_retail_levitation_acceleration_boost_and_seat_parity() {
        use crate::collision::CollisionWorld;
        use crate::controls::ControlValues;
        use crate::vehicle::{SeatRole, VehicleKind};
        use pack_format::campaign::BLOOD_GULCH_MISSION_ID;

        let col = CollisionWorld::from_flat(&[]);
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        let gi = w.spawn_vehicle(VehicleKind::Ghost, [1.2, 0.0, 0.26], 0.0).unwrap();

        // 1. Parked Ghost settles low (~0.26 wu) with exact ground_z=0.0 tracked underneath
        for _ in 0..20 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        let parked_z = w.vehicles[gi].pos[2];
        assert!(
            parked_z >= 0.20 && parked_z <= 0.34,
            "Unoccupied Ghost should rest low near terrain (z={:.3})",
            parked_z
        );

        // 2. Boarding powers on antigravity -> Ghost visibly levitates up to ~0.58 wu above ground_z!
        assert!(w.enter_nearest_vehicle(0));
        assert_eq!(w.biped_vehicle(0), Some((gi, SeatRole::Driver)));
        for _ in 0..35 {
            w.tick_controls_world(ControlValues::default(), col);
        }
        let hover_z = w.vehicles[gi].pos[2];
        let hover_clearance = hover_z - w.vehicles[gi].ground_z;
        assert!(
            hover_clearance >= 0.50 && hover_clearance <= 0.70,
            "Piloted Ghost must levitate visibly at retail ~0.58 wu above ground_z (clearance={:.3})",
            hover_clearance
        );
        // Rider sits inside the exact retail `driver` saddle marker (`[-0.075, 0.0, 0.114]` local)
        let seat_local = w.vehicles[gi].world_to_local(w.bipeds[0].pos);
        assert!(
            (seat_local[0] - (-0.075)).abs() < 0.05 && (seat_local[2] - 0.114).abs() < 0.05,
            "Ghost pilot must sit at exact retail `driver` marker (-0.075,0,0.114), got {:?}",
            seat_local
        );

        // 3. Brisk CE Ghost top speed (~7.44 wu/s) reached smoothly under 8.55 wu/s^2 acceleration;
        //    no Halo-2 boost exists.
        let mut cv = ControlValues::default();
        cv.move_forward = 1.0;
        for _ in 0..35 {
            w.tick_controls_world(cv, col);
        }
        let normal_spd = w.vehicles[gi].speed_wu();
        assert!(normal_spd >= 6.8 && normal_spd <= 7.7, "Ghost must cruise at crisp CE ~7.44 wu/s (got {:.2})", normal_spd);
        assert!(w.vehicles[gi].engine_rpm >= 0.80 && w.vehicles[gi].drive_speed >= 0.75);

        // 4. Retail CE has NO Halo-2 boost surge: grenade does nothing to speed (boost_cooldown stays 0).
        //    `[JUMP]` / `[CROUCH]` instead raise the nose (wheelie) at ~0.80x top speed.
        cv.throw_grenade = true;
        for _ in 0..20 {
            w.tick_controls_world(cv, col);
        }
        assert_eq!(w.vehicles[gi].boost_cooldown, 0, "retail Ghost has no boost");
        assert!(w.vehicles[gi].speed_wu() <= 7.7, "no boost surge (spd={:.2})", w.vehicles[gi].speed_wu());
        cv.throw_grenade = false;
        cv.jump = true;
        for _ in 0..30 {
            w.tick_controls_world(cv, col);
        }
        let wheelie_spd = w.vehicles[gi].speed_wu();
        assert!(
            wheelie_spd < normal_spd * 0.92 && w.vehicles[gi].pitch > 0.08 && w.vehicles[gi].boost_cooldown == 0,
            "CE wheelie caps speed ~0.80x and pitches the nose up (spd={:.2}, pitch={:.3})",
            wheelie_spd,
            w.vehicles[gi].pitch
        );
    }

    #[test]
    fn ctf_ai_supports_flag_carrier_instead_of_tailgating() {
        use crate::ai::{AiViewParams, ACTOR_SPARTAN_BOT};
        use crate::collision::CollisionWorld;
        use crate::objective::BotObjectiveRole;
        use halo_net::play::objective::FLAG_CARRIED;
        use pack_format::campaign::{MpMode, BLOOD_GULCH_MISSION_ID};

        // 1. Setup 4v4 Red vs Blue CTF on Blood Gulch: Player 0 (Red human) carries the Blue flag
        //    at mid canyon `[68, -120, 0.2]` heading toward Red home base `[95.8, -159.4]`.
        let mut w = World::new([68.0, -120.0, 0.2], -0.95);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        w.mp_config.mode = MpMode::CaptureTheFlag;
        w.mp_config.team1_bots = 3;
        w.mp_config.team2_bots = 3;
        let _ = w.spawn_bloodgulch_bots();
        w.bipeds[0].team = 0;
        w.bipeds[0].pos = [68.0, -120.0, 0.2];
        w.mp_objective.flags[1].state = FLAG_CARRIED;
        w.mp_objective.flags[1].carrier = 0;
        let red_home = w.mp_objective.flags[0].base_pos;
        let hdx = red_home[0] - w.bipeds[0].pos[0];
        let hdy = red_home[1] - w.bipeds[0].pos[1];
        let hdist = crate::sqrtf_approx(hdx * hdx + hdy * hdy).max(0.01);
        let (hnx, hny) = (hdx / hdist, hdy / hdist);

        // Configure 3 Red ally bots (bipeds 1, 2, 3) and 3 Blue enemy bots (bipeds 4, 5, 6) cleanly
        for bi in 1..=6 {
            w.bipeds[bi].active = true;
            w.bipeds[bi].health = 75.0;
            w.bipeds[bi].shield = 75.0;
            w.bipeds[bi].max_shield = 75.0;
            w.bipeds[bi].team = if bi <= 3 { 0 } else { 1 };
            w.ai[bi].enabled = true;
            w.ai[bi].actor_kind = ACTOR_SPARTAN_BOT;
            w.ai[bi].weapon_kind = 0; // AR
            w.bipeds[bi].weapons[0] = WeaponSlot {
                kind: WeaponKind::AssaultRifle,
                mag_ammo: 60,
                reserve_ammo: 240,
            };
            w.bipeds[bi].active_weapon = 0;
        }
        for bi in 7..MAX_BIPEDS {
            w.bipeds[bi].active = false;
            w.ai[bi].enabled = false;
        }

        // Red allies:
        // - biped 1: near Red home base (Home Base Sweeper)
        // - biped 2: behind/beside carrier (Rearguard Pursuer Interceptor)
        // - biped 3: slightly ahead of carrier (Vanguard Pointman)
        w.bipeds[1].pos = [red_home[0] - hnx * 8.0, red_home[1] - hny * 8.0, 0.2];
        w.bipeds[2].pos = [68.0 - hnx * 4.0, -120.0 - hny * 4.0, 0.2];
        w.bipeds[3].pos = [68.0 + hnx * 5.0, -120.0 + hny * 5.0, 0.2];

        // Blue enemies:
        // - biped 4: camping right outside Red base (`home_threat`)
        // - biped 5: chasing right behind Red player 0 & actively targeting player 0 (`pursuer_threat`)
        // - biped 6: blocking the capture lane 14 wu ahead of player 0 (`vanguard_threat`)
        w.bipeds[4].pos = [red_home[0] - hnx * 5.0, red_home[1] - hny * 5.0, 0.2];
        w.bipeds[5].pos = [68.0 - hnx * 10.0, -120.0 - hny * 10.0, 0.2];
        w.ai[5].target_idx = 0;
        w.bipeds[6].pos = [68.0 + hnx * 14.0, -120.0 + hny * 14.0, 0.2];

        // 1a. Verify 3-way squad role split (Home Base Sweeper, Rearguard Interceptor, Vanguard Pointman)
        let p_home = w.mp_objective_bot_plan(1);
        let p_rear = w.mp_objective_bot_plan(2);
        let p_van = w.mp_objective_bot_plan(3);
        assert_eq!(p_home.role, BotObjectiveRole::CtfDefendHome);
        assert_eq!(
            p_home.priority_enemy,
            Some(4),
            "Home Base Sweeper must target the enemy camping Red base (got {:?})",
            p_home
        );
        assert_eq!(p_rear.role, BotObjectiveRole::CtfEscortCarrier);
        assert_eq!(
            p_rear.priority_enemy,
            Some(5),
            "Rearguard ally must intercept the pursuer chasing the carrier (got {:?})",
            p_rear
        );
        assert_eq!(p_van.role, BotObjectiveRole::CtfEscortCarrier);
        assert_eq!(
            p_van.priority_enemy,
            Some(6),
            "Vanguard Pointman must push ahead to clear the lane blocker (got {:?})",
            p_van
        );

        // 1b. Live 90-tick combat check: Red ally bots actively shoot & damage the pursuer and blocker
        //     instead of passively jogging after Player 0!
        let init_hp_rear = w.bipeds[5].shield + w.bipeds[5].health;
        let init_hp_van = w.bipeds[6].shield + w.bipeds[6].health;
        let empty_col = CollisionWorld::EMPTY;
        for _ in 0..90 {
            let v = AiViewParams::from_player(&w);
            w.step_ai(empty_col, &[], &[], v, false);
            w.tick_controls_world(crate::controls::ControlValues::default(), empty_col);
        }
        let dmg_rear = init_hp_rear - (w.bipeds[5].shield + w.bipeds[5].health);
        let dmg_van = init_hp_van - (w.bipeds[6].shield + w.bipeds[6].health);
        assert!(
            dmg_rear > 5.0 || dmg_van > 5.0,
            "CTF support bots must actively fire on and damage carrier threats (dmg_pursuer={:.1}, dmg_blocker={:.1})",
            dmg_rear,
            dmg_van
        );

        // 2. Clear-lane check: with all enemies eliminated, primary escort scouts AHEAD toward home base
        //    (NEVER trailing behind Player 0!) while Home Guard holds forward base screen (`CtfDefendHome`).
        for ei in 4..=6 {
            w.bipeds[ei].active = false;
            w.bipeds[ei].health = 0.0;
        }
        for ai_idx in 1..=3 {
            w.bipeds[ai_idx].active = true;
            w.bipeds[ai_idx].health = 75.0;
            w.bipeds[ai_idx].shield = 75.0;
        }
        w.bipeds[0].pos = [68.0, -120.0, 0.2];
        w.bipeds[1].pos = [red_home[0] - hnx * 8.0, red_home[1] - hny * 8.0, 0.2];
        w.bipeds[2].pos = [68.0 - hnx * 3.0, -120.0 - hny * 3.0, 0.2];
        w.bipeds[3].pos = [68.0 + hnx * 4.0, -120.0 + hny * 4.0, 0.2];
        let p_home_clr = w.mp_objective_bot_plan(1);
        let p_van_clr = w.mp_objective_bot_plan(3);
        assert_eq!(p_home_clr.role, BotObjectiveRole::CtfDefendHome);
        assert_eq!(p_van_clr.role, BotObjectiveRole::CtfEscortCarrier);
        let van_ahead = (p_van_clr.goal[0] - w.bipeds[0].pos[0]) * hnx
            + (p_van_clr.goal[1] - w.bipeds[0].pos[1]) * hny;
        assert!(
            van_ahead >= 4.0,
            "Clear-lane vanguard escort must scout AHEAD of the flag carrier toward home base (proj_ahead={:.2}, goal={:?})",
            van_ahead,
            p_van_clr.goal
        );

        // 3. Online `--bot-backfill` (`Duel::sample_bot_movement`) parity on real Blood Gulch BSP:
        //    Human seat 0 (Red) carries Blue flag; Red bot seat 1 must actively aim & fire at Blue pursuer seat 3!
        extern crate std;
        if let Ok(packs_dir) = std::env::var("HALO_TEST_PACKS") {
            let bsp_p = std::path::Path::new(&packs_dir).join("bloodgulch/bsp0.hpak");
            let props_p = std::path::Path::new(&packs_dir).join("bloodgulch/props.hpak");
            if let (Ok(bsp_bytes), Ok(props_bytes)) = (std::fs::read(&bsp_p), std::fs::read(&props_p)) {
                let mut mw = World::new([68.0, -120.0, 2.2], 0.0);
                let rules = halo_net::lobby::Rules {
                    map: halo_net::lobby::Map::BloodGulch,
                    mode: MpMode::CaptureTheFlag,
                    variant: pack_format::campaign::MpVariant::Classic,
                    score_limit: 3,
                    bots: halo_net::lobby::Bots::Off,
                    friendly_fire: false,
                };
                // Seats 0,1 = Red (team 0); Seats 2,3 = Blue (team 1)
                let team_mask = 0b0000_1100u8;
                let mut duel = multiplayer::Duel::from_map_arena(
                    &mut mw,
                    rules,
                    4,
                    0,
                    team_mask,
                    &bsp_bytes,
                    &props_bytes,
                )
                .expect("Blood Gulch CTF Duel init");
                duel.set_seat_bot(1, true);
                duel.set_seat_bot(2, true);
                duel.set_seat_bot(3, true);
                {
                    let wref = duel.world_mut();
                    wref.bipeds[0].pos = [68.0, -120.0, 2.2];
                    wref.bipeds[1].pos = [65.0, -114.0, 2.2]; // Red escort bot nearby
                    wref.bipeds[1].yaw = core::f32::consts::FRAC_PI_2;
                    wref.bipeds[2].pos = [40.0, -78.0, 2.2]; // Far Blue bot at Blue base
                    wref.bipeds[3].pos = [65.0, -106.0, 2.2]; // Blue pursuer chasing Red carrier (8 wu north of Red bot 1)
                    wref.mp_objective.flags[1].state = FLAG_CARRIED;
                    wref.mp_objective.flags[1].carrier = 0;
                    wref.bipeds[1].weapons[0] = WeaponSlot {
                        kind: WeaponKind::AssaultRifle,
                        mag_ammo: 60,
                        reserve_ammo: 240,
                    };
                    wref.bipeds[1].active_weapon = 0;
                }
                let plan_online = duel.world().mp_objective_bot_plan(1);
                assert_eq!(plan_online.role, BotObjectiveRole::CtfEscortCarrier);
                assert_eq!(
                    plan_online.priority_enemy,
                    Some(3),
                    "Online CTF backfill escort must lock onto the pursuer threatening the human carrier"
                );
                let mut cache = -1i16;
                let inp = duel.sample_bot_movement(1, &[], &mut cache, 2);
                assert!(
                    inp.fire,
                    "Online CTF escort bot must actively fire on the visible pursuer (fire={}, yaw={}, fwd={})",
                    inp.fire,
                    inp.yaw,
                    inp.forward
                );
            }
        }
    }

    #[test]
    fn ctf_flag_drop_spaces_clear_prevents_auto_repickup_and_fixes_colors_and_announcer() {
        use crate::collision::CollisionWorld;
        use pack_format::PackCollisionTri;
        use crate::objective::{
            OBJ_BANNER_BLUE_DROPPED, OBJ_BANNER_FLAG_MUST_BE_AT_BASE, OBJ_BANNER_YOU_HAVE_BLUE_FLAG,
        };
        use halo_net::play::objective::{FLAG_AT_BASE, FLAG_CARRIED, FLAG_DROPPED};
        use pack_format::campaign::{MpMode, BLOOD_GULCH_MISSION_ID};
        use pack_format::SoundId;

        // 1. Even if `team1_color` was previously leaked from a White FFA profile (`7`),
        //    spawning Capture the Flag MUST enforce Red Team (`0`) vs Blue Team (`1`) everywhere!
        let mut w = World::new([0.0; 3], 0.0);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        w.mp_config.mode = MpMode::CaptureTheFlag;
        w.mp_config.player_team = 0;
        w.mp_config.team1_color = 7; // Stale White FFA color
        w.mp_config.team2_color = 3; // Stale Gold color
        w.mp_config.team1_bots = 1;
        w.mp_config.team2_bots = 1;
        let _ = w.spawn_bloodgulch_bots();
        assert_eq!(w.mp_config.team1_color, 0, "CTF Team 1 must always be RED (0)");
        assert_eq!(w.mp_config.team2_color, 1, "CTF Team 2 must always be BLUE (1)");
        assert_eq!(w.bipeds[0].armor_color, 0, "Red CTF player must wear RED (0) armor, never White!");
        let blue_bot = (1..MAX_BIPEDS).find(|&i| w.bipeds[i].active && w.bipeds[i].team == 1).unwrap();
        assert_eq!(w.bipeds[blue_bot].armor_color, 1, "Blue CTF bot must wear BLUE (1) armor");
        // Move bots away so only player 0 interacts with flags
        for bi in 1..MAX_BIPEDS {
            if w.bipeds[bi].active {
                w.bipeds[bi].pos = [120.0, -180.0, 2.0];
            }
        }

        // 2. Steal Blue flag from Blue base -> announces once (`AnnFlagTakenRed`), personal banner
        //    says "YOU HAVE THE BLUE FLAG!" (not generic "RED TEAM HAS THE FLAG!").
        let bases = objective::ctf_flag_bases(BLOOD_GULCH_MISSION_ID);
        w.announcer_q_len = 0;
        w.audio_queue.clear_tick();
        w.bipeds[0].pos = bases[1];
        w.bipeds[0].yaw = 0.0;
        w.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        assert_eq!(w.mp_objective.flags[1].state, FLAG_CARRIED);
        assert!(w.mp_objective.flags[1].handled);
        assert_eq!(w.mp_objective.banner, OBJ_BANNER_YOU_HAVE_BLUE_FLAG);
        assert!(
            w.announcer_queue[..w.announcer_q_len as usize].contains(&(SoundId::AnnFlagTakenRed as u16)),
            "Initial steal from base must announce Red team has the flag"
        );

        // 3. Manual drop in open space -> flag lands >= 1.50 wu AHEAD (clear of `1.15 wu` pickup radius!),
        //    shows BLUE FLAG DROPPED, does NOT play `flag_failure` buzzer, and standing still for 4 full
        //    seconds (120 ticks) NEVER auto-re-picks it up!
        w.bipeds[0].pos = [65.0, -120.0, 0.2];
        w.bipeds[0].yaw = 0.0; // Facing +X
        w.bipeds[0].vel = [0.0; 3];
        w.announcer_q_len = 0;
        w.audio_queue.clear_tick();
        assert!(w.drop_carried_flag(0, None));
        assert_eq!(w.mp_objective.flags[1].state, FLAG_DROPPED);
        assert_eq!(w.mp_objective.banner, OBJ_BANNER_BLUE_DROPPED);
        assert!(
            !w.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::AnnFlagDropped),
            "Manual flag drop must NOT play flag_failure buzzer!"
        );
        let drop_dx = w.mp_objective.flags[1].pos[0] - w.bipeds[0].pos[0];
        let drop_dy = w.mp_objective.flags[1].pos[1] - w.bipeds[0].pos[1];
        let drop_dist = crate::sqrtf_approx(drop_dx * drop_dx + drop_dy * drop_dy);
        assert!(
            drop_dist >= 1.50 && drop_dx > 1.40,
            "Manual drop must toss flag cleanly ahead outside pickup radius (dist={:.2}, dx={:.2})",
            drop_dist,
            drop_dx
        );
        for _ in 0..120 {
            w.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        }
        assert_eq!(
            w.mp_objective.flags[1].state, FLAG_DROPPED,
            "Player standing still after dropping flag must NEVER auto-repick it up!"
        );

        // 4. Walking intentionally over the dropped Blue flag picks it back up cleanly WITHOUT
        //    re-spamming the announcer or "RED TEAM HAS THE FLAG!" banner (Halo CE `_ctf_weapon_handled_bit`!).
        w.announcer_q_len = 0;
        w.mp_objective.banner = 0;
        w.bipeds[0].pos = w.mp_objective.flags[1].pos;
        w.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        assert_eq!(w.mp_objective.flags[1].state, FLAG_CARRIED);
        assert_eq!(
            w.announcer_q_len, 0,
            "Re-picking up an already-dropped flag must NOT re-spam announcer!"
        );
        assert_eq!(
            w.mp_objective.banner, 0,
            "Re-picking up an already-dropped flag must NOT re-flash TEAM HAS THE FLAG banner!"
        );

        // 5. Blocked capture attempt (Red flag away while Red carrier touches Red home stand)
        //    plays authentic Halo CE `flag_failure` buzzer (`AnnFlagDropped`) + informative banner!
        w.mp_objective.flags[0].state = FLAG_DROPPED;
        w.mp_objective.flags[0].pos = [80.0, -140.0, 0.2];
        w.mp_objective.flags[0].reset_ticks = 600;
        w.bipeds[0].pos = bases[0];
        w.audio_queue.clear_tick();
        w.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        assert_eq!(w.mp_objective.banner, OBJ_BANNER_FLAG_MUST_BE_AT_BASE);
        assert!(
            w.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::AnnFlagDropped),
            "Touching home base to score while own flag is away must play Halo CE flag_failure buzzer!"
        );
        w.mp_objective.flags[0] = objective::SimFlag::at_base(bases[0]);

        // 6. Cramped tight-box wall drop (walls enclosing player at +/-0.6 wu on all 4 sides):
        //    even when no room exists to toss 1.65 wu clear, `dropper_must_reenter` prevents
        //    auto-repickup until the player steps >= 1.35 wu clear!
        let tri = |v0: [f32; 3], v1: [f32; 3], v2: [f32; 3], normal: [f32; 3]| PackCollisionTri {
            v0,
            v1,
            v2,
            normal,
            d: -(normal[0] * v0[0] + normal[1] * v0[1] + normal[2] * v0[2]),
            flags: 0,
            _p1: 0.0,
            _p2: 0.0,
        };
        let floor = [
            tri([60.0, -125.0, 0.0], [70.0, -125.0, 0.0], [70.0, -115.0, 0.0], [0.0, 0.0, 1.0]),
            tri([60.0, -125.0, 0.0], [70.0, -115.0, 0.0], [60.0, -115.0, 0.0], [0.0, 0.0, 1.0]),
            // 4 close vertical walls at x=64.4, x=65.6, y=-120.6, y=-119.4
            tri([65.6, -121.0, 0.0], [65.6, -119.0, 0.0], [65.6, -119.0, 3.0], [-1.0, 0.0, 0.0]),
            tri([65.6, -121.0, 0.0], [65.6, -119.0, 3.0], [65.6, -121.0, 3.0], [-1.0, 0.0, 0.0]),
            tri([64.4, -119.0, 0.0], [64.4, -121.0, 0.0], [64.4, -121.0, 3.0], [1.0, 0.0, 0.0]),
            tri([64.4, -119.0, 0.0], [64.4, -121.0, 3.0], [64.4, -119.0, 3.0], [1.0, 0.0, 0.0]),
            tri([64.0, -119.4, 0.0], [66.0, -119.4, 0.0], [66.0, -119.4, 3.0], [0.0, -1.0, 0.0]),
            tri([64.0, -119.4, 0.0], [66.0, -119.4, 3.0], [64.0, -119.4, 3.0], [0.0, -1.0, 0.0]),
            tri([66.0, -120.6, 0.0], [64.0, -120.6, 0.0], [64.0, -120.6, 3.0], [0.0, 1.0, 0.0]),
            tri([66.0, -120.6, 0.0], [64.0, -120.6, 3.0], [66.0, -120.6, 3.0], [0.0, 1.0, 0.0]),
        ];
        let tight_col = CollisionWorld::from_flat(&floor);
        w.bipeds[0].pos = [65.0, -120.0, 0.04];
        assert!(w.drop_carried_flag(0, Some(tight_col)));
        assert!(w.mp_objective.flags[1].dropper_must_reenter);
        for _ in 0..90 {
            w.step_mp_objective(MAX_BIPEDS, u64::MAX, Some(tight_col));
        }
        assert_eq!(
            w.mp_objective.flags[1].state, FLAG_DROPPED,
            "Cramped drop must NEVER auto-repick up while dropper hasn't stepped clear!"
        );

        // 7. Online CTF team armor color parity (Team 0 = Red `0`, Team 1 = Blue `1` — NOT `1` / `2`!)
        extern crate std;
        if let Ok(packs_dir) = std::env::var("HALO_TEST_PACKS") {
            let bsp_p = std::path::Path::new(&packs_dir).join("bloodgulch/bsp0.hpak");
            let props_p = std::path::Path::new(&packs_dir).join("bloodgulch/props.hpak");
            if let (Ok(bsp_bytes), Ok(props_bytes)) = (std::fs::read(&bsp_p), std::fs::read(&props_p)) {
                let mut mw = World::new([68.0, -120.0, 2.2], 0.0);
                let rules = halo_net::lobby::Rules {
                    map: halo_net::lobby::Map::BloodGulch,
                    mode: MpMode::CaptureTheFlag,
                    variant: pack_format::campaign::MpVariant::Classic,
                    score_limit: 3,
                    bots: halo_net::lobby::Bots::Off,
                    friendly_fire: false,
                };
                let duel = multiplayer::Duel::from_map_arena(
                    &mut mw,
                    rules,
                    4,
                    0,
                    0b0000_1100u8, // seats 0,1 Red; seats 2,3 Blue
                    &bsp_bytes,
                    &props_bytes,
                )
                .expect("Online CTF Duel init");
                assert_eq!(duel.world().mp_config.team1_color, 0, "Online CTF team1_color must be RED (0)");
                assert_eq!(duel.world().mp_config.team2_color, 1, "Online CTF team2_color must be BLUE (1)");
                assert_eq!(duel.world().bipeds[0].armor_color, 0, "Online Red seat must wear RED (0) armor");
                assert_eq!(duel.world().bipeds[2].armor_color, 1, "Online Blue seat must wear BLUE (1) armor");
                assert_eq!(duel.world().mp_objective.flags[0].state, FLAG_AT_BASE);
            }
        }
    }

    #[test]
    fn mp_pathfinding_damnation_hangemhigh_wizard_chillout_ramps_teleporters_and_navigation() {
        extern crate std;
        let packs_dir = std::env::var("HALO_TEST_PACKS")
            .unwrap_or_else(|_| "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs".into());

        let maps: [(&str, u8, f32); 4] = [
            ("damnation", pack_format::campaign::DAMNATION_MISSION_ID, -3.0),
            ("hangemhigh", pack_format::campaign::HANG_EM_HIGH_MISSION_ID, -12.0),
            ("wizard", pack_format::campaign::WIZARD_MISSION_ID, -7.0),
            ("chillout", pack_format::campaign::CHILL_OUT_MISSION_ID, -3.0),
        ];

        for &(code, mid, min_z) in &maps {
            let bsp_p = std::path::Path::new(&packs_dir).join(code).join("bsp0.hpak");
            let Ok(bsp_bytes) = std::fs::read(&bsp_p) else {
                continue;
            };
            let hdr = pack_format::parse_header(&bsp_bytes).unwrap();
            let (ch, cells, tris) = pack_format::pack_collision(&bsp_bytes, hdr).unwrap();
            let base_col = CollisionWorld::from_pack(ch, cells, tris);
            let (_pf_hdr, nav_nodes, _pf_edges) = pack_format::pack_pathfinding(&bsp_bytes, hdr).unwrap();

            let mut w = World::new(ch.spawn_pos, ch.spawn_facing);
            w.script_vm.mission_id = mid;
            w.configure_mp_teleporters(mid);
            let tps = &w.teleporters[..w.teleporter_count as usize];
            let mut nav_overlay = ai::NavEdgeOverlay::EMPTY;
            nav_overlay.rebuild(nav_nodes, base_col, tps);
            let col = base_col.with_nav_overlay(&nav_overlay);

            // 1. Verify key multi-tier ramp & teleporter routes produce genuine advancing nav waypoints (never stuck at self!)
            if mid == pack_format::campaign::DAMNATION_MISSION_ID {
                // Hydro Basin (-0.4) -> Top Covenant Base (6.7) must produce an advancing ramp waypoint
                let start = [-12.44, 9.61, -0.40];
                let goal = [10.85, -13.40, 6.70];
                let mut cn = -1i16;
                let wp = ai::compute_nav_waypoint_full(start, goal, nav_nodes, &[], tps, &mut cn, col);
                let step = sqrtf_approx((wp[0] - start[0]).powi(2) + (wp[1] - start[1]).powi(2));
                assert!(step > 0.35, "Damnation Hydro->TopBase ramp path stalled: start={start:?} wp={wp:?}");

                // Lower Blue Room near teleporter (z=1.20) -> Top Overlook (z=8.20) must route onto teleporter pad!
                let tp_start = [-2.84, 12.51, 1.20];
                let tp_goal = [-0.62, 8.52, 8.20];
                let mut cn_tp = -1i16;
                let wp_tp = ai::compute_nav_waypoint_full(tp_start, tp_goal, nav_nodes, &[], tps, &mut cn_tp, col);
                let d_pad = sqrtf_approx((wp_tp[0] - (-1.90)).powi(2) + (wp_tp[1] - 9.00).powi(2));
                assert!(
                    d_pad < 4.5,
                    "Damnation BlueLower->TopOverlook should route toward/onto teleporter pad [-1.90,9.00]: got wp={wp_tp:?}"
                );
            } else if mid == pack_format::campaign::HANG_EM_HIGH_MISSION_ID {
                // Main floor -> Blue High Base ramp traversal must find a real path (never fail on steep ramp dz!)
                let start = [27.99, -2.55, -7.95];
                let goal = [28.53, -14.10, -2.79];
                let mut cn = -1i16;
                let wp = ai::compute_nav_waypoint_full(start, goal, nav_nodes, &[], tps, &mut cn, col);
                let step = sqrtf_approx((wp[0] - start[0]).powi(2) + (wp[1] - start[1]).powi(2));
                assert!(step > 0.35, "Hang 'Em High Floor->BlueHighBase ramp path stalled: wp={wp:?}");
            }

            // 2. Run 360 ticks (12 seconds) of live 4v4 AI navigation on real cooked BSP:
            //    verify wall_crossings == 0, zero floor falls, and active multi-tier movement (no frozen/stuck bots!).
            w.mp_config.mode = pack_format::campaign::MpMode::TeamSlayer;
            w.mp_config.team1_bots = 4;
            w.mp_config.team2_bots = 4;
            w.seed_mp_rng(0xC0DE_0001 + mid as u32);
            let _ = w.place_mp_match_spawns(mid);
            let mut start_pos = [[0.0f32; 3]; MAX_BIPEDS];
            let mut max_disp = [0.0f32; MAX_BIPEDS];
            let mut max_dz = 0.0f32;
            for bi in 1..MAX_BIPEDS {
                if w.bipeds[bi].active {
                    start_pos[bi] = w.bipeds[bi].pos;
                }
            }
            w.wall_crossings = 0;
            let view = ai::AiViewParams::from_player(&w);
            for tick in 0..360 {
                w.tick_controls_world(ControlValues::default(), col);
                w.step_ai(col, nav_nodes, &[], view, false);
                w.step_multiplayer_slayer_with_col(Some(col));
                for bi in 1..MAX_BIPEDS {
                    let b = w.bipeds[bi];
                    if b.active && b.health > 0.0 {
                        assert!(
                            b.pos[2] > min_z,
                            "{code} tick={tick} biped[{bi}] fell below floor! start={:?} pos={:?}",
                            start_pos[bi],
                            b.pos
                        );
                        let d = sqrtf_approx(
                            (b.pos[0] - start_pos[bi][0]).powi(2) + (b.pos[1] - start_pos[bi][1]).powi(2),
                        );
                        if d > max_disp[bi] {
                            max_disp[bi] = d;
                        }
                        let dz = (b.pos[2] - start_pos[bi][2]).abs();
                        if dz > max_dz {
                            max_dz = dz;
                        }
                    }
                }
            }
            assert_eq!(w.wall_crossings, 0, "{code} must have 0 wall crossings across 360 ticks!");
            let mut mobile_bots = 0usize;
            for bi in 1..MAX_BIPEDS {
                if w.bipeds[bi].active && max_disp[bi] >= 3.5 {
                    mobile_bots += 1;
                }
            }
            assert!(
                mobile_bots >= 7,
                "{code}: expected >= 7/8 bots actively roaming (>= 3.5 wu disp), got {mobile_bots}/8 (disps={:?})",
                &max_disp[1..=8]
            );
            if mid == pack_format::campaign::DAMNATION_MISSION_ID {
                assert!(
                    max_dz >= 1.5,
                    "Damnation bots must actively traverse multi-tier ramps/elevations (max_dz={max_dz:.2})"
                );
            }
        }
    }

    #[test]
    fn mp_spawns_ffa_diverse_spread_and_team_side_adherence_offline_and_online() {
        extern crate std;
        let packs_dir = std::env::var("HALO_TEST_PACKS")
            .unwrap_or_else(|_| "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs".into());

        let maps: [(&str, u8, halo_net::lobby::Map); 6] = [
            ("bloodgulch", pack_format::campaign::BLOOD_GULCH_MISSION_ID, halo_net::lobby::Map::BloodGulch),
            ("beavercreek", pack_format::campaign::BATTLE_CREEK_MISSION_ID, halo_net::lobby::Map::BattleCreek),
            ("hangemhigh", pack_format::campaign::HANG_EM_HIGH_MISSION_ID, halo_net::lobby::Map::HangEmHigh),
            ("chillout", pack_format::campaign::CHILL_OUT_MISSION_ID, halo_net::lobby::Map::ChillOut),
            ("wizard", pack_format::campaign::WIZARD_MISSION_ID, halo_net::lobby::Map::Wizard),
            ("damnation", pack_format::campaign::DAMNATION_MISSION_ID, halo_net::lobby::Map::Damnation),
        ];

        for &(code, mid, net_map) in &maps {
            let (red_pool, blue_pool) = World::mp_map_spawn_pools(mid);
            assert!(red_pool.len() >= 9, "{code} Red pool must have >= 9 starts");
            assert!(blue_pool.len() >= 9, "{code} Blue pool must have >= 9 starts");

            // 1. Every Red pool entry MUST be strictly on Red side; every Blue entry MUST be strictly on Blue side!
            for (i, &(pos, _, _)) in red_pool.iter().enumerate() {
                assert_eq!(
                    multiplayer::spawn_team_side(mid, pos),
                    0,
                    "{code} Red pool[{i}] {:?} is on the WRONG side!",
                    pos
                );
            }
            for (i, &(pos, _, _)) in blue_pool.iter().enumerate() {
                assert_eq!(
                    multiplayer::spawn_team_side(mid, pos),
                    1,
                    "{code} Blue pool[{i}] {:?} is on the WRONG side!",
                    pos
                );
            }

            let bsp_p = std::path::Path::new(&packs_dir).join(code).join("bsp0.hpak");
            let props_p = std::path::Path::new(&packs_dir).join(code).join("props.hpak");
            let bsp_bytes = std::fs::read(&bsp_p).ok();
            let props_bytes = std::fs::read(&props_p).ok();

            // 2. Verify every single Red & Blue pool coordinate has solid BSP floor!
            if let Some(ref bytes) = bsp_bytes {
                let hdr = pack_format::parse_header(bytes).unwrap();
                let (ch, cells, tris) = pack_format::pack_collision(bytes, hdr).unwrap();
                let col = CollisionWorld::from_pack(ch, cells, tris);
                for (side_name, pool) in [("Red", red_pool), ("Blue", blue_pool)] {
                    for (i, &(pos, _, _)) in pool.iter().enumerate() {
                        let hit = collision::raycast_world([pos[0], pos[1], pos[2] + 0.85], [0.0, 0.0, -1.0], 2.5, col);
                        assert!(
                            hit.is_some_and(|h| h.normal[2] >= 0.55),
                            "{code} {side_name} pool[{i}] {:?} has NO solid floor!",
                            pos
                        );
                    }
                }
            }

            // 3. Offline FFA: two matches with different seeds vary spawns AND spread across BOTH sides of the map!
            let mut ffa_a = World::new([0.0; 3], 0.0);
            ffa_a.script_vm.mission_id = mid;
            ffa_a.mp_config.mode = pack_format::campaign::MpMode::SlayerFfa;
            ffa_a.mp_config.team1_bots = 3;
            ffa_a.mp_config.team2_bots = 3;
            ffa_a.seed_mp_rng(0x1111_2222 ^ mid as u32);
            let _ = ffa_a.place_mp_match_spawns(mid);

            let mut ffa_b = World::new([0.0; 3], 0.0);
            ffa_b.script_vm.mission_id = mid;
            ffa_b.mp_config.mode = pack_format::campaign::MpMode::SlayerFfa;
            ffa_b.mp_config.team1_bots = 3;
            ffa_b.mp_config.team2_bots = 3;
            ffa_b.seed_mp_rng(0x9999_8888 ^ (mid as u32 * 31));
            let _ = ffa_b.place_mp_match_spawns(mid);

            let mut diff_slots = 0usize;
            let mut red_half = 0usize;
            let mut blue_half = 0usize;
            for bi in 0..=6 {
                assert!(ffa_a.bipeds[bi].active);
                if multiplayer::spawn_team_side(mid, ffa_a.bipeds[bi].pos) == 0 {
                    red_half += 1;
                } else {
                    blue_half += 1;
                }
                let pa = ffa_a.bipeds[bi].pos;
                let pb = ffa_b.bipeds[bi].pos;
                let d2 = (pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2) + (pa[2] - pb[2]).powi(2);
                if d2 > 0.25 {
                    diff_slots += 1;
                }
            }
            assert!(
                diff_slots >= 4,
                "{code} FFA matches with distinct seeds must vary spawns (diff_slots={diff_slots}/7)"
            );
            assert!(
                red_half >= 2 && blue_half >= 2,
                "{code} FFA must spread across BOTH halves of the map (red_half={red_half}, blue_half={blue_half})"
            );

            // 4. Offline Team Slayer & CTF: Match start AND mid-match respawns ALWAYS adhere to Red/Blue sides!
            for mode in [pack_format::campaign::MpMode::TeamSlayer, pack_format::campaign::MpMode::CaptureTheFlag] {
                for p_team in [0u8, 1u8] {
                    let mut tw = World::new([0.0; 3], 0.0);
                    tw.script_vm.mission_id = mid;
                    tw.mp_config.mode = mode;
                    tw.mp_config.player_team = p_team;
                    tw.mp_config.team1_bots = 4;
                    tw.mp_config.team2_bots = 4;
                    tw.seed_mp_rng(0x5555_0000 + (mid as u32) * 17 + p_team as u32);
                    let _ = tw.place_mp_match_spawns(mid);

                    for bi in 0..MAX_BIPEDS {
                        if !tw.bipeds[bi].active {
                            continue;
                        }
                        let side = multiplayer::spawn_team_side(mid, tw.bipeds[bi].pos);
                        assert_eq!(
                            side, tw.bipeds[bi].team,
                            "{code} {mode:?} start: biped[{bi}] team={} spawned on side={side} at {:?}",
                            tw.bipeds[bi].team, tw.bipeds[bi].pos
                        );
                    }

                    // Trigger mid-match respawns for Player + all bots and assert 100% side adherence!
                    tw.bipeds[0].health = 0.0;
                    tw.death_cam_ticks = 90;
                    for bi in 1..MAX_BIPEDS {
                        if tw.bipeds[bi].active {
                            tw.bipeds[bi].health = 0.0;
                            tw.mp_bot_respawn[bi] = 1;
                        }
                    }
                    tw.step_multiplayer_slayer_with_col(None);
                    for bi in 0..MAX_BIPEDS {
                        if !tw.bipeds[bi].active {
                            continue;
                        }
                        let side = multiplayer::spawn_team_side(mid, tw.bipeds[bi].pos);
                        assert_eq!(
                            side, tw.bipeds[bi].team,
                            "{code} {mode:?} respawn: biped[{bi}] team={} respawned on side={side} at {:?}",
                            tw.bipeds[bi].team, tw.bipeds[bi].pos
                        );
                    }
                }
            }

            // 5. Online Team Slayer & CTF (`Duel::dedicated_arena_starts` + `from_map_arena`):
            //    verify Red seats spawn on Red side and Blue seats spawn on Blue side across multiple seeds!
            if let (Some(ref bytes), Some(ref pbytes)) = (bsp_bytes, props_bytes) {
                let mut mw = World::new([0.0; 3], 0.0);
                let rules = halo_net::lobby::Rules {
                    map: net_map,
                    mode: pack_format::campaign::MpMode::TeamSlayer,
                    variant: pack_format::campaign::MpVariant::Classic,
                    score_limit: 25,
                    bots: halo_net::lobby::Bots::Off,
                    friendly_fire: false,
                };
                // 8 seats (4v4): seats 0..4 Red (team_mask bit=0); seats 4..8 Blue (team_mask bit=1)
                let team_mask = 0b1111_0000u8;
                let mut duel = multiplayer::Duel::from_map_arena(&mut mw, rules, 8, 0, team_mask, bytes, pbytes)
                    .expect("Online TeamSlayer Duel");
                let starts_a = duel.dedicated_arena_starts(0xCAFE_0001);
                let starts_b = duel.dedicated_arena_starts(0xBEEF_9999);
                assert!(duel.configure_arena(0, 8, 0b1111_1111, team_mask, starts_a, [0; 8]));
                for seat in 0..8 {
                    let want_team = if (team_mask & (1 << seat)) != 0 { 1u8 } else { 0u8 };
                    let pos = duel.world().bipeds[seat].pos;
                    assert_eq!(
                        multiplayer::spawn_team_side(mid, pos),
                        want_team,
                        "Online {code} seat[{seat}] team={want_team} spawned on wrong side at {pos:?}"
                    );
                }
                assert_ne!(starts_a, starts_b, "Online {code} distinct seeds must vary team starts");
            }
        }
    }

    #[test]
    fn bloodgulch_player_death_never_falls_through_floor_explosions_hillsides_and_vehicles() {
        extern crate std;
        let packs_dir = std::env::var("HALO_TEST_PACKS")
            .unwrap_or_else(|_| "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs".into());
        let bsp_p = std::path::Path::new(&packs_dir).join("bloodgulch/bsp0.hpak");
        let props_p = std::path::Path::new(&packs_dir).join("bloodgulch/props.hpak");
        let Ok(bsp_bytes) = std::fs::read(&bsp_p) else { return };
        let hdr = pack_format::parse_header(&bsp_bytes).unwrap();
        let (ch, cells, tris) = pack_format::pack_collision(&bsp_bytes, hdr).unwrap();
        let col = CollisionWorld::from_pack(ch, cells, tris);

        // 1. High-speed downward death-flying drops (`vz = -12.5 wu/s`, dz = -0.42 wu/tick > PLAYER_RADIUS)
        //    across 12 canyon floor, hillside, and base-roof sites on Blood Gulch -> ZERO floor tunneling!
        let test_xy: [[f32; 2]; 12] = [
            [68.0, -120.0], [74.0, -130.0], [60.0, -108.0], [84.2, -144.0],
            [54.0, -96.0],  [81.0, -112.0], [56.0, -124.0], [95.0, -157.5],
            [43.9, -80.7],  [78.5, -135.5], [49.5, -90.0],  [65.0, -115.0],
        ];
        for (si, &[x, y]) in test_xy.iter().enumerate() {
            let floor_hit = collision::raycast_world([x, y, 25.0], [0.0, 0.0, -1.0], 40.0, col)
                .expect("Blood Gulch site must have floor");
            let gz = floor_hit.point[2];

            // 1a. Fast downward death-flying impact (`vel[2] = -12.5`) starting right above floor
            let mut w = World::new([x, y, gz + 0.12], 0.0);
            w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
            w.bipeds[0].health = 0.0;
            w.bipeds[0].shield = 0.0;
            w.bipeds[0].death_flying = true;
            w.bipeds[0].on_ground = false;
            w.bipeds[0].vel = [4.5, -2.5, -12.5];
            for _ in 0..80 {
                w.tick_controls_world(ControlValues::default(), col);
            }
            let p = w.bipeds[0].pos;
            let end_floor = collision::raycast_world([p[0], p[1], p[2] + 25.0], [0.0, 0.0, -1.0], 40.0, col)
                .map(|h| h.point[2])
                .unwrap_or(gz);
            assert!(
                p[2] >= end_floor - 0.25 && p[2] > -4.0,
                "Site {si} fast downward death fell through Blood Gulch floor! pos={p:?} end_floor={end_floor}"
            );

            // 1b. Feet slightly embedded beneath terrain (`gz - 0.10`, e.g. from tilted vehicle seat / slope seam)
            //     must be rescued UP onto the floor, NEVER shoved downward through the floor!
            let mut we = World::new([x, y, gz - 0.10], 0.0);
            we.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
            we.bipeds[0].health = 0.0;
            we.bipeds[0].shield = 0.0;
            we.bipeds[0].on_ground = false;
            we.bipeds[0].vel = [0.0, 0.0, -1.5];
            for _ in 0..30 {
                we.tick_controls_world(ControlValues::default(), col);
            }
            assert!(
                we.bipeds[0].pos[2] >= gz - 0.15 && we.bipeds[0].on_ground,
                "Site {si} slightly embedded corpse was pushed through floor instead of rescued! pos={:?} gz={gz}",
                we.bipeds[0].pos
            );
        }

        // 2. Explosive launch sideways into steep Blood Gulch hillsides + rocket blast underfoot
        for &(x, y, bx, by) in &[
            (74.0f32, -130.0f32, 72.0f32, -129.0f32),
            (81.0, -112.0, 79.5, -112.0),
            (56.0, -124.0, 58.0, -124.0),
        ] {
            let gz = collision::raycast_world([x, y, 25.0], [0.0, 0.0, -1.0], 40.0, col).unwrap().point[2];
            let mut w = World::new([x, y, gz + 0.05], 0.0);
            w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
            w.bipeds[0].health = 0.0;
            w.bipeds[0].shield = 0.0;
            w.launch_explosive_death(0, [bx, by, gz + 0.2], 1.0, 1.45);
            for _ in 0..85 {
                w.tick_controls_world(ControlValues::default(), col);
            }
            let p = w.bipeds[0].pos;
            assert!(
                p[2] > -3.0 && w.bipeds[0].on_ground,
                "Explosive hillside death fell through floor! pos={p:?} og={}",
                w.bipeds[0].on_ground
            );
        }

        // 3. Dying inside Ghost, Warthog, Banshee, and Scorpion (both sniped out of seat AND detonated)
        //    plus hillside vehicle exit -> ZERO floor falls!
        for kind in [
            vehicle::VehicleKind::Ghost,
            vehicle::VehicleKind::Warthog,
            vehicle::VehicleKind::Banshee,
            vehicle::VehicleKind::Scorpion,
        ] {
            let gz = collision::raycast_world([74.0, -130.0, 25.0], [0.0, 0.0, -1.0], 40.0, col).unwrap().point[2];
            let mut w = World::new([74.0, -130.0, gz + 0.05], 0.0);
            w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
            let vi = w.spawn_vehicle(kind, [74.0, -130.0, gz - 0.08], 0.5).unwrap();
            w.vehicles[vi].seats[0] = 0;
            w.bipeds[0].pos = [74.0, -130.0, gz - 0.12]; // Simulates tilted seat dipping below terrain!
            w.bipeds[0].health = 0.0;
            w.bipeds[0].shield = 0.0;
            for _ in 0..60 {
                w.tick_controls_world(ControlValues::default(), col);
            }
            assert!(
                w.biped_vehicle(0).is_none(),
                "Dead driver in {kind:?} must be ejected cleanly in Local Practice!"
            );
            assert!(
                w.bipeds[0].pos[2] >= gz - 0.25 && w.bipeds[0].pos[2] > -3.0,
                "Dead driver in tilted {kind:?} fell through floor! pos={:?} gz={gz}",
                w.bipeds[0].pos
            );

            // Detonating occupied vehicle on slope
            let mut wd = World::new([74.0, -130.0, gz + 0.05], 0.0);
            wd.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
            let dvi = wd.spawn_vehicle(kind, [74.0, -130.0, gz - 0.05], 0.5).unwrap();
            wd.vehicles[dvi].seats[0] = 0;
            wd.bipeds[0].pos = [74.0, -130.0, gz - 0.10];
            wd.detonate_vehicle(dvi, MAX_BIPEDS, col);
            for _ in 0..85 {
                wd.tick_controls_world(ControlValues::default(), col);
            }
            assert!(
                wd.bipeds[0].pos[2] > -3.0,
                "Detonated {kind:?} occupant fell through floor! pos={:?}",
                wd.bipeds[0].pos
            );
        }

        // 4. Online Blood Gulch Duel: dying in a tilted vehicle + explosive launch never falls through floor!
        if let Ok(props_bytes) = std::fs::read(&props_p) {
            let mut mw = World::new([68.0, -120.0, 2.0], 0.0);
            let rules = halo_net::lobby::Rules {
                map: halo_net::lobby::Map::BloodGulch,
                mode: pack_format::campaign::MpMode::TeamSlayer,
                variant: pack_format::campaign::MpVariant::Classic,
                score_limit: 25,
                bots: halo_net::lobby::Bots::Off,
                friendly_fire: false,
            };
            let mut duel = multiplayer::Duel::from_map_arena(&mut mw, rules, 2, 0, 0b10, &bsp_bytes, &props_bytes)
                .expect("Online Blood Gulch Duel");
            let gz = collision::raycast_world([68.0, -120.0, 25.0], [0.0, 0.0, -1.0], 40.0, col).unwrap().point[2];
            {
                let w = duel.world_mut();
                w.bipeds[0].pos = [68.0, -120.0, gz + 0.10];
                w.bipeds[0].health = 0.0;
                w.bipeds[0].shield = 0.0;
                w.bipeds[0].death_flying = true;
                w.bipeds[0].on_ground = false;
                w.bipeds[0].vel = [5.0, -3.0, -13.0];
            }
            for _ in 0..85 {
                let tick = duel.world().tick_count;
                duel.advance(multiplayer::Frame {
                    tick,
                    host: multiplayer::Movement::default(),
                    guest: multiplayer::Movement::default(),
                })
                .expect("arena tick");
                assert!(
                    duel.world().bipeds[0].pos[2] > -3.0,
                    "Online Blood Gulch corpse fell through floor! pos={:?}",
                    duel.world().bipeds[0].pos
                );
            }
        }
    }

    #[test]
    fn death_spectate_cycles_living_teammates_auto_advances_and_clears() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        w.mp_config.mode = pack_format::campaign::MpMode::TeamSlayer;
        w.player_index = 0;

        // Player 0 (dead, team 0)
        w.bipeds[0].active = true;
        w.bipeds[0].is_player = true;
        w.bipeds[0].team = 0;
        w.bipeds[0].health = 0.0;
        w.death_cam_ticks = 15;
        w.respawn_timer = 77;

        // Biped 1: living teammate (team 0)
        w.bipeds[1].active = true;
        w.bipeds[1].team = 0;
        w.bipeds[1].health = 75.0;

        // Biped 2: dead teammate (team 0) — must be skipped
        w.bipeds[2].active = true;
        w.bipeds[2].team = 0;
        w.bipeds[2].health = 0.0;

        // Biped 3: living enemy (team 1) — must be skipped
        w.bipeds[3].active = true;
        w.bipeds[3].team = 1;
        w.bipeds[3].health = 75.0;

        // Biped 4: living teammate (team 0)
        w.bipeds[4].active = true;
        w.bipeds[4].team = 0;
        w.bipeds[4].health = 60.0;

        // Biped 5: disconnected/inactive teammate (team 0) — must be skipped
        w.bipeds[5].active = false;
        w.bipeds[5].team = 0;
        w.bipeds[5].health = 75.0;

        assert!(w.has_spectate_candidates());
        assert!(!w.can_spectate_biped(0), "must skip self");
        assert!(w.can_spectate_biped(1), "living teammate 1 valid");
        assert!(!w.can_spectate_biped(2), "must skip dead teammate");
        assert!(!w.can_spectate_biped(3), "must skip enemy");
        assert!(w.can_spectate_biped(4), "living teammate 4 valid");
        assert!(!w.can_spectate_biped(5), "must skip inactive/disconnected teammate");

        // Forward cycling [R]: None -> 1 -> 4 -> wraps to 1
        assert_eq!(w.update_death_spectate(false, true), Some(1));
        assert_eq!(w.update_death_spectate(false, false), Some(1), "held/no edge keeps target");
        assert_eq!(w.update_death_spectate(false, true), Some(4));
        assert_eq!(w.update_death_spectate(false, true), Some(1));

        // Backward cycling [L]: 1 -> wraps to 4 -> 1
        assert_eq!(w.update_death_spectate(true, false), Some(4));
        assert_eq!(w.update_death_spectate(true, false), Some(1));

        // Auto-advance when current spectated teammate dies
        w.bipeds[1].health = 0.0;
        assert_eq!(w.validate_spectate_target(), Some(4), "must auto-advance to living teammate 4");

        // Auto-clear when last living teammate disconnects/leaves
        w.bipeds[4].active = false;
        assert_eq!(w.validate_spectate_target(), None, "must clear when no living teammates remain");
        assert!(!w.has_spectate_candidates());
        assert_eq!(w.update_death_spectate(false, true), None);

        // Respawn clears spectate_target immediately
        w.bipeds[1].health = 75.0;
        assert_eq!(w.update_death_spectate(false, true), Some(1));
        w.bipeds[0].health = 75.0;
        w.death_cam_ticks = 0;
        w.respawn_timer = 0;
        assert_eq!(w.validate_spectate_target(), None, "must clear immediately on respawn");
        assert_eq!(w.update_death_spectate(false, true), None, "cannot spectate while alive");

        // Non-team FFA mode and campaign never allow spectating
        w.bipeds[0].health = 0.0;
        w.death_cam_ticks = 10;
        w.mp_config.mode = pack_format::campaign::MpMode::SlayerFfa;
        assert_eq!(w.update_death_spectate(false, true), None, "FFA must not spectate enemies");

        w.mp_config.mode = pack_format::campaign::MpMode::TeamSlayer;
        w.script_vm.mission_id = 1; // Campaign a10
        assert_eq!(w.update_death_spectate(false, true), None, "campaign must not spectate");
    }
}

#[cfg(test)]
mod warmup_reset_tests {
    use super::*;
    use crate::collision::make_collision_tri;
    use crate::vehicle::VehicleKind;
    use halo_net::play::objective::{FLAG_AT_BASE, FLAG_CARRIED, HILL_NEUTRAL};
    use pack_format::campaign::{MpMode, BLOOD_GULCH_MISSION_ID};

    fn dirty_ctf_world() -> World {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        w.mp_config.mode = MpMode::CaptureTheFlag;
        w.mp_config.score_limit = 3;
        w.init_mp_objective();
        for i in 0..4 {
            w.bipeds[i] = Biped::human([i as f32 * 3.0, 0.0, 0.0], 0.0);
            w.bipeds[i].kills = 7 + i as u16;
            w.bipeds[i].deaths = 3;
            w.bipeds[i].current_spree = 4;
            w.bipeds[i].best_spree = 5;
            w.bipeds[i].headshot_kills = 2;
            w.bipeds[i].grenade_kills = 1;
            w.bipeds[i].melee_kills = 1;
            w.bipeds[i].splatter_kills = 1;
            w.bipeds[i].weapon_kills = [3; 8];
        }
        w.is_warmup = true;
        w.tick_count = 777;
        w.mp_scores = [3, 2];
        w.mp_kills = 9;
        w.mp_deaths = 4;
        w.mp_winner = 1;
        w.mp_round_end_ticks = 100;
        w.mp_objective.ctf_scores = [2, 1];
        w.mp_objective.flags[0].state = FLAG_CARRIED;
        w.mp_objective.flags[0].carrier = 1;
        w.mp_objective.flags[0].pos = [50.0, 50.0, 5.0];
        w.mp_objective.hill_seconds[2] = 44;
        w.mp_objective.hill_sub_ticks[2] = 12;
        w.mp_objective.hill_owner = 2;
        w.mp_objective.banner_ticks = 50;
        // Pickups: a consumed map pickup waiting on its respawn timer plus a live dropped weapon.
        w.pickups[0] = props::SimPickup {
            active: false, respawn_ticks: 900, model_index: 0, bsp_mask: 1,
            spawn_pos: [4.0, 4.0, 0.0], pos: [4.0, 4.0, 0.0], ..props::SimPickup::EMPTY
        };
        w.pickups[1] = props::SimPickup {
            active: true, is_dynamic_drop: true, model_index: 0, pos: [9.0, 9.0, 0.0],
            ..props::SimPickup::EMPTY
        };
        // Vehicles: a driven, damaged Warthog away from its pad + a wrecked Ghost waiting to respawn.
        let wh = w.spawn_vehicle(VehicleKind::Warthog, [10.0, 10.0, 0.0], 0.5).unwrap();
        let gh = w.spawn_vehicle(VehicleKind::Ghost, [20.0, 20.0, 0.0], 0.0).unwrap();
        w.vehicles[wh].pos = [33.0, 44.0, 2.0];
        w.vehicles[wh].health = 12.0;
        w.vehicles[wh].vel = [5.0, 0.0, 0.0];
        w.vehicles[wh].seats[0] = 0;
        w.vehicles[wh].seats[1] = 2;
        w.vehicles[gh].active = false;
        w.vehicles[gh].respawn_ticks = 400;
        // Transient effects.
        w.projectiles[0].active = true;
        w.projectiles[0].kind = ProjectileKind::FragGrenade;
        w.projectiles[3].active = true;
        w.visual_bolts[1].active = true;
        w.particles[2].active = true;
        w.decals[1].active = true;
        w.blood_decals[1].active = true;
        w.mp_notice_kind = 3;
        w.mp_notice_ticks = 90;
        w.push_kill_feed(KillFeedEntry { active: true, ttl_ticks: 100, ..KillFeedEntry::EMPTY });
        w.push_mp_medal(MEDAL_KILLING_SPREE);
        w.mp_life_streak = 5;
        w.spectate_target = Some(3);
        w
    }

    #[test]
    fn reset_mp_for_live_clears_scores_stats_objective_pickups_vehicles_and_effects() {
        let mut w = dirty_ctf_world();
        w.reset_mp_for_live();
        assert!(!w.is_warmup);
        assert_eq!(w.tick_count, 0);
        assert_eq!(w.mp_winner, -1);
        assert_eq!(w.mp_scores, [0, 0]);
        assert_eq!((w.mp_kills, w.mp_deaths, w.mp_round_end_ticks), (0, 0, 0));
        for b in &w.bipeds[..4] {
            assert_eq!((b.kills, b.deaths, b.current_spree, b.best_spree), (0, 0, 0, 0));
            assert_eq!((b.headshot_kills, b.grenade_kills, b.melee_kills, b.splatter_kills), (0, 0, 0, 0));
            assert_eq!(b.weapon_kills, [0; 8]);
        }
        // Objective: flags home, CTF scores & hill timers zero, no stale banner.
        assert_eq!(w.mp_objective.ctf_scores, [0, 0]);
        for f in &w.mp_objective.flags {
            assert_eq!(f.state, FLAG_AT_BASE);
            assert_eq!(f.pos, f.base_pos);
        }
        assert!(w.mp_objective.hill_seconds.iter().all(|&s| s == 0));
        assert!(w.mp_objective.hill_sub_ticks.iter().all(|&s| s == 0));
        assert_eq!(w.mp_objective.hill_owner, HILL_NEUTRAL);
        assert_eq!(w.mp_objective.banner_ticks, 0);
        // Pickups: timer cleared + ready, drops gone.
        assert!(w.pickups[0].active);
        assert_eq!(w.pickups[0].respawn_ticks, 0);
        assert_eq!(w.pickups[0].pos, w.pickups[0].spawn_pos);
        assert!(!w.pickups[1].active && !w.pickups[1].is_dynamic_drop);
        // Vehicles back on their pads, healthy, both alive again.
        let wh = &w.vehicles[0];
        assert!(wh.active);
        assert_eq!(wh.pos, [10.0, 10.0, 0.0]);
        assert_eq!(wh.health, VehicleKind::Warthog.max_health());
        assert_eq!(wh.vel, [0.0; 3]);
        assert_eq!(wh.seats, [-1; 3], "occupants must be ejected");
        let gh = &w.vehicles[1];
        assert!(gh.active && gh.respawn_ticks == 0);
        assert_eq!(gh.pos, [20.0, 20.0, 0.0]);
        // Effects, notices, feeds.
        assert!(w.projectiles.iter().all(|p| !p.active));
        assert!(w.visual_bolts.iter().all(|b| !b.active));
        assert!(w.particles.iter().all(|p| !p.active));
        assert!(w.decals.iter().all(|d| !d.active));
        assert!(w.blood_decals.iter().all(|d| !d.active));
        assert_eq!((w.mp_notice_kind, w.mp_notice_ticks), (0, 0));
        assert!(w.mp_kill_feed.iter().all(|e| !e.active));
        assert!(w.mp_medals.iter().all(|m| m.ttl_ticks == 0));
        assert_eq!(w.mp_life_streak, 0);
        assert_eq!(w.spectate_target, None);
    }

    #[test]
    fn reset_mp_for_live_ejects_seated_drivers_before_vehicle_returns_to_pad() {
        let mut w = dirty_ctf_world();
        assert_eq!(w.biped_vehicle(0).map(|(vi, _)| vi), Some(0));
        assert_eq!(w.biped_vehicle(2).map(|(vi, _)| vi), Some(0));
        let veh_pos = w.vehicles[0].pos;
        w.reset_mp_for_live();
        assert!(w.biped_vehicle(0).is_none());
        assert!(w.biped_vehicle(2).is_none());
        // Ejected next to the hull's pre-reset position, never carried to the pad with it.
        let d = |p: [f32; 3]| {
            let (dx, dy) = (p[0] - veh_pos[0], p[1] - veh_pos[1]);
            sqrtf_approx(dx * dx + dy * dy)
        };
        assert!(d(w.bipeds[0].pos) < 6.0, "driver ejected at {:?}", w.bipeds[0].pos);
        assert!(d(w.bipeds[2].pos) < 6.0, "gunner ejected at {:?}", w.bipeds[2].pos);
        assert_ne!(w.vehicles[0].pos, veh_pos);
    }

    #[test]
    fn warmup_kills_never_latch_a_score_limit_win_but_live_kills_do() {
        let floor = [
            make_collision_tri([-200.0, -200.0, 0.0], [200.0, -200.0, 0.0], [200.0, 200.0, 0.0]),
            make_collision_tri([-200.0, -200.0, 0.0], [200.0, 200.0, 0.0], [-200.0, 200.0, 0.0]),
        ];
        let col = CollisionWorld::from_flat(&floor);
        for warmup in [true, false] {
            let mut w = World::new([95.0, -157.5, 1.75], 2.15);
            w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
            w.mp_config.mode = MpMode::TeamSlayer;
            w.mp_config.score_limit = 2;
            w.mp_config.team1_bots = 1;
            w.mp_config.team2_bots = 2;
            w.spawn_bloodgulch_bots();
            w.is_warmup = warmup;
            let enemy = (1..MAX_BIPEDS).find(|&i| w.bipeds[i].active && w.bipeds[i].team == 1).unwrap();
            for _ in 0..4 {
                w.bipeds[enemy].health = 0.0;
                w.record_kill_and_blood(w.player_index, enemy, col);
            }
            if warmup {
                assert_eq!(w.mp_winner, -1, "warmup must never declare a winner");
                assert_eq!(w.mp_round_end_ticks, 0);
            } else {
                assert_eq!(w.mp_winner, 0);
            }
        }
    }

    #[test]
    fn warmup_objective_captures_and_hill_time_never_win() {
        let mut w = World::new([0.0; 3], 0.0);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        w.mp_config.mode = MpMode::KingOfTheHill;
        w.mp_config.score_limit = 1;
        w.init_mp_objective();
        w.is_warmup = true;
        w.mp_objective.hill_seconds[0] = 500;
        w.step_mp_objective(MAX_BIPEDS, u64::MAX, None);
        assert_eq!(w.mp_winner, -1);
    }

    #[test]
    fn chat_toast_ring_caps_at_three_orders_oldest_first_and_expires_at_150_ticks() {
        let mut w = World::new([0.0; 3], 0.0);
        assert!(w.chat_toasts().is_empty());
        w.push_chat_toast("ALEX", "one");
        w.push_chat_toast("BOB", "two");
        w.push_chat_toast("CARA", "three");
        w.push_chat_toast("DAN", "four");
        let t = w.chat_toasts();
        assert_eq!(t.len(), MAX_CHAT_TOASTS);
        assert_eq!((t[0].sender(), t[0].text()), ("BOB", "two"));
        assert_eq!((t[2].sender(), t[2].text()), ("DAN", "four"));
        assert_eq!(t[2].alpha(), 255);
        // Stagger: age everything 100 ticks then add a fresh line.
        for _ in 0..100 {
            w.step_chat_toasts();
        }
        w.push_chat_toast("EVE", "late");
        assert_eq!(w.chat_toasts().len(), MAX_CHAT_TOASTS);
        assert_eq!(w.chat_toasts()[2].text(), "late");
        for _ in 0..49 {
            w.step_chat_toasts();
        }
        assert_eq!(w.chat_toasts().len(), 3, "old lines live through tick 149");
        assert!(w.chat_toasts()[0].alpha() < 255, "last second fades");
        w.step_chat_toasts();
        assert_eq!(w.chat_toasts().len(), 1, "the three 150-tick-old lines expire exactly at 150");
        assert_eq!(w.chat_toasts()[0].text(), "late");
        for _ in 0..150 {
            w.step_chat_toasts();
        }
        assert!(w.chat_toasts().is_empty());
    }

    #[test]
    fn chat_toast_sanitizes_and_truncates_without_heap() {
        let mut w = World::new([0.0; 3], 0.0);
        w.push_chat_toast("A-very-long-sender-name", "héllo\n wörld ".repeat(8).as_str());
        let t = w.chat_toasts()[0];
        assert_eq!(t.sender().len(), CHAT_TOAST_SENDER_LEN);
        assert_eq!(t.text().len(), CHAT_TOAST_TEXT_LEN);
        assert!(t.text().starts_with("h?llo? w?rld"));
        assert!(t.text().bytes().all(|b| (0x20..=0x7E).contains(&b)));
    }
}
