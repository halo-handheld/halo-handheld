//! Halo Handheld Firefight Mode (`#![no_std]`, zero `alloc`).
//!
//! Covenant survival waves on the enclosed **Halo (`a30`) First Structure** valley (BSP 0),
//! engineered for Halo 3: ODST / Halo: Reach Firefight parity:
//! - Natural canyon cliffs & glowing Forerunner containment barriers seal all 4 perimeter exits.
//! - Escalating Sets -> Rounds (`3/set`) -> Waves (`5/round`) -> **45s Bonus Round** (Grunt Blitz
//!   with Grunt Birthday Party, 2x score, zero life loss, +1 extra life on clear!).
//! - Escalating **Round Skulls** (Round 2: *Tough Luck*, Round 3: *Catch*, Set 2+: *Mythic*,
//!   Bonus Round: *Grunt Birthday Party*) with live AI hooks and score multipliers.
//! - **Authentic Halo Firefight Dropship Insertions & Staged Build-Up:** Covenant Spirit Dropships
//!   swoop into 3 flat valley Landing Zones, hover low, and deploy cohesive Covenant fireteams
//!   (lances) straight out of their troop bays in staged Vanguard -> Reinforcement -> Command drops!
//! - **Fort Supply Racks** (Health Packs, Sniper Rifle, Frag Grenades, Ammo) refreshed each Round.
//! - **Last-3-Hostiles Navpoint** marker + **Floating Score Popups** (pure solo Spartan survival, zero AI Marines).

use crate::ai::{ACTOR_ELITE, ACTOR_GRUNT, ACTOR_JACKAL, TEAM_COVENANT, TEAM_HUMAN};
use crate::collision::{raycast_world, CollisionWorld};
use crate::props::{SimPickup, MAX_PICKUPS};
use crate::vehicle::{VehicleKind, MAX_VEHICLES};
use crate::{Biped, WeaponKind, World, MAX_BIPEDS};
use pack_format::campaign::{Difficulty, FIREFIGHT_HALO_MISSION_ID};
use pack_format::prop_pack::{
    EQIP_SUB_AR_AMMO, EQIP_SUB_FRAG_GRENADE, EQIP_SUB_HEALTH_PACK, EQIP_SUB_PISTOL_AMMO,
};

/// Enclosed Halo (`ff_halo`) First Structure Firefight arena bounds (world units).
pub const FF_A30_X_MIN: f32 = -25.0; // Seals West cave tunnel exit
pub const FF_A30_X_MAX: f32 = 35.0;  // East cliff ridge
pub const FF_A30_Y_MIN: f32 = 13.5;  // Seals South canyon pass
pub const FF_A30_Y_MAX: f32 = 66.5;  // North canyon wall

/// Player spawn right atop the iconic Forerunner First Structure holdout fort.
pub const FF_A30_PLAYER_SPAWN: [f32; 3] = [4.80, 34.50, 63.95];
pub const FF_A30_PLAYER_YAW: f32 = 2.75; // Facing WNW across the open valley & containment barriers

/// Fort supply rack positions atop the First Structure (refreshed every Round Complete!).
/// `(is_weapon, subtype, pos, yaw)`
const FORT_SUPPLY_RACKS: [(bool, u8, [f32; 3], f32); 6] = [
    // Two Medkits on opposite sides of the upper fort platform
    (false, EQIP_SUB_HEALTH_PACK, [6.20, 32.10, 64.10], 0.40),
    (false, EQIP_SUB_HEALTH_PACK, [10.40, 37.80, 64.10], 2.10),
    // S2 AM Sniper Rifle on the NW fort overlook ledge
    (true, WeaponKind::SniperRifle as u8, [3.60, 36.40, 64.10], 2.65),
    // Frag grenades & UNSC ammo cache on the fort deck
    (false, EQIP_SUB_FRAG_GRENADE, [7.60, 33.40, 64.10], 0.80),
    (false, EQIP_SUB_AR_AMMO, [8.40, 35.60, 64.10], 1.20),
    (false, EQIP_SUB_PISTOL_AMMO, [8.90, 34.80, 64.10], 1.50),
];

/// Verified flat valley Landing Zones (LZs) inside the enclosed `ff_halo` bowl where
/// Covenant Spirit Dropships swoop in, hover ~5m above the grass, and deploy Covenant lances
/// straight out of their twin troop bays — mirroring Halo 3: ODST / Reach Firefight!
#[derive(Clone, Copy)]
struct DropshipLz {
    entry: [f32; 3],
    hover: [f32; 3],
    exit: [f32; 3],
    hover_yaw: f32,
}

const DROPSHIP_LZS: [DropshipLz; 3] = [
    // LZ 0: North-West Valley Bowl (floor z=60.20, 9/9 flat) — right in front of the First Structure!
    DropshipLz {
        entry: [-38.0, 74.0, 76.5],
        hover: [-8.5, 49.0, 65.4],
        exit: [50.0, 82.0, 86.0],
        hover_yaw: -0.75,
    },
    // LZ 1: South-West Canyon Pass (floor z=60.58, 9/9 flat) — flanks the fort from the south-west!
    DropshipLz {
        entry: [-40.0, 4.0, 77.0],
        hover: [-8.5, 22.5, 65.8],
        exit: [-44.0, 68.0, 86.0],
        hover_yaw: 0.72,
    },
    // LZ 2: North Meadow (floor z=60.19, 9/9 flat) — flanks the fort's right side!
    DropshipLz {
        entry: [-12.0, 88.0, 78.0],
        hover: [2.5, 55.5, 65.4],
        exit: [50.0, 78.0, 86.0],
        hover_yaw: -1.35,
    },
];

/// Twin troop-bay drop offsets `(dx, dy)` relative to the hovering Spirit's ground LZ so a deployed
/// fireteam fans out naturally on both sides of the ship without overlapping.
const DROPSHIP_BAY_OFFSETS: [[f32; 2]; 6] = [
    [-2.4, -1.5],
    [2.4, -1.5],
    [-2.6, 1.4],
    [2.6, 1.4],
    [-0.9, -2.5],
    [0.9, 2.5],
];

/// Cohesive Perimeter Flank Corridors (4 zones × 3 tight fireteam positions) used for secondary
/// Bonus Round Grunt Blitz rushes — always picked from the corridor farthest from the player.
const FLANK_CORRIDORS: [[([f32; 3], f32); 3]; 4] = [
    // 0: North Valley Pass
    [
        ([-6.0, 60.0, 60.15], -0.95),
        ([-10.5, 59.5, 60.30], -0.80),
        ([1.5, 56.5, 60.35], -1.25),
    ],
    // 1: West Cave Tunnel Approach
    [
        ([-20.5, 44.5, 60.50], -0.35),
        ([-19.0, 50.0, 60.80], -0.50),
        ([-18.0, 38.5, 60.40], -0.15),
    ],
    // 2: South Canyon Pass
    [
        ([-11.0, 17.5, 60.75], 0.65),
        ([-7.5, 20.5, 60.65], 0.75),
        ([-14.5, 19.5, 61.10], 0.55),
    ],
    // 3: East Cliff Ridge
    [
        ([23.5, 40.5, 61.65], 3.10),
        ([25.0, 38.0, 62.50], 3.00),
        ([20.5, 42.5, 61.10], 3.20),
    ],
];

/// Hard concurrency cap on live Covenant enemies so PSP-3000 stays locked at 30 FPS.
pub const FF_MAX_CONCURRENT_ENEMIES: usize = 10;
pub const FF_WAVES_PER_ROUND: u8 = 5;
pub const FF_ROUNDS_PER_SET: u8 = 3;
/// 45-second End-of-Set Bonus Round (30 Hz).
pub const FF_BONUS_ROUND_TICKS: u16 = 45 * 30;

/// Escalating ODST / Reach Firefight Skulls bitmask.
pub const FF_SKULL_TOUGH_LUCK: u8 = 1 << 0;     // Round 2+: aggressive evades & dives
pub const FF_SKULL_CATCH: u8 = 1 << 1;          // Round 3+: frequent Covenant plasma grenades
pub const FF_SKULL_MYTHIC: u8 = 1 << 2;         // Set 2+: +35% enemy shields & health
pub const FF_SKULL_GRUNT_BIRTHDAY: u8 = 1 << 3; // Bonus Round: Grunt headshot plasma burst + +200 pts!

pub const FF_BANNER_NONE: u8 = 0;
pub const FF_BANNER_WAVE_START: u8 = 1;
pub const FF_BANNER_WAVE_CLEAR: u8 = 2;
pub const FF_BANNER_ROUND_COMPLETE: u8 = 3;
pub const FF_BANNER_SET_COMPLETE: u8 = 4;
pub const FF_BANNER_LAST_LIFE: u8 = 5;
pub const FF_BANNER_GAME_OVER: u8 = 6;
pub const FF_BANNER_REINFORCEMENTS: u8 = 7;
pub const FF_BANNER_BONUS_ROUND: u8 = 8;
pub const FF_BANNER_BONUS_COMPLETE: u8 = 9;
pub const FF_BANNER_SKULL_TOUGH_LUCK: u8 = 10;
pub const FF_BANNER_SKULL_CATCH: u8 = 11;
pub const FF_BANNER_SKULL_MYTHIC: u8 = 12;

/// Floating score-feed popup entry (`+250 ELITE`, `+50 HEADSHOT`, etc.).
pub const FF_POPUP_GRUNT: u8 = 1;
pub const FF_POPUP_JACKAL: u8 = 2;
pub const FF_POPUP_ELITE: u8 = 3;
pub const FF_POPUP_HEADSHOT: u8 = 4;
pub const FF_POPUP_BIRTHDAY: u8 = 5;
pub const FF_POPUP_WAVE_CLEAR: u8 = 6;
pub const FF_POPUP_ROUND_CLEAR: u8 = 7;
pub const FF_POPUP_BONUS_CLEAR: u8 = 8;

pub const MAX_FF_POPUPS: usize = 3;

#[derive(Clone, Copy, Debug)]
pub struct FirefightPopup {
    pub kind: u8,
    pub ttl_ticks: u8,
    pub points: u16,
}

impl FirefightPopup {
    pub const EMPTY: Self = Self {
        kind: 0,
        ttl_ticks: 0,
        points: 0,
    };
}

#[derive(Clone, Copy, Debug)]
pub struct FirefightState {
    pub active: bool,
    pub set: u8,
    pub round: u8,
    pub wave: u8,
    pub total_waves_cleared: u16,
    pub lives: u8,
    pub score: u32,
    pub kills: u16,
    pub headshots: u16,
    pub wave_total: u8,
    pub wave_spawned: u8,
    pub alive_enemies: u8,
    pub spawn_cooldown: u16,
    pub intermission_ticks: u16,
    pub banner_kind: u8,
    pub banner_ticks: u16,
    pub boundary_warn_ticks: u16,
    pub game_over: bool,
    pub spawn_cursor: u8,
    /// Active ODST/Reach Skull bitmask (`FF_SKULL_*`).
    pub skulls: u8,
    /// True during the 45-second End-of-Set Bonus Round (Grunt Blitz, zero life loss).
    pub bonus_round: bool,
    pub bonus_ticks: u16,
    /// Active Covenant Spirit Dropship vehicle index (`-1` if none in sky).
    pub dropship_idx: i8,
    /// `0=idle, 1=inbound, 2=hover_drop, 3=departing`
    pub dropship_phase: u8,
    pub dropship_timer: u16,
    /// Active Landing Zone index into `DROPSHIP_LZS` (`0..3`) & previous LZ to rotate flanks.
    pub dropship_lz_idx: u8,
    pub last_lz_idx: u8,
    /// Number of Covenant currently aboard the inbound/hovering Spirit waiting to jump out.
    pub dropship_cargo: u8,
    /// Counter of enemies dropped so far during the current hover (selects twin bay offsets).
    pub dropship_bay_cursor: u8,
    /// Sub-wave stage within the current wave (`0=Vanguard, 1=Reinforcements, 2+=Command Drop`).
    pub wave_drop_stage: u8,
    /// Floating HUD score popup ring (`+250 ELITE`, `+50 HEADSHOT`, etc.).
    pub popups: [FirefightPopup; MAX_FF_POPUPS],
}

impl FirefightState {
    pub const EMPTY: Self = Self {
        active: false,
        set: 1,
        round: 1,
        wave: 1,
        total_waves_cleared: 0,
        lives: 5,
        score: 0,
        kills: 0,
        headshots: 0,
        wave_total: 0,
        wave_spawned: 0,
        alive_enemies: 0,
        spawn_cooldown: 0,
        intermission_ticks: 0,
        banner_kind: FF_BANNER_NONE,
        banner_ticks: 0,
        boundary_warn_ticks: 0,
        game_over: false,
        spawn_cursor: 0,
        skulls: 0,
        bonus_round: false,
        bonus_ticks: 0,
        dropship_idx: -1,
        dropship_phase: 0,
        dropship_timer: 0,
        dropship_lz_idx: 0,
        last_lz_idx: 255,
        dropship_cargo: 0,
        dropship_bay_cursor: 0,
        wave_drop_stage: 0,
        popups: [FirefightPopup::EMPTY; MAX_FF_POPUPS],
    };

    #[inline]
    pub fn trigger_banner(&mut self, kind: u8, ticks: u16) {
        self.banner_kind = kind;
        self.banner_ticks = ticks;
    }

    #[inline]
    pub fn push_popup(&mut self, kind: u8, points: u16) {
        for i in (1..MAX_FF_POPUPS).rev() {
            self.popups[i] = self.popups[i - 1];
        }
        self.popups[0] = FirefightPopup {
            kind,
            ttl_ticks: 68,
            points,
        };
    }

    #[inline]
    pub fn has_skull(&self, bit: u8) -> bool {
        self.active && (self.skulls & bit) != 0
    }

    /// Compute active escalating ODST/Reach Skulls for `(set, round, bonus_round)`.
    #[inline]
    pub fn skulls_for(set: u8, round: u8, bonus_round: bool) -> u8 {
        let mut s = 0u8;
        if round >= 2 || set >= 2 {
            s |= FF_SKULL_TOUGH_LUCK;
        }
        if round >= 3 || set >= 2 {
            s |= FF_SKULL_CATCH;
        }
        if set >= 2 {
            s |= FF_SKULL_MYTHIC;
        }
        if bonus_round {
            s |= FF_SKULL_GRUNT_BIRTHDAY;
        }
        s
    }

    /// Score multiplier quarter-steps (`4 = 1.00x`, `5 = 1.25x`, `6 = 1.50x`, `8 = 2.00x`).
    #[inline]
    pub fn skull_score_quarters(&self) -> u32 {
        let mut q = 4u32;
        if (self.skulls & FF_SKULL_TOUGH_LUCK) != 0 { q += 1; }
        if (self.skulls & FF_SKULL_CATCH) != 0 { q += 1; }
        if (self.skulls & FF_SKULL_MYTHIC) != 0 { q += 2; }
        if self.bonus_round { q *= 2; }
        q
    }

    #[inline]
    pub fn remaining_enemies(&self) -> u8 {
        self.alive_enemies
            .saturating_add(self.wave_total.saturating_sub(self.wave_spawned))
    }

    #[inline]
    pub fn starting_lives(diff: Difficulty) -> u8 {
        match diff {
            Difficulty::Easy => 7,
            Difficulty::Normal => 5,
            Difficulty::Heroic => 4,
            Difficulty::Legendary => 3,
        }
    }

    /// Total Covenant count for a given `(set, round, wave)`.
    pub fn wave_enemy_count(set: u8, round: u8, wave: u8) -> u8 {
        let base: u16 = match wave {
            1 => 6,
            2 => 8,
            3 => 10,
            4 => 12,
            _ => 14,
        };
        let extra = ((set.saturating_sub(1) as u16) * 4) + ((round.saturating_sub(1) as u16) * 2);
        (base + extra).min(24) as u8
    }

    /// Squad cargo size carried by a single Covenant Spirit Dropship insertion for `(wave, drop_stage)`.
    /// Mirrors Halo 3: ODST / Reach Firefight: cohesive 4-6 enemy Covenant lances per drop!
    pub fn dropship_squad_size(wave: u8, drop_stage: u8) -> u8 {
        match (wave, drop_stage) {
            (1, _) => 6,      // Wave 1: single 6-enemy Scout Vanguard lance
            (2, 0) => 4,      // Wave 2 Drop 1: 4 Grunt/Jackal probe -> Drop 2: Elite Minor lance
            (2, _) => 4,
            (3, _) => 5,      // Wave 3: two 5-enemy Combined Assault lances
            (4, 0) => 4,      // Wave 4: Jackal phalanx -> Crimson Major -> Final Major push
            (4, _) => 4,
            (_, 0) => 5,      // Wave 5 Finale: Assault -> Heavy Majors -> Gold Zealot Command Drop
            (_, 1) => 5,
            _ => 5,
        }
    }

    /// Choose `(actor_kind, weapon_kind, shield_mult, armor_tint)` for a Covenant trooper inside
    /// `drop_stage` (`0=Vanguard, 1=Reinforcements, 2+=Finale Command Drop`), `slot` (`0..5`).
    /// Builds up authentically like Halo 3: ODST / Reach Firefight!
    fn pick_enemy_archetype(
        set: u8,
        round: u8,
        wave: u8,
        drop_stage: u8,
        slot: u8,
        bonus_round: bool,
    ) -> (u8, u8, f32, u8) {
        if bonus_round {
            // Iconic ODST/Reach Bonus Round: endless Grunt Blitz with Needlers & Plasma Pistols!
            let wk = if slot % 3 == 0 { WeaponKind::Needler as u8 } else { WeaponKind::PlasmaPistol as u8 };
            return (ACTOR_GRUNT, wk, 1.0, 0);
        }
        let tier = (set.saturating_sub(1) * 3 + round.saturating_sub(1)) as f32;
        let shield_mult = (1.0 + tier * 0.15).min(2.2);
        let higher_round = round >= 2 || set >= 2;
        match wave {
            1 => {
                // Wave 1 (Scout Vanguard): Grunts + Jackal scouts (Elite Minor joins on Round 2+!)
                if higher_round && slot == 0 {
                    (ACTOR_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult, 0)
                } else if slot % 3 == 2 {
                    (ACTOR_JACKAL, WeaponKind::PlasmaPistol as u8, shield_mult, 0)
                } else {
                    let wk = if slot % 4 == 1 { WeaponKind::Needler as u8 } else { WeaponKind::PlasmaPistol as u8 };
                    (ACTOR_GRUNT, wk, 1.0, 0)
                }
            }
            2 => {
                // Wave 2 (Skirmish Line): Drop 1 = Grunt/Jackal probe; Drop 2+ = first Elite Minor lance!
                if drop_stage == 0 {
                    if slot % 2 == 1 {
                        (ACTOR_JACKAL, WeaponKind::PlasmaPistol as u8, shield_mult, 0)
                    } else {
                        (ACTOR_GRUNT, WeaponKind::PlasmaPistol as u8, 1.0, 0)
                    }
                } else {
                    match slot {
                        0 => (ACTOR_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult, 0),
                        1 => (ACTOR_JACKAL, WeaponKind::PlasmaPistol as u8, shield_mult, 0),
                        _ => (ACTOR_GRUNT, if slot % 2 == 0 { WeaponKind::Needler as u8 } else { WeaponKind::PlasmaPistol as u8 }, 1.0, 0),
                    }
                }
            }
            3 => {
                // Wave 3 (Combined Assault): Drop 1 = 1 Elite + mixed; Drop 2+ = twin Elites + heavy escort!
                if drop_stage == 0 {
                    match slot {
                        0 => (ACTOR_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult, 0),
                        1 | 2 => (ACTOR_JACKAL, WeaponKind::PlasmaPistol as u8, shield_mult, 0),
                        _ => (ACTOR_GRUNT, WeaponKind::PlasmaPistol as u8, 1.0, 0),
                    }
                } else {
                    match slot {
                        0 | 1 => (ACTOR_ELITE, if slot == 0 { WeaponKind::PlasmaRifle as u8 } else { WeaponKind::Needler as u8 }, shield_mult * 1.1, if higher_round && slot == 0 { 1 } else { 0 }),
                        2 => (ACTOR_JACKAL, WeaponKind::PlasmaPistol as u8, shield_mult, 0),
                        _ => (ACTOR_GRUNT, WeaponKind::Needler as u8, 1.0, 0),
                    }
                }
            }
            4 => {
                // Wave 4 (Heavy Phalanx): Drop 1 = Jackal shield wall; Drop 2+ = Crimson Elite Majors!
                match drop_stage {
                    0 => match slot {
                        0 | 1 | 2 => (ACTOR_JACKAL, WeaponKind::PlasmaPistol as u8, shield_mult * 1.1, 0),
                        _ => (ACTOR_GRUNT, WeaponKind::Needler as u8, 1.0, 0),
                    },
                    1 => match slot {
                        0 => (ACTOR_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult * 1.25, 1), // Crimson Major
                        1 => (ACTOR_JACKAL, WeaponKind::PlasmaPistol as u8, shield_mult * 1.1, 0),
                        _ => (ACTOR_GRUNT, WeaponKind::Needler as u8, 1.0, 0),
                    },
                    _ => match slot {
                        0 | 1 => (ACTOR_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult * 1.25, 1),
                        _ => (ACTOR_GRUNT, WeaponKind::Needler as u8, 1.0, 0),
                    },
                }
            }
            _ => {
                // Wave 5 (Commander Finale): Escalates to a Gold Zealot Commander + Crimson Major on the final Command Drop!
                match drop_stage {
                    0 => match slot {
                        0 => (ACTOR_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult * 1.1, 0),
                        1 | 2 => (ACTOR_JACKAL, WeaponKind::PlasmaPistol as u8, shield_mult * 1.15, 0),
                        _ => (ACTOR_GRUNT, WeaponKind::Needler as u8, 1.0, 0),
                    },
                    1 => match slot {
                        0 | 1 => (ACTOR_ELITE, if slot == 0 { WeaponKind::PlasmaRifle as u8 } else { WeaponKind::Needler as u8 }, shield_mult * 1.3, 1), // Crimson Majors
                        2 => (ACTOR_JACKAL, WeaponKind::PlasmaPistol as u8, shield_mult * 1.15, 0),
                        _ => (ACTOR_GRUNT, WeaponKind::Needler as u8, 1.0, 0),
                    },
                    _ => match slot {
                        0 => (ACTOR_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult * 1.65, 4), // Gold Zealot Commander!
                        1 => (ACTOR_ELITE, WeaponKind::Needler as u8, shield_mult * 1.35, 1),     // Crimson Major Bodyguard
                        2 => (ACTOR_JACKAL, WeaponKind::PlasmaPistol as u8, shield_mult * 1.2, 0),
                        _ => (ACTOR_GRUNT, WeaponKind::Needler as u8, 1.0, 0),
                    },
                }
            }
        }
    }
}

pub fn firefight_banner_text(kind: u8) -> &'static str {
    match kind {
        FF_BANNER_WAVE_START => "COVENANT WAVE INBOUND",
        FF_BANNER_WAVE_CLEAR => "WAVE CLEARED",
        FF_BANNER_ROUND_COMPLETE => "ROUND COMPLETE  +1 LIFE",
        FF_BANNER_SET_COMPLETE => "SET COMPLETE  +1 LIFE",
        FF_BANNER_LAST_LIFE => "FINAL LIFE",
        FF_BANNER_GAME_OVER => "GAME OVER",
        FF_BANNER_REINFORCEMENTS => "REINFORCEMENTS ARRIVED",
        FF_BANNER_BONUS_ROUND => "BONUS ROUND - GRUNT BLITZ (2X)",
        FF_BANNER_BONUS_COMPLETE => "BONUS COMPLETE  +1 LIFE",
        FF_BANNER_SKULL_TOUGH_LUCK => "SKULL ON: TOUGH LUCK",
        FF_BANNER_SKULL_CATCH => "SKULL ON: CATCH",
        FF_BANNER_SKULL_MYTHIC => "SKULL ON: MYTHIC",
        _ => "",
    }
}

pub fn firefight_popup_label(kind: u8) -> &'static str {
    match kind {
        FF_POPUP_GRUNT => "GRUNT",
        FF_POPUP_JACKAL => "JACKAL",
        FF_POPUP_ELITE => "ELITE",
        FF_POPUP_HEADSHOT => "HEADSHOT",
        FF_POPUP_BIRTHDAY => "BIRTHDAY!",
        FF_POPUP_WAVE_CLEAR => "WAVE CLEAR",
        FF_POPUP_ROUND_CLEAR => "ROUND CLEAR",
        FF_POPUP_BONUS_CLEAR => "BONUS CLEAR",
        _ => "",
    }
}

fn snap_to_floor(mut pos: [f32; 3], col: Option<CollisionWorld<'_>>) -> [f32; 3] {
    if let Some(c) = col {
        if let Some(hit) = raycast_world([pos[0], pos[1], pos[2] + 2.0], [0.0, 0.0, -1.0], 6.0, c) {
            if hit.normal[2].abs() >= 0.45 {
                pos[2] = hit.point[2] + 0.04;
            }
        }
    }
    pos
}

impl World {
    /// Initialize standalone Covenant Firefight on the sliced Halo (`ff_halo`) arena.
    /// Zero campaign scripts, zero Cortana dialog, zero AI soldiers (1:1 Xbox ODST / Reach Firefight!).
    pub fn init_a30_firefight(&mut self, difficulty: Difficulty, col: Option<CollisionWorld<'_>>) {
        self.difficulty = difficulty;
        self.script_vm.mission_id = FIREFIGHT_HALO_MISSION_ID;
        self.script_vm.current_bsp = 0;
        self.script_vm.banner_kind = 0;
        self.script_vm.banner_ticks = 0;
        self.hs_vm.loaded = false;
        self.hs_vm.cinematic_active = false;
        self.hs_vm.camera_control = false;
        self.hs_vm.letterbox = false;
        self.script_vm.cutscene.active = false;
        // Silence any campaign audio flags so Cortana / campaign cues can never fire
        self.audio_queue.dialog_intro_played = true;
        self.audio_queue.dialog_combat_played = true;

        // Clear all non-player bipeds, AI & vehicles cleanly (NO friendly Marines/soldiers!)
        for i in 1..MAX_BIPEDS {
            self.bipeds[i] = Biped::EMPTY;
            self.ai[i] = crate::ai::AiState::EMPTY;
        }
        for v in &mut self.vehicles {
            *v = crate::vehicle::Vehicle::EMPTY;
        }
        for pk in &mut self.pickups {
            *pk = SimPickup::EMPTY;
        }

        let ppos = snap_to_floor(FF_A30_PLAYER_SPAWN, col);
        self.spawn_pos = ppos;
        self.spawn_facing = FF_A30_PLAYER_YAW;
        self.player_index = 0;
        self.bipeds[0] = Biped::human(ppos, FF_A30_PLAYER_YAW);
        self.bipeds[0].team = TEAM_HUMAN;
        self.bipeds[0].active_weapon = 0;
        self.bipeds[0].grenades = 2;
        self.bipeds[0].plasma_grenades = 2;
        self.fp_weapon = crate::fp_weapon::FpWeaponController::new(WeaponKind::AssaultRifle);
        self.death_cam_ticks = 0;
        self.respawn_timer = 0;
        self.pending_death_revert = false;
        self.mp_life_streak = 0;
        self.mp_multikill_count = 0;
        self.mp_multikill_timer = 0;
        self.mp_first_strike_awarded = false;
        self.mp_medals = [crate::MpMedalEvent::EMPTY; crate::MAX_MP_MEDALS];

        let wave1_total = FirefightState::wave_enemy_count(1, 1, 1);
        self.firefight = FirefightState {
            active: true,
            set: 1,
            round: 1,
            wave: 1,
            total_waves_cleared: 0,
            lives: FirefightState::starting_lives(difficulty),
            score: 0,
            kills: 0,
            headshots: 0,
            wave_total: wave1_total,
            wave_spawned: 0,
            alive_enemies: 0,
            spawn_cooldown: 0,
            intermission_ticks: 0,
            banner_kind: FF_BANNER_WAVE_START,
            banner_ticks: 110,
            boundary_warn_ticks: 0,
            game_over: false,
            spawn_cursor: 0,
            skulls: FirefightState::skulls_for(1, 1, false),
            bonus_round: false,
            bonus_ticks: 0,
            dropship_idx: -1,
            dropship_phase: 0,
            dropship_timer: 0,
            dropship_lz_idx: 0,
            last_lz_idx: 255,
            dropship_cargo: 0,
            dropship_bay_cursor: 0,
            wave_drop_stage: 0,
            popups: [FirefightPopup::EMPTY; MAX_FF_POPUPS],
        };

        // Place Fort Supply Racks (Medkits, Sniper Rifle, Frag Grenades, Ammo) & launch Wave 1 Spirit Dropship onto LZ0!
        self.refresh_firefight_fort_pickups(col);
        self.refill_firefight_supplies();
        let cargo = FirefightState::dropship_squad_size(1, 0).min(wave1_total);
        self.launch_firefight_dropship_squad(cargo, Some(0), false);
        self.audio_queue.push_2d(pack_format::SoundId::TeleporterActivate, 0.65);
    }

    /// Resolve the loaded `props.hpak` 3P model index for a Firefight fort supply rack item.
    fn lookup_pickup_model_idx(&self, is_weapon: bool, subtype: u8) -> u16 {
        if is_weapon {
            match subtype {
                0 => self.pickup_model_idx[0],
                1 => self.pickup_model_idx[1],
                2 => self.pickup_model_idx[2],
                3 => self.pickup_model_idx[3],
                4 => self.sniper_model_idx,
                5 => self.needler_model_idx,
                6 => self.rocket_model_idx,
                7 => self.shotgun_model_idx,
                _ => u16::MAX,
            }
        } else {
            match subtype {
                EQIP_SUB_HEALTH_PACK => self.pickup_model_idx[4],
                EQIP_SUB_FRAG_GRENADE => self.pickup_model_idx[6],
                EQIP_SUB_AR_AMMO => self.pickup_model_idx[7],
                EQIP_SUB_PISTOL_AMMO => self.pickup_model_idx[8],
                _ => u16::MAX,
            }
        }
    }

    /// Spawn/refresh authentic ODST/Reach fort supplies (2× Health Packs, Sniper Rifle, Frag Grenades, Ammo).
    pub fn refresh_firefight_fort_pickups(&mut self, col: Option<CollisionWorld<'_>>) {
        for &(is_weapon, subtype, raw_pos, yaw) in &FORT_SUPPLY_RACKS {
            let pos = snap_to_floor(raw_pos, col);
            let mid = self.lookup_pickup_model_idx(is_weapon, subtype);
            let (loaded, reserve) = if is_weapon {
                match subtype {
                    4 => (4, 16), // Sniper Rifle
                    _ => (60, 180),
                }
            } else {
                match subtype {
                    EQIP_SUB_AR_AMMO => (0, 60),
                    EQIP_SUB_PISTOL_AMMO => (0, 24),
                    EQIP_SUB_FRAG_GRENADE => (0, 1),
                    _ => (0, 0),
                }
            };

            // Reuse an existing fort supply slot at this position if already placed
            let mut updated = false;
            for pk in &mut self.pickups {
                let dx = pk.spawn_pos[0] - pos[0];
                let dy = pk.spawn_pos[1] - pos[1];
                if pk.is_weapon == is_weapon && pk.subtype == subtype && dx * dx + dy * dy < 1.2 * 1.2 {
                    pk.active = true;
                    pk.pos = pos;
                    pk.spawn_pos = pos;
                    pk.yaw = yaw;
                    pk.model_index = mid;
                    pk.ammo_loaded = loaded;
                    pk.ammo_reserve = reserve;
                    pk.respawn_ticks = 0;
                    pk.grounded = true;
                    updated = true;
                    break;
                }
            }
            if updated {
                continue;
            }
            // Otherwise claim an inactive pickup slot
            for i in 0..MAX_PICKUPS {
                if !self.pickups[i].active {
                    self.pickups[i] = SimPickup {
                        active: true,
                        is_weapon,
                        subtype,
                        model_index: mid,
                        bsp_mask: 0x0001, // BSP 0
                        pos,
                        spawn_pos: pos,
                        yaw,
                        ammo_loaded: loaded,
                        ammo_reserve: reserve,
                        is_dynamic_drop: false,
                        respawn_ticks: 0,
                        grounded: true,
                    };
                    break;
                }
            }
        }
    }

    /// Pick a verified flat valley Landing Zone rotated away from `last_lz_idx` and far from the player.
    fn pick_dropship_lz(&self, force_lz: Option<u8>) -> usize {
        if let Some(lz) = force_lz {
            return (lz as usize) % DROPSHIP_LZS.len();
        }
        let ppos = self.bipeds[self.player_index].pos;
        let mut best_idx = ((self.firefight.last_lz_idx.wrapping_add(1)) as usize) % DROPSHIP_LZS.len();
        let mut best_score = -1.0f32;
        for (i, lz) in DROPSHIP_LZS.iter().enumerate() {
            if i as u8 == self.firefight.last_lz_idx {
                continue; // Always rotate LZs between consecutive drops like ODST / Reach!
            }
            let dx = lz.hover[0] - ppos[0];
            let dy = lz.hover[1] - ppos[1];
            let d2 = dx * dx + dy * dy;
            // Mild preference for far LZs (>=14 wu) while rotating cleanly across waves
            let score = d2 + if i == (self.firefight.spawn_cursor as usize % DROPSHIP_LZS.len()) { 25.0 } else { 0.0 };
            if score > best_score {
                best_score = score;
                best_idx = i;
            }
        }
        best_idx
    }

    /// Launch a Covenant Spirit Dropship carrying `cargo` Covenant troopers into one of the 3 valley LZs.
    /// During Phase 2 (`hover_drop`), the Spirit deploys its onboard Covenant fireteam straight out of
    /// its twin troop bays onto the flat valley grass below before banking out over the canyon ridge!
    pub fn launch_firefight_dropship_squad(
        &mut self,
        cargo: u8,
        force_lz: Option<u8>,
        announce_reinforcements: bool,
    ) {
        if self.firefight.dropship_idx >= 0 {
            let prev = self.firefight.dropship_idx as usize;
            if prev < MAX_VEHICLES && self.vehicles[prev].kind == VehicleKind::CovenantDropship {
                self.vehicles[prev] = crate::vehicle::Vehicle::EMPTY;
            }
            self.firefight.dropship_idx = -1;
            self.firefight.dropship_phase = 0;
        }
        let lz_idx = self.pick_dropship_lz(force_lz);
        let lz = DROPSHIP_LZS[lz_idx];
        let dx = lz.hover[0] - lz.entry[0];
        let dy = lz.hover[1] - lz.entry[1];
        let start_yaw = crate::lib_atan2(dy, dx);
        if let Ok(vi) = self.spawn_vehicle(VehicleKind::CovenantDropship, lz.entry, start_yaw) {
            self.vehicles[vi].has_waypoint = false; // Driven directly by Firefight insertion spline
            self.vehicles[vi].vel = [0.0; 3];
            self.firefight.dropship_idx = vi as i8;
            self.firefight.dropship_phase = 1; // inbound
            self.firefight.dropship_timer = 0;
            self.firefight.dropship_lz_idx = lz_idx as u8;
            self.firefight.last_lz_idx = lz_idx as u8;
            self.firefight.dropship_cargo = cargo;
            self.firefight.dropship_bay_cursor = 0;
            self.firefight.spawn_cooldown = 0;
            if announce_reinforcements {
                self.firefight.trigger_banner(FF_BANNER_REINFORCEMENTS, 95);
                self.audio_queue.push_2d(pack_format::SoundId::TeleporterActivate, 0.55);
            }
        }
    }

    /// Animate the Covenant Spirit Dropship: Inbound -> Low Hover & Troop-Bay Deployment -> Bank-Out Departure.
    fn step_firefight_dropship(&mut self, col: CollisionWorld<'_>, alive_enemies: &mut usize) {
        let di = self.firefight.dropship_idx;
        if di < 0 || (di as usize) >= MAX_VEHICLES {
            return;
        }
        let vi = di as usize;
        if !self.vehicles[vi].active || self.vehicles[vi].kind != VehicleKind::CovenantDropship {
            self.firefight.dropship_idx = -1;
            self.firefight.dropship_phase = 0;
            self.firefight.dropship_cargo = 0;
            return;
        }
        self.firefight.dropship_timer = self.firefight.dropship_timer.saturating_add(1);
        let t = self.firefight.dropship_timer;
        let lz = DROPSHIP_LZS[(self.firefight.dropship_lz_idx as usize) % DROPSHIP_LZS.len()];
        let target = match self.firefight.dropship_phase {
            1 => {
                // Inbound swoop from canyon ridge down to LZ hover (~2.4s or arrival within 1.8 wu)
                let vp = self.vehicles[vi].pos;
                let rx = lz.hover[0] - vp[0];
                let ry = lz.hover[1] - vp[1];
                let rz = lz.hover[2] - vp[2];
                if t >= 72 || (rx * rx + ry * ry + rz * rz) < 1.8 * 1.8 {
                    self.firefight.dropship_phase = 2;
                    self.firefight.dropship_timer = 0;
                    self.firefight.spawn_cooldown = 4; // First troopers jump immediately on hover!
                }
                lz.hover
            }
            2 => {
                // Hover low over LZ & deploy onboard Covenant fireteam straight out of twin troop bays!
                if self.firefight.bonus_round {
                    // Bonus Round: stay on station pouring out Grunts until Bonus Round ends!
                    if self.firefight.spawn_cooldown > 0 {
                        self.firefight.spawn_cooldown -= 1;
                    } else if *alive_enemies < 9 {
                        let bay = (self.firefight.dropship_bay_cursor as usize) % DROPSHIP_BAY_OFFSETS.len();
                        let off = DROPSHIP_BAY_OFFSETS[bay];
                        let drop_xy = [lz.hover[0] + off[0], lz.hover[1] + off[1], lz.hover[2] - 4.8];
                        if self.spawn_firefight_enemy_at(col, drop_xy, lz.hover_yaw, true, self.firefight.dropship_bay_cursor) {
                            *alive_enemies += 1;
                            self.firefight.dropship_bay_cursor = self.firefight.dropship_bay_cursor.wrapping_add(1);
                            self.firefight.spawn_cooldown = 16;
                        } else {
                            self.firefight.spawn_cooldown = 12;
                        }
                    }
                } else if self.firefight.dropship_cargo > 0 {
                    if self.firefight.spawn_cooldown > 0 {
                        self.firefight.spawn_cooldown -= 1;
                    } else if *alive_enemies < FF_MAX_CONCURRENT_ENEMIES
                        && self.firefight.wave_spawned < self.firefight.wave_total
                    {
                        let slot = self.firefight.dropship_bay_cursor;
                        let off = DROPSHIP_BAY_OFFSETS[(slot as usize) % DROPSHIP_BAY_OFFSETS.len()];
                        let drop_xy = [lz.hover[0] + off[0], lz.hover[1] + off[1], lz.hover[2] - 4.8];
                        if self.spawn_firefight_enemy_at(col, drop_xy, lz.hover_yaw, true, slot) {
                            *alive_enemies += 1;
                            self.firefight.dropship_cargo = self.firefight.dropship_cargo.saturating_sub(1);
                            self.firefight.dropship_bay_cursor = self.firefight.dropship_bay_cursor.saturating_add(1);
                            self.firefight.spawn_cooldown = 6; // Crisp 0.2s twin-bay drop rhythm!
                            if self.firefight.dropship_cargo == 0 {
                                self.firefight.dropship_timer = 0; // Start 0.8s post-drop hold before departure
                            }
                        } else {
                            self.firefight.spawn_cooldown = 10;
                        }
                    } else if self.firefight.wave_spawned >= self.firefight.wave_total {
                        self.firefight.dropship_cargo = 0;
                        self.firefight.dropship_timer = 0;
                    }
                } else if t >= 36 {
                    // Squad deployed & cleared underneath (~1.2s hold) -> lift off slowly & depart over canyon rim!
                    self.firefight.dropship_phase = 3;
                    self.firefight.dropship_timer = 0;
                    self.firefight.wave_drop_stage = self.firefight.wave_drop_stage.saturating_add(1);
                }
                [lz.hover[0], lz.hover[1], lz.hover[2] + crate::sim_sin_cos((t as f32) * 0.08).0 * 0.24]
            }
            _ => {
                // Majestic slow Spirit lift-off & cruise out over the far canyon ridge (~12-14s total):
                // first 1.5s rises gently straight up from the LZ, then glides slowly away to `lz.exit`.
                let vp = self.vehicles[vi].pos;
                let ex = lz.exit[0] - vp[0];
                let ey = lz.exit[1] - vp[1];
                let ez = lz.exit[2] - vp[2];
                if t >= 420 || (ex * ex + ey * ey + ez * ez) < 3.5 * 3.5 {
                    self.vehicles[vi] = crate::vehicle::Vehicle::EMPTY;
                    self.firefight.dropship_idx = -1;
                    self.firefight.dropship_phase = 0;
                    return;
                }
                if t < 45 {
                    [lz.hover[0], lz.hover[1], lz.hover[2] + 4.5]
                } else {
                    lz.exit
                }
            }
        };

        let v = &mut self.vehicles[vi];
        let dx = target[0] - v.pos[0];
        let dy = target[1] - v.pos[1];
        let dz = target[2] - v.pos[2];
        let dist = crate::sqrtf_approx(dx * dx + dy * dy + dz * dz);
        let departing = self.firefight.dropship_phase == 3;
        let max_spd = match self.firefight.dropship_phase {
            1 => 14.5,
            2 => 2.6,
            _ => {
                // Smooth heavy-cruiser acceleration ramp: 0.6 -> 2.2 wu/s during lift-off,
                // then gradually eases up to a slow 5.2 wu/s departure cruise!
                if t < 45 {
                    0.6 + (t as f32 / 45.0) * 1.6
                } else {
                    let cruise_f = ((t - 45) as f32 / 105.0).clamp(0.0, 1.0);
                    2.2 + cruise_f * 3.0
                }
            }
        };
        if dist > 0.25 {
            let spd = (dist * if departing { 0.85 } else { 1.65 }).min(max_spd);
            let inv = 1.0 / dist;
            let want_vel = [dx * inv * spd, dy * inv * spd, dz * inv * spd];
            if departing {
                // Heavy inertia easing so liftoff & turn-out feel weighty with zero sudden lurch
                v.vel[0] += (want_vel[0] - v.vel[0]) * 0.06;
                v.vel[1] += (want_vel[1] - v.vel[1]) * 0.06;
                v.vel[2] += (want_vel[2] - v.vel[2]) * 0.06;
            } else {
                v.vel = want_vel;
            }
            v.pos[0] += v.vel[0] * crate::DT;
            v.pos[1] += v.vel[1] * crate::DT;
            v.pos[2] += v.vel[2] * crate::DT;
            if self.firefight.dropship_phase == 1 {
                let want_yaw = crate::lib_atan2(dy, dx);
                let mut dyaw = want_yaw - v.yaw;
                while dyaw > core::f32::consts::PI { dyaw -= core::f32::consts::TAU; }
                while dyaw < -core::f32::consts::PI { dyaw += core::f32::consts::TAU; }
                v.yaw += dyaw * 0.10;
                v.roll = (dyaw * 0.45).clamp(-0.32, 0.32);
            } else if departing {
                // Slowly pivot nose toward the canyon exit during lift-off & cruise
                let ex = lz.exit[0] - v.pos[0];
                let ey = lz.exit[1] - v.pos[1];
                let want_yaw = crate::lib_atan2(ey, ex);
                let mut dyaw = want_yaw - v.yaw;
                while dyaw > core::f32::consts::PI { dyaw -= core::f32::consts::TAU; }
                while dyaw < -core::f32::consts::PI { dyaw += core::f32::consts::TAU; }
                v.yaw += dyaw * 0.032;
                v.roll = (dyaw * 0.22).clamp(-0.18, 0.18);
            } else {
                // Align cleanly toward the First Structure fort while hovering
                let mut dyaw = lz.hover_yaw - v.yaw;
                while dyaw > core::f32::consts::PI { dyaw -= core::f32::consts::TAU; }
                while dyaw < -core::f32::consts::PI { dyaw += core::f32::consts::TAU; }
                v.yaw += dyaw * 0.08;
                v.roll *= 0.90;
            }
            v.pitch = (v.vel[2] * 0.030).clamp(-0.16, 0.16);
        } else {
            v.vel = [0.0; 3];
            v.roll *= 0.88;
            v.pitch *= 0.88;
        }
    }

    /// ODST / Reach Last-3-Hostiles navpoint: returns head position of nearest living Covenant
    /// when `<= 3` enemies remain so players never hunt stragglers behind rocks!
    pub fn firefight_straggler_target(&self) -> Option<[f32; 3]> {
        if !self.firefight.active
            || self.firefight.game_over
            || self.firefight.intermission_ticks > 0
            || self.firefight.bonus_round
            || self.firefight.remaining_enemies() == 0
            || self.firefight.remaining_enemies() > 3
        {
            return None;
        }
        let ppos = self.bipeds[self.player_index].pos;
        let mut best: Option<(f32, [f32; 3])> = None;
        for i in 1..MAX_BIPEDS {
            let b = &self.bipeds[i];
            if b.active && b.health > 0.0 && b.team == TEAM_COVENANT {
                let dx = b.pos[0] - ppos[0];
                let dy = b.pos[1] - ppos[1];
                let d2 = dx * dx + dy * dy;
                if best.is_none_or(|(bd, _)| d2 < bd) {
                    best = Some((d2, [b.pos[0], b.pos[1], b.pos[2] + 0.85]));
                }
            }
        }
        best.map(|(_, pos)| pos)
    }

    fn refill_firefight_supplies(&mut self) {
        let pi = self.player_index;
        if pi < MAX_BIPEDS && self.bipeds[pi].active && self.bipeds[pi].health > 0.0 {
            let b = &mut self.bipeds[pi];
            b.health = b.max_health.max(75.0);
            b.grenades = b.grenades.max(2);
            b.plasma_grenades = b.plasma_grenades.max(2);
            for w in &mut b.weapons {
                let cap: u16 = match w.kind {
                    WeaponKind::AssaultRifle => 540,
                    WeaponKind::Pistol => 120,
                    WeaponKind::Shotgun => 60,
                    WeaponKind::SniperRifle => 24,
                    WeaponKind::RocketLauncher => 8,
                    WeaponKind::Needler => 80,
                    WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol => 100,
                };
                if w.reserve_ammo < cap / 2 {
                    w.reserve_ammo = cap;
                }
            }
        }
    }

    /// Award Firefight points, floating score popups, and Grunt Birthday Party bursts when Covenant die.
    pub(crate) fn on_firefight_enemy_killed(&mut self, victim_idx: usize, headshot: bool) {
        if !self.firefight.active || self.firefight.game_over {
            return;
        }
        if victim_idx >= MAX_BIPEDS || self.bipeds[victim_idx].team != TEAM_COVENANT {
            return;
        }
        let ak = self.ai[victim_idx].actor_kind;
        let (base, pkind): (u32, u8) = match ak {
            ACTOR_ELITE => (250, FF_POPUP_ELITE),
            ACTOR_JACKAL => (150, FF_POPUP_JACKAL),
            _ => (100, FF_POPUP_GRUNT),
        };
        let hs_bonus: u32 = if headshot { 50 } else { 0 };
        let diff_mult: u32 = match self.difficulty {
            Difficulty::Easy => 1,
            Difficulty::Normal => 2,
            Difficulty::Heroic => 3,
            Difficulty::Legendary => 4,
        };
        let set_mult = (self.firefight.set as u32).max(1);
        let skull_q = self.firefight.skull_score_quarters();
        let pts = ((base + hs_bonus) * set_mult * diff_mult * skull_q) / 8;
        self.firefight.score = self.firefight.score.saturating_add(pts);
        self.firefight.kills = self.firefight.kills.saturating_add(1);

        // Grunt Birthday Party skull: headshot on a Grunt bursts plasma sparks + +200 bonus!
        let birthday = headshot && ak == ACTOR_GRUNT && self.firefight.has_skull(FF_SKULL_GRUNT_BIRTHDAY);
        if birthday {
            let vpos = self.bipeds[victim_idx].pos;
            let burst_pos = [vpos[0], vpos[1], vpos[2] + 0.65];
            self.firefight.score = self.firefight.score.saturating_add(200);
            self.audio_queue.push_3d(pack_format::SoundId::NeedlerSupercombine, burst_pos, 0.95);
            self.firefight.push_popup(FF_POPUP_BIRTHDAY, (pts + 200).min(u16::MAX as u32) as u16);
        } else if headshot {
            self.firefight.push_popup(FF_POPUP_HEADSHOT, pts.min(u16::MAX as u32) as u16);
        } else {
            self.firefight.push_popup(pkind, pts.min(u16::MAX as u32) as u16);
        }
        if headshot {
            self.firefight.headshots = self.firefight.headshots.saturating_add(1);
        }
    }

    /// Free the oldest dead AI corpse slot when the biped pool is full.
    fn reclaim_oldest_dead_ai(&mut self) -> bool {
        let mut best: Option<(usize, u16)> = None;
        for i in 1..MAX_BIPEDS {
            if self.bipeds[i].active && self.bipeds[i].health <= 0.0 && i != self.player_index {
                let age = self.bipeds[i].death_ticks;
                if best.is_none_or(|(_, ba)| age >= ba) {
                    best = Some((i, age));
                }
            }
        }
        if let Some((idx, _)) = best {
            self.bipeds[idx] = Biped::EMPTY;
            self.ai[idx] = crate::ai::AiState::EMPTY;
            true
        } else {
            false
        }
    }

    /// Spawn one Covenant trooper at a specific location (either leaping out of a hovering Spirit
    /// troop bay with `from_dropship == true`, or rushing from a perimeter flank corridor).
    fn spawn_firefight_enemy_at(
        &mut self,
        col: CollisionWorld<'_>,
        raw_pos: [f32; 3],
        yaw: f32,
        from_dropship: bool,
        slot_in_drop: u8,
    ) -> bool {
        let (ak, wk, mut shield_mult, armor_tint) = FirefightState::pick_enemy_archetype(
            self.firefight.set,
            self.firefight.round,
            self.firefight.wave,
            self.firefight.wave_drop_stage,
            slot_in_drop,
            self.firefight.bonus_round,
        );
        let mythic = self.firefight.has_skull(FF_SKULL_MYTHIC);
        if mythic {
            shield_mult *= 1.35;
        }

        let mut pos = snap_to_floor(raw_pos, Some(col));
        // Clamp strictly inside the enclosed containment bounds
        pos[0] = pos[0].clamp(FF_A30_X_MIN + 1.0, FF_A30_X_MAX - 1.0);
        pos[1] = pos[1].clamp(FF_A30_Y_MIN + 1.0, FF_A30_Y_MAX - 1.0);
        if from_dropship {
            // Drop cleanly out of the Spirit's low-hover troop bay (~1.65 wu above valley floor;
            // lands at ~-6.1 wu/s, safely below the -7.2 wu/s fall-damage threshold!).
            pos[2] += 1.65;
        }

        let ppos = self.bipeds[self.player_index].pos;
        let idx = match self.spawn_ai_actor(ak, TEAM_COVENANT, wk, pos, yaw, 0, 0) {
            Ok(i) => i,
            Err(_) => {
                if !self.reclaim_oldest_dead_ai() {
                    return false;
                }
                match self.spawn_ai_actor(ak, TEAM_COVENANT, wk, pos, yaw, 0, 0) {
                    Ok(i) => i,
                    Err(_) => return false,
                }
            }
        };

        if from_dropship {
            self.bipeds[idx].on_ground = false;
            self.bipeds[idx].vel = [0.0, 0.0, -1.6];
        }

        // Apply wave shield, Mythic health scaling, and Elite Major/Zealot rank armor colors!
        if mythic {
            let hp = (self.bipeds[idx].max_health * 1.35).min(200.0);
            self.bipeds[idx].max_health = hp;
            self.bipeds[idx].health = hp;
        }
        if self.bipeds[idx].max_shield > 0.0 {
            let s = (self.bipeds[idx].max_shield * shield_mult).min(260.0);
            self.bipeds[idx].max_shield = s;
            self.bipeds[idx].shield = s;
        }
        if ak == ACTOR_ELITE && armor_tint != 0 {
            self.bipeds[idx].armor_color = armor_tint;
        }
        self.ai[idx].seen_target = true;
        self.ai[idx].target_idx = self.player_index as i16;
        self.ai[idx].last_known_pos = ppos;
        self.ai[idx].home_pos = FF_A30_PLAYER_SPAWN;
        self.firefight.wave_spawned = self.firefight.wave_spawned.saturating_add(1);
        true
    }

    /// Spawn a Bonus Round secondary flanker from the perimeter corridor farthest from the player.
    fn spawn_flank_corridor_enemy(&mut self, col: CollisionWorld<'_>) -> bool {
        let ppos = self.bipeds[self.player_index].pos;
        let mut best_corr = 0usize;
        let mut best_d2 = -1.0f32;
        for (ci, corr) in FLANK_CORRIDORS.iter().enumerate() {
            let dx = corr[0].0[0] - ppos[0];
            let dy = corr[0].0[1] - ppos[1];
            let d2 = dx * dx + dy * dy;
            if d2 > best_d2 {
                best_d2 = d2;
                best_corr = ci;
            }
        }
        let slot = (self.firefight.spawn_cursor as usize) % FLANK_CORRIDORS[best_corr].len();
        self.firefight.spawn_cursor = self.firefight.spawn_cursor.wrapping_add(1);
        let (pos, yaw) = FLANK_CORRIDORS[best_corr][slot];
        self.spawn_firefight_enemy_at(col, pos, yaw, false, self.firefight.spawn_cursor)
    }

    /// Enforce the enclosed First Structure valley bounds on the player and all active AI.
    /// Uses an inner capsule clearance (`0.45 wu`) so the player camera & biped meshes never poke
    /// through the glowing cyan containment walls, plus a floor/ceiling Z safety clamp.
    pub(crate) fn enforce_firefight_bounds(&mut self) {
        const PAD: f32 = 0.45;
        let x_lo = FF_A30_X_MIN + PAD;
        let x_hi = FF_A30_X_MAX - PAD;
        let y_lo = FF_A30_Y_MIN + PAD;
        let y_hi = FF_A30_Y_MAX - PAD;
        let mut touched_player = false;
        for i in 0..MAX_BIPEDS {
            let b = &mut self.bipeds[i];
            if !b.active {
                continue;
            }
            let mut clamped = false;
            if b.pos[0] < x_lo {
                b.pos[0] = x_lo;
                if b.vel[0] < 0.0 { b.vel[0] = 0.0; }
                clamped = true;
            } else if b.pos[0] > x_hi {
                b.pos[0] = x_hi;
                if b.vel[0] > 0.0 { b.vel[0] = 0.0; }
                clamped = true;
            }
            if b.pos[1] < y_lo {
                b.pos[1] = y_lo;
                if b.vel[1] < 0.0 { b.vel[1] = 0.0; }
                clamped = true;
            } else if b.pos[1] > y_hi {
                b.pos[1] = y_hi;
                if b.vel[1] > 0.0 { b.vel[1] = 0.0; }
                clamped = true;
            }
            // Safety Z guard: prevent anyone from ever falling under the valley or climbing over cliffs
            if b.pos[2] < 57.0 && b.health > 0.0 {
                b.pos = self.spawn_pos;
                b.vel = [0.0; 3];
                clamped = true;
            } else if b.pos[2] > 73.5 && b.health > 0.0 {
                b.pos[2] = 73.5;
                if b.vel[2] > 0.0 { b.vel[2] = 0.0; }
                clamped = true;
            }
            if clamped && i == self.player_index && b.health > 0.0 {
                touched_player = true;
            }
        }
        if touched_player {
            self.firefight.boundary_warn_ticks = 45;
        }
    }

    /// Per-tick (30 Hz) Firefight director update.
    pub(crate) fn step_firefight(&mut self, col: CollisionWorld<'_>) {
        if !self.firefight.active {
            return;
        }
        self.enforce_firefight_bounds();

        if self.firefight.banner_ticks > 0 {
            self.firefight.banner_ticks -= 1;
            if self.firefight.banner_ticks == 0 && !self.firefight.game_over {
                self.firefight.banner_kind = FF_BANNER_NONE;
            }
        }
        if self.firefight.boundary_warn_ticks > 0 {
            self.firefight.boundary_warn_ticks -= 1;
        }
        for pop in &mut self.firefight.popups {
            if pop.ttl_ticks > 0 {
                pop.ttl_ticks -= 1;
                if pop.ttl_ticks == 0 {
                    pop.kind = 0;
                }
            }
        }

        // Count live Covenant enemies and reclaim aged corpses cleanly
        let mut alive = 0usize;
        let ppos = self.bipeds[self.player_index].pos;
        for i in 1..MAX_BIPEDS {
            if !self.bipeds[i].active {
                continue;
            }
            if self.bipeds[i].team == TEAM_COVENANT {
                if self.bipeds[i].health > 0.0 {
                    alive += 1;
                    // Keep stragglers hunting toward the fort so a wave can never stall
                    if !self.ai[i].seen_target && (self.tick_count & 63) == (i as u32 & 63) {
                        self.ai[i].seen_target = true;
                        self.ai[i].target_idx = self.player_index as i16;
                        self.ai[i].last_known_pos = ppos;
                    }
                } else if self.bipeds[i].death_ticks > 210 {
                    // Clean up corpses after 7 seconds to keep rendering fast and pool open
                    self.bipeds[i] = Biped::EMPTY;
                    self.ai[i] = crate::ai::AiState::EMPTY;
                }
            }
        }

        // Step active Covenant Spirit Dropship (Inbound -> Hover & Troop-Bay Deployment -> Departure)
        self.step_firefight_dropship(col, &mut alive);
        self.firefight.alive_enemies = alive.min(255) as u8;

        if self.firefight.game_over {
            return;
        }

        // Timed End-of-Set Bonus Round (45s Grunt Blitz with Grunt Birthday Party & 2x score!)
        if self.firefight.bonus_round {
            if self.firefight.bonus_ticks > 0 {
                self.firefight.bonus_ticks -= 1;
                // Secondary Grunt pack rushes from the farthest perimeter flank corridor while the
                // hovering Spirit simultaneously pours out Grunts onto the valley LZ!
                if (self.tick_count % 45) == 0 && alive < 9 {
                    if self.spawn_flank_corridor_enemy(col) {
                        alive += 1;
                        self.firefight.alive_enemies = alive.min(255) as u8;
                    }
                }
                return;
            } else {
                // Bonus Round Complete! Clear remaining bonus Grunts, dismiss hovering Spirit, award +1 life + 2500 pts!
                for i in 1..MAX_BIPEDS {
                    if self.bipeds[i].active && self.bipeds[i].team == TEAM_COVENANT {
                        self.bipeds[i] = Biped::EMPTY;
                        self.ai[i] = crate::ai::AiState::EMPTY;
                    }
                }
                if self.firefight.dropship_phase == 2 {
                    self.firefight.dropship_phase = 3;
                    self.firefight.dropship_timer = 0;
                    self.firefight.dropship_cargo = 0;
                }
                self.firefight.bonus_round = false;
                self.firefight.alive_enemies = 0;
                self.firefight.score = self.firefight.score.saturating_add(2500);
                self.firefight.lives = self.firefight.lives.saturating_add(1).min(9);
                self.firefight.push_popup(FF_POPUP_BONUS_CLEAR, 2500);
                self.firefight.set = self.firefight.set.saturating_add(1);
                self.firefight.round = 1;
                self.firefight.wave = 1;
                self.firefight.skulls = FirefightState::skulls_for(self.firefight.set, 1, false);
                self.refill_firefight_supplies();
                self.refresh_firefight_fort_pickups(Some(col));
                self.firefight.intermission_ticks = 210; // 7s breather into Set N+1
                self.firefight.trigger_banner(
                    if self.firefight.set == 2 { FF_BANNER_SKULL_MYTHIC } else { FF_BANNER_BONUS_COMPLETE },
                    165,
                );
                self.audio_queue.push_2d(pack_format::SoundId::OvershieldPickup, 0.85);
                return;
            }
        }

        // Intermission between waves / rounds
        if self.firefight.intermission_ticks > 0 {
            self.firefight.intermission_ticks -= 1;
            if self.firefight.intermission_ticks == 0 {
                self.firefight.skulls = FirefightState::skulls_for(
                    self.firefight.set,
                    self.firefight.round,
                    self.firefight.bonus_round,
                );
                self.firefight.wave_total = FirefightState::wave_enemy_count(
                    self.firefight.set,
                    self.firefight.round,
                    self.firefight.wave,
                );
                self.firefight.wave_spawned = 0;
                self.firefight.wave_drop_stage = 0;
                self.firefight.spawn_cooldown = 0;
                self.firefight.trigger_banner(FF_BANNER_WAVE_START, 105);
                self.audio_queue.push_2d(pack_format::SoundId::TeleporterActivate, 0.65);
                // Launch the opening Vanguard Spirit Dropship for EVERY wave (authentic ODST / Reach!)
                let cargo = FirefightState::dropship_squad_size(self.firefight.wave, 0)
                    .min(self.firefight.wave_total);
                self.launch_firefight_dropship_squad(cargo, None, false);
            }
            return;
        }

        // Authentic Halo Firefight Staged Dropship Reinforcements:
        // When the current Spirit has finished deploying its squad and the player thins the field
        // below the reinforcement threshold, call in the next Spirit Dropship to a DIFFERENT flank LZ!
        if self.firefight.wave_spawned < self.firefight.wave_total {
            let spirit_delivering =
                self.firefight.dropship_idx >= 0 && matches!(self.firefight.dropship_phase, 1 | 2);
            let reinforce_threshold: usize = if self.firefight.wave <= 2 { 3 } else { 4 };
            if !spirit_delivering && alive <= reinforce_threshold {
                let remaining = self.firefight.wave_total - self.firefight.wave_spawned;
                let max_fit = FF_MAX_CONCURRENT_ENEMIES.saturating_sub(alive).max(1) as u8;
                let stage = self.firefight.wave_drop_stage;
                let want = FirefightState::dropship_squad_size(self.firefight.wave, stage);
                let cargo = remaining.min(want).min(max_fit);
                // On Wave 5 final Command Drop (stage >= 2), land dramatically right in front of the fort (LZ0)!
                let force_lz = if self.firefight.wave >= 5 && stage >= 2 && self.firefight.last_lz_idx != 0 {
                    Some(0)
                } else {
                    None
                };
                self.launch_firefight_dropship_squad(cargo, force_lz, self.firefight.wave_spawned > 0);
            }
        } else if alive == 0 {
            // Wave cleared!
            self.firefight.total_waves_cleared = self.firefight.total_waves_cleared.saturating_add(1);
            self.firefight.score = self.firefight.score.saturating_add(500);
            self.firefight.push_popup(FF_POPUP_WAVE_CLEAR, 500);
            if self.firefight.wave < FF_WAVES_PER_ROUND {
                self.firefight.wave += 1;
                self.firefight.intermission_ticks = 150; // 5s breather
                self.firefight.trigger_banner(FF_BANNER_WAVE_CLEAR, 110);
                self.audio_queue.push_2d(pack_format::SoundId::HealthPackPickup, 0.72);
            } else {
                // Round complete! Award +1 life, ammo refill & fort supply rack refresh!
                self.firefight.score = self.firefight.score.saturating_add(1500);
                self.firefight.lives = (self.firefight.lives.saturating_add(1)).min(9);
                self.firefight.push_popup(FF_POPUP_ROUND_CLEAR, 1500);
                self.refill_firefight_supplies();
                self.refresh_firefight_fort_pickups(Some(col));
                self.firefight.wave = 1;
                self.audio_queue.push_2d(pack_format::SoundId::OvershieldPickup, 0.82);
                if self.firefight.round < FF_ROUNDS_PER_SET {
                    self.firefight.round += 1;
                    self.firefight.skulls = FirefightState::skulls_for(self.firefight.set, self.firefight.round, false);
                    self.firefight.intermission_ticks = 210; // 7s breather
                    let banner = if self.firefight.set == 1 && self.firefight.round == 2 {
                        FF_BANNER_SKULL_TOUGH_LUCK
                    } else if self.firefight.set == 1 && self.firefight.round == 3 {
                        FF_BANNER_SKULL_CATCH
                    } else {
                        FF_BANNER_ROUND_COMPLETE
                    };
                    self.firefight.trigger_banner(banner, 155);
                } else {
                    // End of Set -> trigger iconic ODST / Reach 45s Bonus Round (Grunt Blitz + Birthday)!
                    self.firefight.bonus_round = true;
                    self.firefight.bonus_ticks = FF_BONUS_ROUND_TICKS;
                    self.firefight.skulls = FirefightState::skulls_for(self.firefight.set, self.firefight.round, true);
                    self.firefight.wave_spawned = 0;
                    self.firefight.wave_total = 255;
                    self.firefight.wave_drop_stage = 0;
                    self.firefight.spawn_cooldown = 15;
                    self.firefight.trigger_banner(FF_BANNER_BONUS_ROUND, 165);
                    self.launch_firefight_dropship_squad(255, Some(0), false);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collision::CollisionWorld;

    #[test]
    fn firefight_initializes_clamps_bounds_and_advances_waves() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.init_a30_firefight(Difficulty::Normal, None);
        assert!(w.firefight.active);
        assert_eq!(w.firefight.lives, 5);
        assert_eq!(w.firefight.wave, 1);
        assert_eq!(w.firefight.wave_total, 6);
        assert_eq!(w.bipeds[0].pos, FF_A30_PLAYER_SPAWN);
        // Opening Spirit dropship & fort supply racks (Medkits, Sniper, Grenades, Ammo) must spawn!
        assert!(w.firefight.dropship_idx >= 0);
        assert!(w.pickups.iter().filter(|p| p.active).count() >= 6);

        // Verify enclosed bounds clamp ALL 4 exits cleanly with inner 0.45 wu capsule clearance!
        w.bipeds[0].pos = [-40.0, 5.0, 64.0];
        w.bipeds[0].vel = [-3.0, -3.0, 0.0];
        w.enforce_firefight_bounds();
        assert!((w.bipeds[0].pos[0] - (FF_A30_X_MIN + 0.45)).abs() < 1e-4);
        assert!((w.bipeds[0].pos[1] - (FF_A30_Y_MIN + 0.45)).abs() < 1e-4);
        assert!(w.firefight.boundary_warn_ticks > 0);
        w.bipeds[0].pos = [55.0, 90.0, 64.0];
        w.bipeds[0].vel = [3.0, 3.0, 0.0];
        w.enforce_firefight_bounds();
        assert!((w.bipeds[0].pos[0] - (FF_A30_X_MAX - 0.45)).abs() < 1e-4);
        assert!((w.bipeds[0].pos[1] - (FF_A30_Y_MAX - 0.45)).abs() < 1e-4);

        // Step director to spawn all 6 enemies of Wave 1
        let empty_col = CollisionWorld::EMPTY;
        for _ in 0..320 {
            w.tick_count += 1;
            w.step_firefight(empty_col);
        }
        assert_eq!(w.firefight.wave_spawned, 6);
        assert_eq!(w.firefight.alive_enemies, 6);
        // Straggler navpoint hidden when > 3 enemies alive
        assert!(w.firefight_straggler_target().is_none());

        // Kill 4 enemies -> only 2 remain -> ODST/Reach straggler navpoint activates!
        let mut killed = 0;
        for i in 1..MAX_BIPEDS {
            if w.bipeds[i].active && w.bipeds[i].team == TEAM_COVENANT && killed < 4 {
                w.bipeds[i].health = 0.0;
                w.on_firefight_enemy_killed(i, true);
                killed += 1;
            }
        }
        w.step_firefight(empty_col);
        assert_eq!(w.firefight.alive_enemies, 2);
        assert!(w.firefight_straggler_target().is_some(), "Straggler navpoint must mark <= 3 remaining Covenant");
        assert!(w.firefight.popups[0].ttl_ticks > 0, "Score popup must be queued on kill");

        // Kill last 2 enemies -> triggers Wave 2 intermission
        for i in 1..MAX_BIPEDS {
            if w.bipeds[i].active && w.bipeds[i].team == TEAM_COVENANT && w.bipeds[i].health > 0.0 {
                w.bipeds[i].health = 0.0;
                w.on_firefight_enemy_killed(i, true);
            }
        }
        w.step_firefight(empty_col);
        assert_eq!(w.firefight.wave, 2);
        assert_eq!(w.firefight.total_waves_cleared, 1);
        assert!(w.firefight.score >= 1000);
        assert_eq!(w.firefight.kills, 6);
        assert_eq!(w.firefight.headshots, 6);
    }

    #[test]
    fn firefight_skulls_bonus_round_and_grunt_birthday() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.init_a30_firefight(Difficulty::Heroic, None);
        assert_eq!(w.firefight.skulls, 0);
        assert_eq!(FirefightState::skulls_for(1, 2, false), FF_SKULL_TOUGH_LUCK);
        assert_eq!(FirefightState::skulls_for(1, 3, false), FF_SKULL_TOUGH_LUCK | FF_SKULL_CATCH);
        assert_eq!(FirefightState::skulls_for(2, 1, false), FF_SKULL_TOUGH_LUCK | FF_SKULL_CATCH | FF_SKULL_MYTHIC);

        // Simulate clearing Round 3 Wave 5 -> launches 45s Bonus Round with Grunt Birthday!
        w.firefight.round = FF_ROUNDS_PER_SET;
        w.firefight.wave = FF_WAVES_PER_ROUND;
        w.firefight.wave_spawned = w.firefight.wave_total;
        w.firefight.alive_enemies = 0;
        w.step_firefight(CollisionWorld::EMPTY);
        assert!(w.firefight.bonus_round);
        assert!(w.firefight.has_skull(FF_SKULL_GRUNT_BIRTHDAY));
        assert_eq!(w.firefight.bonus_ticks, FF_BONUS_ROUND_TICKS);

        // Complete Bonus Round -> advances to Set 2 with Mythic skull + +2500 bonus!
        let score_before = w.firefight.score;
        w.firefight.bonus_ticks = 0;
        w.step_firefight(CollisionWorld::EMPTY);
        assert!(!w.firefight.bonus_round);
        assert_eq!(w.firefight.set, 2);
        assert!(w.firefight.has_skull(FF_SKULL_MYTHIC));
        assert!(w.firefight.score >= score_before + 2500);
    }

    #[test]
    fn firefight_dropship_insertion_lz_rotation_and_buildup() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.init_a30_firefight(Difficulty::Normal, None);
        let empty_col = CollisionWorld::EMPTY;

        // While Spirit #1 is still inbound (phase 1), ZERO enemies materialize prematurely!
        for _ in 0..30 {
            w.tick_count += 1;
            w.step_firefight(empty_col);
        }
        assert_eq!(w.firefight.dropship_phase, 1, "Spirit must still be swooping inbound");
        assert_eq!(w.firefight.wave_spawned, 0, "Enemies must NEVER pop into existence before Spirit hovers!");

        // Advance until Spirit #1 finishes hover deployment of all 6 Wave 1 Vanguard Covenant at LZ0
        for _ in 0..160 {
            w.tick_count += 1;
            w.step_firefight(empty_col);
        }
        assert_eq!(w.firefight.wave_spawned, 6);
        let lz0 = DROPSHIP_LZS[0].hover;
        for i in 1..MAX_BIPEDS {
            if w.bipeds[i].active && w.bipeds[i].team == TEAM_COVENANT {
                let dx = w.bipeds[i].pos[0] - lz0[0];
                let dy = w.bipeds[i].pos[1] - lz0[1];
                assert!(
                    dx * dx + dy * dy <= 4.5 * 4.5,
                    "Trooper must drop right beneath hovering Spirit at LZ0, got {:?}",
                    w.bipeds[i].pos
                );
            }
        }

        // Verify Spirit departs slowly & gracefully (never zooming away at 16 wu/s!)
        assert_eq!(w.firefight.dropship_phase, 3, "Spirit should be gracefully departing after Wave 1 drop");
        let di = w.firefight.dropship_idx as usize;
        let dep_spd = w.vehicles[di].speed_wu();
        assert!(
            dep_spd <= 5.6,
            "Departing Covenant Spirit must cruise slowly (<= 5.6 wu/s), got {dep_spd:.2} wu/s"
        );

        // Clear Wave 1 -> advance through intermission into Wave 2 (2 staged Spirit drops!)
        for i in 1..MAX_BIPEDS {
            if w.bipeds[i].active && w.bipeds[i].team == TEAM_COVENANT {
                w.bipeds[i].health = 0.0;
            }
        }
        w.step_firefight(empty_col);
        assert_eq!(w.firefight.wave, 2);
        // Step through 150-tick intermission + Drop 1 Spirit deployment (4 Grunt/Jackal probe, zero Elites)
        for _ in 0..310 {
            w.tick_count += 1;
            w.step_firefight(empty_col);
        }
        let drop1_lz = w.firefight.last_lz_idx;
        assert_ne!(drop1_lz, 0, "Wave 2 Drop 1 must rotate to a different LZ than Wave 1 LZ0!");
        assert_eq!(w.firefight.wave_spawned, 4, "Wave 2 Drop 1 deploys 4-enemy Vanguard squad");
        let elites_drop1 = (1..MAX_BIPEDS)
            .filter(|&i| w.bipeds[i].active && w.bipeds[i].health > 0.0 && w.ai[i].actor_kind == ACTOR_ELITE)
            .count();
        assert_eq!(elites_drop1, 0, "Wave 2 Drop 1 should be Grunt/Jackal probe before Elite Reinforcements");

        // Kill 2 troopers -> alive=2 <= 3 triggers Reinforcement Spirit to a NEW LZ with Elite Minor!
        let mut killed = 0;
        for i in 1..MAX_BIPEDS {
            if w.bipeds[i].active && w.bipeds[i].health > 0.0 && killed < 2 {
                w.bipeds[i].health = 0.0;
                killed += 1;
            }
        }
        for _ in 0..190 {
            w.tick_count += 1;
            w.step_firefight(empty_col);
        }
        assert_ne!(w.firefight.last_lz_idx, drop1_lz, "Reinforcement Spirit must rotate to a NEW flank LZ!");
        assert_eq!(w.firefight.wave_spawned, 8, "Wave 2 Drop 2 completes all 8 Covenant");
        let elites_drop2 = (1..MAX_BIPEDS)
            .filter(|&i| w.bipeds[i].active && w.bipeds[i].health > 0.0 && w.ai[i].actor_kind == ACTOR_ELITE)
            .count();
        assert!(elites_drop2 >= 1, "Wave 2 Reinforcement Drop must introduce the Elite Minor squad leader!");

        // Verify Wave 5 Climax Command Drop (stage 2, slot 0) deploys the Gold Zealot Commander!
        let (ak, _, sm, tint) = FirefightState::pick_enemy_archetype(1, 1, 5, 2, 0, false);
        assert_eq!(ak, ACTOR_ELITE);
        assert_eq!(tint, 4, "Wave 5 Finale Command Drop must deploy the Gold Zealot Commander!");
        assert!(sm >= 1.6);
    }

    #[test]
    fn firefight_real_a30_bsp0_spawns_solid_ground_and_zero_wall_crossings() {
        extern crate std;
        let path = "/Users/alexchung/.config/ppsspp/PSP/GAME/HALO/packs/ff_halo/bsp0.hpak";
        let Ok(bytes) = std::fs::read(path) else { return };
        let hdr = pack_format::parse_header(&bytes).expect("ff_halo bsp0 hdr");
        let (ch, cells, tris) = pack_format::pack_collision(&bytes, hdr).expect("ff_halo collision");
        let col = CollisionWorld::from_pack(ch, cells, tris);
        let nav = pack_format::pack_pathfinding(&bytes, hdr)
            .map(|(_, n, _)| n)
            .unwrap_or(&[]);

        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.init_a30_firefight(Difficulty::Normal, Some(col));
        assert_eq!(w.script_vm.mission_id, FIREFIGHT_HALO_MISSION_ID);
        assert!(w.bipeds[0].pos[2] > 62.5 && w.bipeds[0].pos[2] < 65.0, "Chief on fort deck: {:?}", w.bipeds[0].pos);
        // Authentic Xbox ODST/Reach Firefight: ZERO AI human soldiers/Marines!
        assert!(
            (1..MAX_BIPEDS).all(|i| !w.bipeds[i].active || w.bipeds[i].team != TEAM_HUMAN),
            "Firefight must have ZERO friendly AI soldiers!"
        );

        let view = crate::ai::AiViewParams::from_player(&w);
        for _ in 0..240 {
            w.tick_controls_world(crate::controls::ControlValues::default(), col);
            w.step_ai(col, nav, &[], view, false);
            assert!(
                !w.audio_queue.slice().iter().any(|e| matches!(
                    e.sound_id,
                    pack_format::SoundId::DialogIntro | pack_format::SoundId::DialogCombat | pack_format::SoundId::MusicLoop
                )),
                "Firefight must NEVER queue campaign dialog or campaign music!"
            );
        }
        assert!(w.firefight.wave_spawned >= 6, "Wave 1 must spawn all 6 Covenant");
        assert_eq!(w.wall_crossings, 0, "Zero wall crossings in sliced Firefight arena");
        for i in 0..MAX_BIPEDS {
            let b = w.bipeds[i];
            if b.active && b.health > 0.0 {
                assert!(b.pos[0] >= FF_A30_X_MIN - 0.01 && b.pos[0] <= FF_A30_X_MAX + 0.01, "biped[{i}] X out of bounds: {:?}", b.pos);
                assert!(b.pos[1] >= FF_A30_Y_MIN - 0.01 && b.pos[1] <= FF_A30_Y_MAX + 0.01, "biped[{i}] Y out of bounds: {:?}", b.pos);
                assert!(b.pos[2] > 58.0 && b.pos[2] < 72.0, "biped[{i}] fell through ff_halo floor: {:?}", b.pos);
                if i != 0 && b.team == TEAM_COVENANT {
                    assert!(
                        (b.health - b.max_health).abs() < 0.01,
                        "Dropped Covenant biped[{i}] took accidental fall damage on Spirit drop! hp={} max={}",
                        b.health,
                        b.max_health
                    );
                }
            }
        }
    }
}
