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

use crate::ai::{
    is_firefight_enemy_team, ACTOR_ELITE, ACTOR_FLOOD_CARRIER, ACTOR_FLOOD_COMBAT_ELITE,
    ACTOR_FLOOD_COMBAT_HUMAN, ACTOR_FLOOD_INFECTION, ACTOR_GRUNT, ACTOR_JACKAL, TEAM_COVENANT,
    TEAM_FLOOD, TEAM_HUMAN,
};
use crate::collision::{raycast_world, CollisionWorld};
use crate::props::{SimPickup, MAX_PICKUPS};
use crate::vehicle::{VehicleKind, MAX_VEHICLES};
use crate::{Biped, WeaponKind, World, MAX_BIPEDS};
use pack_format::campaign::{Difficulty, FIREFIGHT_HALO_MISSION_ID, FIREFIGHT_SPARK_MISSION_ID};
use pack_format::prop_pack::{
    EQIP_SUB_AR_AMMO, EQIP_SUB_FRAG_GRENADE, EQIP_SUB_HEALTH_PACK, EQIP_SUB_PISTOL_AMMO,
    EQIP_SUB_PLASMA_GRENADE, EQIP_SUB_SHOTGUN_AMMO,
};

/// Enclosed Halo (`ff_halo`) First Structure Firefight arena bounds (world units).
pub const FF_A30_X_MIN: f32 = -25.0; // Seals West cave tunnel exit
pub const FF_A30_X_MAX: f32 = 35.0;  // East cliff ridge
pub const FF_A30_Y_MIN: f32 = 13.5;  // Seals South canyon pass
pub const FF_A30_Y_MAX: f32 = 66.5;  // North canyon wall

/// Player spawn right atop the iconic Forerunner First Structure holdout fort.
pub const FF_A30_PLAYER_SPAWN: [f32; 3] = [4.80, 34.50, 63.95];
pub const FF_A30_PLAYER_YAW: f32 = 2.75; // Facing WNW across the open valley & containment barriers

/// Enclosed 343 Guilty Spark (`ff_spark`) swamp basin Firefight arena bounds (world units, `c10.map` BSP 0).
pub const FF_C10_X_MIN: f32 = -147.0;
pub const FF_C10_X_MAX: f32 = -100.0;
pub const FF_C10_Y_MIN: f32 = -42.0;
pub const FF_C10_Y_MAX: f32 = -2.0;
pub const FF_C10_Z_MIN: f32 = 36.0;
pub const FF_C10_Z_MAX: f32 = 52.0;

/// Player spawn in the flat misty swamp clearing of 343 Guilty Spark (`ff_spark`).
pub const FF_C10_PLAYER_SPAWN: [f32; 3] = [-120.00, -20.00, 38.48];
pub const FF_C10_PLAYER_YAW: f32 = 0.80;

/// 343 Guilty Spark (`ff_spark`) holdout supply racks around the swamp clearing (refreshed every Round Complete!).
/// `(is_weapon, subtype, pos, yaw)`
const SPARK_SUPPLY_RACKS: [(bool, u8, [f32; 3], f32); 11] = [
    // Iconic anti-Flood M90 Shotgun + extra 12-shell box right beside spawn!
    (true, WeaponKind::Shotgun as u8, [-118.80, -18.00, 38.45], 0.60),
    (false, EQIP_SUB_SHOTGUN_AMMO, [-118.30, -18.70, 38.46], 1.15),
    // Two Health Packs flanking the swamp clearing
    (false, EQIP_SUB_HEALTH_PACK, [-122.40, -20.00, 38.52], 0.20),
    (false, EQIP_SUB_HEALTH_PACK, [-120.00, -22.80, 38.46], 1.80),
    // UNSC ammo, Frag & sticky Covenant Plasma Grenades (classic CE anti-Carrier / Elite Flood sticks!)
    (false, EQIP_SUB_AR_AMMO, [-118.20, -22.20, 38.50], 1.10),
    (false, EQIP_SUB_PISTOL_AMMO, [-121.80, -22.20, 38.56], 2.30),
    (false, EQIP_SUB_FRAG_GRENADE, [-118.20, -16.80, 38.45], 0.40),
    (false, EQIP_SUB_PLASMA_GRENADE, [-119.30, -16.60, 38.46], 0.95),
    (false, EQIP_SUB_PLASMA_GRENADE, [-121.60, -21.20, 38.52], 2.05),
    // Backup Assault Rifle & M6D Pistol on clearing perimeter
    (true, WeaponKind::AssaultRifle as u8, [-120.80, -16.60, 38.47], 2.70),
    (true, WeaponKind::Pistol as u8, [-122.20, -19.00, 38.48], 1.40),
];

/// 6 verified flat perimeter fog-line ambush pockets around the `ff_spark` swamp basin
/// (all `>= 18.4 wu` from spawn, `>= 2.0 wu` inside bounds, 9/9 flat ground): `(pos, inward_yaw)`.
const SPARK_AMBUSH_POCKETS: [([f32; 3], f32); 6] = [
    ([-139.0, -36.0, 38.30], 0.70),  // P0: SW Swamp Fog Line (24.8 wu)
    ([-123.0, -40.0, 38.52], 1.42),  // P1: South Marsh Rim (20.2 wu)
    ([-109.0,  -4.0, 38.73], -2.17), // P2: NE Tree Line (19.4 wu)
    ([-129.0,  -4.0, 38.31], -1.06), // P3: North Bog Clearing (18.4 wu)
    ([-145.0,  -6.0, 38.50], -0.51), // P4: NW Deep Mist (28.7 wu)
    ([-143.0, -20.0, 38.46], 0.00),  // P5: West Fog Bank (23.0 wu)
];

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

/// Sentinel `Biped::riding_obj_name_idx` base for Covenant troopers physically riding inside a
/// Firefight Spirit Dropship's twin side troop bays (`FF_DROPSHIP_RIDE_BASE + bay_slot`, `0..6`).
pub const FF_DROPSHIP_RIDE_BASE: i16 = 0x7000;

/// Wire `anim_hint` marker indicating a Covenant trooper is currently riding inside a Spirit bay.
const FF_ANIM_RIDING_BAY: u8 = 8;

/// Verified flat, farther-out valley Landing Zones (LZs, `25.2–30.0 wu` from the First Structure
/// fort, all 9/9 flat grass inside `ff_halo`) where Covenant Spirit Dropships swoop in carrying
/// their fireteam visibly in their twin side troop bays, hover ~4m above the grass, drop troops
/// straight out of the bays, and bank out over the canyon ridge — mirroring Halo CE / ODST / Reach!
#[derive(Clone, Copy)]
struct DropshipLz {
    entry: [f32; 3],
    hover: [f32; 3],
    exit: [f32; 3],
    hover_yaw: f32,
}

const DROPSHIP_LZS: [DropshipLz; 4] = [
    // LZ 0: Far North-West Valley Bowl (30.0 wu out, 9/9 flat z≈60.4) — iconic opening sightline!
    DropshipLz {
        entry: [-44.0, 84.0, 79.0],
        hover: [-14.5, 57.5, 64.4],
        exit: [48.0, 88.0, 88.0],
        hover_yaw: -0.82,
    },
    // LZ 1: Far South-West Canyon Mouth (25.2 wu out, 9/9 flat z≈60.8) — flanks fort from SW!
    DropshipLz {
        entry: [-46.0, -4.0, 79.0],
        hover: [-15.5, 19.5, 64.8],
        exit: [-48.0, 68.0, 88.0],
        hover_yaw: 0.65,
    },
    // LZ 2: Far West Valley Floor (26.5 wu out, 9/9 flat z≈60.5) — west cave corridor approach!
    DropshipLz {
        entry: [-50.0, 56.0, 79.0],
        hover: [-19.5, 45.0, 64.5],
        exit: [30.0, 86.0, 88.0],
        hover_yaw: -0.38,
    },
    // LZ 3: Far North Meadow Pass (25.9 wu out, 9/9 flat z≈60.4) — flanks fort from the North!
    DropshipLz {
        entry: [-16.0, 92.0, 79.5],
        hover: [0.5, 60.0, 64.4],
        exit: [48.0, 82.0, 88.0],
        hover_yaw: -1.40,
    },
];

/// Twin side troop-bay seat coordinates inside the Covenant Spirit (`c_dropship`) local frame
/// (`collider_box`: center `[0.07, 0.0, 1.94]`, half_extents `[4.57, 2.95, 1.73]`):
/// `(local_pos, local_yaw_offset, eject_side_sign)` alternating Port (`+Y`) & Starboard (`-Y`) bays.
const SPIRIT_BAY_SEATS: [([f32; 3], f32, f32); 6] = [
    ([ 1.45,  2.15, 0.65],  1.57,  1.0), // Port Bay Front
    ([ 1.45, -2.15, 0.65], -1.57, -1.0), // Starboard Bay Front
    ([ 0.20,  2.15, 0.65],  1.57,  1.0), // Port Bay Mid
    ([ 0.20, -2.15, 0.65], -1.57, -1.0), // Starboard Bay Mid
    ([-1.05,  2.15, 0.65],  1.57,  1.0), // Port Bay Aft
    ([-1.05, -2.15, 0.65], -1.57, -1.0), // Starboard Bay Aft
];

/// Transform a Spirit side troop-bay seat `(0..6)` into exact world `(pos, yaw, outward_xy)`
/// matching the PSP GE draw order (`RotateZ(yaw) * RotateY(-pitch) * RotateX(roll)`).
#[inline]
fn spirit_bay_world_pose(v: &crate::vehicle::Vehicle, bay: usize) -> ([f32; 3], f32, [f32; 2]) {
    let (lp, yaw_off, side_sign) = SPIRIT_BAY_SEATS[bay % SPIRIT_BAY_SEATS.len()];
    let (sr, cr) = crate::sim_sin_cos(v.roll);
    let (sp, cp) = crate::sim_sin_cos(v.pitch);
    let (sy, cy) = crate::sim_sin_cos(v.yaw);
    // 1. Rx(roll)
    let x1 = lp[0];
    let y1 = lp[1] * cr - lp[2] * sr;
    let z1 = lp[1] * sr + lp[2] * cr;
    // 2. Ry(-pitch)
    let x2 = x1 * cp - z1 * sp;
    let y2 = y1;
    let z2 = x1 * sp + z1 * cp;
    // 3. Rz(yaw) + translation
    let wx = v.pos[0] + x2 * cy - y2 * sy;
    let wy = v.pos[1] + x2 * sy + y2 * cy;
    let wz = v.pos[2] + z2;
    let out_xy = [-sy * side_sign, cy * side_sign];
    ([wx, wy, wz], v.yaw + yaw_off, out_xy)
}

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
pub const FF_BANNER_FLOOD_WAVE_START: u8 = 13;
pub const FF_BANNER_FLOOD_REINFORCEMENTS: u8 = 14;
pub const FF_BANNER_FLOOD_BONUS_ROUND: u8 = 15;

/// Floating score-feed popup entry (`+250 ELITE`, `+50 HEADSHOT`, `+175 COMBAT`, etc.).
pub const FF_POPUP_GRUNT: u8 = 1;
pub const FF_POPUP_JACKAL: u8 = 2;
pub const FF_POPUP_ELITE: u8 = 3;
pub const FF_POPUP_HEADSHOT: u8 = 4;
pub const FF_POPUP_BIRTHDAY: u8 = 5;
pub const FF_POPUP_WAVE_CLEAR: u8 = 6;
pub const FF_POPUP_ROUND_CLEAR: u8 = 7;
pub const FF_POPUP_BONUS_CLEAR: u8 = 8;
pub const FF_POPUP_FLOOD_COMBAT: u8 = 9;
pub const FF_POPUP_FLOOD_CARRIER: u8 = 10;
pub const FF_POPUP_FLOOD_INFECTION: u8 = 11;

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
    /// Active Firefight map mission ID (`FIREFIGHT_HALO_MISSION_ID` or `FIREFIGHT_SPARK_MISSION_ID`).
    pub mission_id: u8,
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
    /// True when running in 1..=4 player online Co-op Firefight (`COVENANT FIREFIGHT`).
    pub coop_online: bool,
    /// Current count of active connected humans (`1..=4`) driving live difficulty scaling.
    pub coop_player_count: u8,
    /// Accumulated Firefight score for each co-op player seat (`0..4`), synced live to the leaderboard!
    pub player_scores: [u32; halo_net::play::firefight::FF_MAX_PLAYERS],
    /// Per-enemy-slot packed 1-shot 3D audio cue (`(seq_4bit << 4) | cue_4bit`) for `bipeds[4..16]`.
    pub enemy_sfx_cue: [u8; halo_net::play::firefight::FF_MAX_WIRE_ENEMIES],
    /// Guest-side deduplication cache for `enemy_sfx_cue`.
    pub guest_enemy_sfx_seen: [u8; halo_net::play::firefight::FF_MAX_WIRE_ENEMIES],
    /// Guest-side last-seen dropship phase (for 3D Spirit turbine arrival/hover audio).
    pub guest_dropship_phase: u8,
    /// True once `ff_spark` creepy music & swamp ambient streams have been started on the active tick loop.
    pub spark_audio_started: bool,
}

impl FirefightState {
    pub const EMPTY: Self = Self {
        active: false,
        mission_id: FIREFIGHT_HALO_MISSION_ID,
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
        coop_online: false,
        coop_player_count: 1,
        player_scores: [0; halo_net::play::firefight::FF_MAX_PLAYERS],
        enemy_sfx_cue: [0; halo_net::play::firefight::FF_MAX_WIRE_ENEMIES],
        guest_enemy_sfx_seen: [0; halo_net::play::firefight::FF_MAX_WIRE_ENEMIES],
        guest_dropship_phase: 0,
        spark_audio_started: false,
    };

    #[inline]
    pub fn is_flood_firefight(&self) -> bool {
        self.active && self.mission_id == FIREFIGHT_SPARK_MISSION_ID
    }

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

    /// Dynamic co-op difficulty scaling based on active human player count (`1..=4`):
    /// returns `(effective_ai_difficulty, shield_mult, health_mult, extra_wave_enemies)`.
    /// As more players join, Covenant become smarter, tougher, and deploy in larger lances!
    #[inline]
    pub const fn coop_scaling(players: u8) -> (Difficulty, f32, f32, u8) {
        match players {
            0 | 1 => (Difficulty::Normal, 1.00, 1.00, 0),
            2 => (Difficulty::Normal, 1.25, 1.15, 2),
            3 => (Difficulty::Heroic, 1.50, 1.30, 4),
            _ => (Difficulty::Legendary, 1.80, 1.45, 6),
        }
    }

    /// Total Covenant count for a given `(set, round, wave)`.
    pub fn wave_enemy_count(set: u8, round: u8, wave: u8) -> u8 {
        Self::wave_enemy_count_scaled(set, round, wave, 1)
    }

    /// Total Covenant count scaled by active co-op player count (`1..=4`).
    pub fn wave_enemy_count_scaled(set: u8, round: u8, wave: u8, players: u8) -> u8 {
        let base: u16 = match wave {
            1 => 6,
            2 => 8,
            3 => 10,
            4 => 12,
            _ => 14,
        };
        let extra = ((set.saturating_sub(1) as u16) * 4)
            + ((round.saturating_sub(1) as u16) * 2)
            + (Self::coop_scaling(players).3 as u16);
        (base + extra).min(32) as u8
    }

    /// Squad cargo size carried by a single Covenant Spirit Dropship insertion for `(wave, drop_stage)`.
    /// Mirrors Halo 3: ODST / Reach Firefight: cohesive 4-6 enemy Covenant lances per drop!
    pub fn dropship_squad_size(wave: u8, drop_stage: u8) -> u8 {
        Self::dropship_squad_size_scaled(wave, drop_stage, 1)
    }

    /// Dropship squad cargo scaled slightly upward with 3-4 co-op players (capped at 6 per Spirit).
    pub fn dropship_squad_size_scaled(wave: u8, drop_stage: u8, players: u8) -> u8 {
        let base = match (wave, drop_stage) {
            (1, _) => 6,      // Wave 1: single 6-enemy Scout Vanguard lance
            (2, 0) => 4,      // Wave 2 Drop 1: 4 Grunt/Jackal probe -> Drop 2: Elite Minor lance
            (2, _) => 4,
            (3, _) => 5,      // Wave 3: two 5-enemy Combined Assault lances
            (4, 0) => 4,      // Wave 4: Jackal phalanx -> Crimson Major -> Final Major push
            (4, _) => 4,
            (_, 0) => 5,      // Wave 5 Finale: Assault -> Heavy Majors -> Gold Zealot Command Drop
            (_, 1) => 5,
            _ => 5,
        };
        let bump = if players >= 4 { 2 } else if players >= 3 { 1 } else { 0 };
        (base + bump).min(6)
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

    /// Choose `(actor_kind, weapon_kind, shield_mult, hp_mult)` for a Flood parasite in `ff_spark`
    /// (`343 Guilty Spark`), escalating across 5 Waves per Round + 45s Infection Frenzy Bonus Round!
    /// - Wave 1: Infection Form scouts + Human Combat vanguard
    /// - Wave 2: Human Combat + first Carrier Form ambushes
    /// - Wave 3: Mixed Combat (Human + shielded Elite) + Carriers
    /// - Wave 4: Heavy Combat + Shotgun/Plasma Elite Flood + Carrier packs
    /// - Wave 5: Flood Horde Finale (Shielded Elite Combat Commanders + Carriers + Infection waves)
    pub fn pick_flood_archetype(
        set: u8,
        round: u8,
        wave: u8,
        stage: u8,
        slot: u8,
        bonus_round: bool,
    ) -> (u8, u8, f32, f32) {
        if bonus_round {
            // End-of-Set 45s Bonus Round: Infection Frenzy Blitz (swarms of Infection Forms + occasional Carriers!)
            if slot % 6 == 5 {
                return (ACTOR_FLOOD_CARRIER, 255, 1.0, 1.0);
            }
            return (ACTOR_FLOOD_INFECTION, 255, 1.0, 1.0);
        }
        let tier = (set.saturating_sub(1) * 3 + round.saturating_sub(1)) as f32;
        let shield_mult = (1.0 + tier * 0.15).min(2.2);
        let hp_mult = (1.0 + tier * 0.10).min(1.8);
        let higher_round = round >= 2 || set >= 2;
        let bloated_round = round >= 3 || set >= 2; // Round 3+ / Set 2+: BLOATED skull + iconic late-wave Rocket Flood!
        match wave {
            1 => {
                // Wave 1: Infection Form scouts + Human Combat vanguard
                match slot {
                    0 => (
                        ACTOR_FLOOD_COMBAT_HUMAN,
                        if higher_round { WeaponKind::Shotgun as u8 } else { WeaponKind::AssaultRifle as u8 },
                        1.0,
                        hp_mult,
                    ),
                    1 => (ACTOR_FLOOD_COMBAT_HUMAN, WeaponKind::Pistol as u8, 1.0, hp_mult),
                    _ => (ACTOR_FLOOD_INFECTION, 255, 1.0, 1.0),
                }
            }
            2 => {
                // Wave 2: Human Combat + first Carrier Form ambushes (stage >= 1 introduces Carriers!)
                if stage == 0 {
                    match slot {
                        0 => (ACTOR_FLOOD_COMBAT_HUMAN, WeaponKind::AssaultRifle as u8, 1.0, hp_mult),
                        1 => (ACTOR_FLOOD_COMBAT_HUMAN, WeaponKind::Shotgun as u8, 1.0, hp_mult),
                        2 => (ACTOR_FLOOD_COMBAT_HUMAN, WeaponKind::Pistol as u8, 1.0, hp_mult),
                        _ => (ACTOR_FLOOD_INFECTION, 255, 1.0, 1.0),
                    }
                } else {
                    match slot {
                        0 => (ACTOR_FLOOD_CARRIER, 255, 1.0, hp_mult),
                        1 => (ACTOR_FLOOD_COMBAT_HUMAN, WeaponKind::Shotgun as u8, 1.0, hp_mult),
                        2 => (ACTOR_FLOOD_COMBAT_HUMAN, WeaponKind::AssaultRifle as u8, 1.0, hp_mult),
                        _ => (ACTOR_FLOOD_INFECTION, 255, 1.0, 1.0),
                    }
                }
            }
            3 => {
                // Wave 3: Mixed Combat (Human + shielded Elite) + Carriers (+ extra Carrier in BLOATED / Rocket Flood in Set 2+)
                if stage == 0 {
                    match slot {
                        0 => (ACTOR_FLOOD_COMBAT_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult, hp_mult),
                        1 => (ACTOR_FLOOD_COMBAT_HUMAN, WeaponKind::AssaultRifle as u8, 1.0, hp_mult),
                        2 => (ACTOR_FLOOD_CARRIER, 255, 1.0, hp_mult),
                        3 if bloated_round => (ACTOR_FLOOD_CARRIER, 255, 1.0, hp_mult),
                        _ => (ACTOR_FLOOD_INFECTION, 255, 1.0, 1.0),
                    }
                } else {
                    match slot {
                        0 => (
                            ACTOR_FLOOD_COMBAT_HUMAN,
                            if set >= 2 { WeaponKind::RocketLauncher as u8 } else { WeaponKind::Shotgun as u8 },
                            1.0,
                            hp_mult,
                        ),
                        1 => (ACTOR_FLOOD_COMBAT_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult * 1.1, hp_mult),
                        2 => (ACTOR_FLOOD_CARRIER, 255, 1.0, hp_mult),
                        3 => (ACTOR_FLOOD_COMBAT_ELITE, WeaponKind::Needler as u8, shield_mult, hp_mult),
                        _ => (ACTOR_FLOOD_INFECTION, 255, 1.0, 1.0),
                    }
                }
            }
            4 => {
                // Wave 4: Heavy Combat + Shotgun/Plasma Elite Flood + Carrier packs (+ Rocket Flood in Round 3 / Set 2+!)
                match stage {
                    0 => match slot {
                        0 => (ACTOR_FLOOD_COMBAT_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult * 1.15, hp_mult),
                        1 => (ACTOR_FLOOD_CARRIER, 255, 1.0, hp_mult * 1.05),
                        2 => (ACTOR_FLOOD_COMBAT_HUMAN, WeaponKind::Shotgun as u8, 1.0, hp_mult * 1.05),
                        3 if bloated_round => (ACTOR_FLOOD_CARRIER, 255, 1.0, hp_mult * 1.05),
                        _ => (ACTOR_FLOOD_INFECTION, 255, 1.0, 1.0),
                    },
                    _ => match slot {
                        0 => (
                            ACTOR_FLOOD_COMBAT_HUMAN,
                            if bloated_round { WeaponKind::RocketLauncher as u8 } else { WeaponKind::Shotgun as u8 },
                            1.0,
                            hp_mult * 1.1,
                        ),
                        1 => (ACTOR_FLOOD_COMBAT_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult * 1.20, hp_mult * 1.1),
                        2 => (ACTOR_FLOOD_CARRIER, 255, 1.0, hp_mult * 1.1),
                        3 => (ACTOR_FLOOD_CARRIER, 255, 1.0, hp_mult * 1.1),
                        _ => (ACTOR_FLOOD_COMBAT_ELITE, WeaponKind::Shotgun as u8, shield_mult * 1.25, hp_mult * 1.1),
                    },
                }
            }
            _ => {
                // Wave 5: Flood Horde Finale (Shielded Elite Combat Commanders + Rocket Flood + Carriers + Infection waves!)
                match stage {
                    0 => match slot {
                        0 => (ACTOR_FLOOD_COMBAT_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult * 1.25, hp_mult * 1.1),
                        1 => (ACTOR_FLOOD_CARRIER, 255, 1.0, hp_mult * 1.1),
                        2 => (ACTOR_FLOOD_COMBAT_HUMAN, WeaponKind::Shotgun as u8, 1.0, hp_mult * 1.1),
                        _ => (ACTOR_FLOOD_INFECTION, 255, 1.0, 1.0),
                    },
                    1 => match slot {
                        0 => (ACTOR_FLOOD_COMBAT_ELITE, WeaponKind::PlasmaRifle as u8, shield_mult * 1.35, hp_mult * 1.15),
                        1 => (ACTOR_FLOOD_COMBAT_ELITE, WeaponKind::Needler as u8, shield_mult * 1.30, hp_mult * 1.15),
                        2 => (ACTOR_FLOOD_CARRIER, 255, 1.0, hp_mult * 1.15),
                        _ => (ACTOR_FLOOD_INFECTION, 255, 1.0, 1.0),
                    },
                    _ => match slot {
                        0 => (ACTOR_FLOOD_COMBAT_ELITE, WeaponKind::Shotgun as u8, shield_mult * 1.65, hp_mult * 1.25), // Elite Combat Commander!
                        1 => (
                            ACTOR_FLOOD_COMBAT_HUMAN,
                            if bloated_round { WeaponKind::RocketLauncher as u8 } else { WeaponKind::PlasmaRifle as u8 },
                            1.0,
                            hp_mult * 1.20,
                        ),
                        2 => (ACTOR_FLOOD_CARRIER, 255, 1.0, hp_mult * 1.20),
                        3 => (ACTOR_FLOOD_CARRIER, 255, 1.0, hp_mult * 1.20),
                        _ => (ACTOR_FLOOD_INFECTION, 255, 1.0, 1.0),
                    },
                }
            }
        }
    }
}

pub fn firefight_banner_text_for(kind: u8, is_flood: bool) -> &'static str {
    match kind {
        FF_BANNER_ROUND_COMPLETE => "ROUND COMPLETE  +1 LIFE",
        FF_BANNER_SET_COMPLETE => "SET COMPLETE  +1 LIFE",
        FF_BANNER_LAST_LIFE => "FINAL LIFE",
        FF_BANNER_GAME_OVER => "GAME OVER",
        FF_BANNER_BONUS_ROUND => "BONUS ROUND  (2X)",
        FF_BANNER_BONUS_COMPLETE => "BONUS COMPLETE  +1 LIFE",
        FF_BANNER_FLOOD_BONUS_ROUND => "BONUS ROUND  (2X)",
        FF_BANNER_SKULL_TOUGH_LUCK => {
            if is_flood {
                "ROUND COMPLETE +1 LIFE  [FRENZIED]"
            } else {
                "ROUND COMPLETE +1 LIFE  [TOUGH LUCK]"
            }
        }
        FF_BANNER_SKULL_CATCH => {
            if is_flood {
                "ROUND COMPLETE +1 LIFE  [BLOATED]"
            } else {
                "ROUND COMPLETE +1 LIFE  [CATCH]"
            }
        }
        FF_BANNER_SKULL_MYTHIC => "BONUS COMPLETE +1 LIFE  [MYTHIC]",
        _ => "",
    }
}

pub fn firefight_banner_text(kind: u8) -> &'static str {
    firefight_banner_text_for(kind, false)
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
        FF_POPUP_FLOOD_COMBAT => "COMBAT",
        FF_POPUP_FLOOD_CARRIER => "CARRIER",
        FF_POPUP_FLOOD_INFECTION => "INFECTION",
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
            mission_id: FIREFIGHT_HALO_MISSION_ID,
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
            coop_online: false,
            coop_player_count: 1,
            player_scores: [0; halo_net::play::firefight::FF_MAX_PLAYERS],
            enemy_sfx_cue: [0; halo_net::play::firefight::FF_MAX_WIRE_ENEMIES],
            guest_enemy_sfx_seen: [0; halo_net::play::firefight::FF_MAX_WIRE_ENEMIES],
            guest_dropship_phase: 0,
            spark_audio_started: false,
        };

        // Place Fort Supply Racks (Medkits, Sniper Rifle, Frag Grenades, Ammo) & launch Wave 1 Spirit Dropship onto LZ0!
        self.refresh_firefight_fort_pickups(col);
        self.refill_firefight_supplies();
        let cargo = FirefightState::dropship_squad_size(1, 0).min(wave1_total);
        self.launch_firefight_dropship_squad(cargo, Some(0), false);
        self.audio_queue.push_2d(pack_format::SoundId::TeleporterActivate, 0.65);
    }

    /// Initialize standalone Flood Firefight on the sliced 343 Guilty Spark (`ff_spark`, `c10.map` BSP 0) swamp basin.
    /// Zero campaign scripts, zero Cortana dialog, zero AI Marines, zero Spirit Dropships —
    /// pure creepy misty swamp survival against escalating Flood hordes emerging from perimeter fog-line ambush pockets!
    pub fn init_c10_firefight(&mut self, difficulty: Difficulty, col: Option<CollisionWorld<'_>>) {
        self.difficulty = difficulty;
        self.script_vm.mission_id = FIREFIGHT_SPARK_MISSION_ID;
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
        self.audio_queue.music_playing = false;

        // Clear all non-player bipeds, AI & vehicles cleanly (NO friendly Marines/soldiers, NO dropships!)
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

        let ppos = snap_to_floor(FF_C10_PLAYER_SPAWN, col);
        self.spawn_pos = ppos;
        self.spawn_facing = FF_C10_PLAYER_YAW;
        self.player_index = 0;
        self.bipeds[0] = Biped::human(ppos, FF_C10_PLAYER_YAW);
        self.bipeds[0].team = TEAM_HUMAN;
        self.bipeds[0].active_weapon = 0;
        self.bipeds[0].grenades = 2;
        self.bipeds[0].plasma_grenades = 2;
        self.bipeds[0].flashlight = true; // Auto-enable helmet beam in dark night swamp!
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
            mission_id: FIREFIGHT_SPARK_MISSION_ID,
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
            spawn_cooldown: 45, // Brief 1.5s eerie swamp tension before first fog-line Flood ambush!
            intermission_ticks: 0,
            banner_kind: FF_BANNER_FLOOD_WAVE_START,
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
            coop_online: false,
            coop_player_count: 1,
            player_scores: [0; halo_net::play::firefight::FF_MAX_PLAYERS],
            enemy_sfx_cue: [0; halo_net::play::firefight::FF_MAX_WIRE_ENEMIES],
            guest_enemy_sfx_seen: [0; halo_net::play::firefight::FF_MAX_WIRE_ENEMIES],
            guest_dropship_phase: 0,
            spark_audio_started: false,
        };

        // Place holdout supply racks (Shotgun, Health Packs, AR/Pistol, Ammo, Frags) & launch creepy swamp audio!
        self.refresh_firefight_fort_pickups(col);
        self.refill_firefight_supplies();
        self.audio_queue.script_sound_looping_start(pack_format::SoundId::FirefightSparkAmbience, 0.78);
    }

    /// Initialize 1..=4 player Online Co-op Firefight (`COVENANT FIREFIGHT`) on `ff_halo`.
    /// Preserves human Spartan seats `0..4`, reserves `bipeds[4..16]` exclusively for Covenant,
    /// scales difficulty dynamically by active player count, and launches Wave 1 Spirit Dropship.
    pub fn init_a30_firefight_coop(
        &mut self,
        active_humans: u8,
        col: Option<CollisionWorld<'_>>,
    ) {
        let pcnt = active_humans.clamp(1, halo_net::play::firefight::FF_MAX_PLAYERS as u8);
        let (eff_diff, _, _, _) = FirefightState::coop_scaling(pcnt);
        self.difficulty = eff_diff;
        self.script_vm.mission_id = FIREFIGHT_HALO_MISSION_ID;
        self.script_vm.current_bsp = 0;
        self.script_vm.banner_kind = 0;
        self.script_vm.banner_ticks = 0;
        self.hs_vm.loaded = false;
        self.hs_vm.cinematic_active = false;
        self.hs_vm.camera_control = false;
        self.hs_vm.letterbox = false;
        self.script_vm.cutscene.active = false;
        self.audio_queue.dialog_intro_played = true;
        self.audio_queue.dialog_combat_played = true;

        // Clear enemy & vehicle pools cleanly while preserving human co-op seats `0..4`!
        let first_ai = halo_net::play::firefight::FF_MAX_PLAYERS;
        for i in first_ai..MAX_BIPEDS {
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
        self.mp_first_strike_awarded = false;

        let wave1_total = FirefightState::wave_enemy_count_scaled(1, 1, 1, pcnt);
        let start_lives = if pcnt >= 3 { 7 } else { 5 };
        self.firefight = FirefightState {
            active: true,
            mission_id: FIREFIGHT_HALO_MISSION_ID,
            set: 1,
            round: 1,
            wave: 1,
            total_waves_cleared: 0,
            lives: start_lives,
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
            coop_online: true,
            coop_player_count: pcnt,
            player_scores: [0; halo_net::play::firefight::FF_MAX_PLAYERS],
            enemy_sfx_cue: [0; halo_net::play::firefight::FF_MAX_WIRE_ENEMIES],
            guest_enemy_sfx_seen: [0; halo_net::play::firefight::FF_MAX_WIRE_ENEMIES],
            guest_dropship_phase: 0,
            spark_audio_started: false,
        };

        self.refresh_firefight_fort_pickups(col);
        self.refill_firefight_supplies();
        let cargo = FirefightState::dropship_squad_size_scaled(1, 0, pcnt).min(wave1_total);
        self.launch_firefight_dropship_squad(cargo, Some(0), false);
    }

    /// Initialize 1..=4 player Online Co-op Flood Firefight (`FLOOD FIREFIGHT`) on `ff_spark` (343 Guilty Spark).
    /// Preserves human Spartan seats `0..4`, reserves `bipeds[4..16]` exclusively for Flood parasites,
    /// scales difficulty dynamically by active player count, and launches creepy swamp music & rain ambience.
    pub fn init_c10_firefight_coop(
        &mut self,
        active_humans: u8,
        col: Option<CollisionWorld<'_>>,
    ) {
        let pcnt = active_humans.clamp(1, halo_net::play::firefight::FF_MAX_PLAYERS as u8);
        let (eff_diff, _, _, _) = FirefightState::coop_scaling(pcnt);
        self.difficulty = eff_diff;
        self.script_vm.mission_id = FIREFIGHT_SPARK_MISSION_ID;
        self.script_vm.current_bsp = 0;
        self.script_vm.banner_kind = 0;
        self.script_vm.banner_ticks = 0;
        self.hs_vm.loaded = false;
        self.hs_vm.cinematic_active = false;
        self.hs_vm.camera_control = false;
        self.hs_vm.letterbox = false;
        self.script_vm.cutscene.active = false;
        self.audio_queue.dialog_intro_played = true;
        self.audio_queue.dialog_combat_played = true;
        self.audio_queue.music_playing = false;

        // Clear enemy & vehicle pools cleanly while preserving human co-op seats `0..4`!
        let first_ai = halo_net::play::firefight::FF_MAX_PLAYERS;
        for i in first_ai..MAX_BIPEDS {
            self.bipeds[i] = Biped::EMPTY;
            self.ai[i] = crate::ai::AiState::EMPTY;
        }
        for v in &mut self.vehicles {
            *v = crate::vehicle::Vehicle::EMPTY;
        }
        for pk in &mut self.pickups {
            *pk = SimPickup::EMPTY;
        }
        let ppos = snap_to_floor(FF_C10_PLAYER_SPAWN, col);
        self.spawn_pos = ppos;
        self.spawn_facing = FF_C10_PLAYER_YAW;
        for s in 0..halo_net::play::firefight::FF_MAX_PLAYERS {
            if self.bipeds[s].active && self.bipeds[s].is_player {
                self.bipeds[s].flashlight = true;
            }
        }

        let wave1_total = FirefightState::wave_enemy_count_scaled(1, 1, 1, pcnt);
        let start_lives = (5u8 + (pcnt.saturating_sub(1)) * 2).min(11);
        self.firefight = FirefightState {
            active: true,
            mission_id: FIREFIGHT_SPARK_MISSION_ID,
            set: 1,
            round: 1,
            wave: 1,
            total_waves_cleared: 0,
            lives: start_lives,
            score: 0,
            kills: 0,
            headshots: 0,
            wave_total: wave1_total,
            wave_spawned: 0,
            alive_enemies: 0,
            spawn_cooldown: 45,
            intermission_ticks: 0,
            banner_kind: FF_BANNER_FLOOD_WAVE_START,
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
            coop_online: true,
            coop_player_count: pcnt,
            player_scores: [0; halo_net::play::firefight::FF_MAX_PLAYERS],
            enemy_sfx_cue: [0; halo_net::play::firefight::FF_MAX_WIRE_ENEMIES],
            guest_enemy_sfx_seen: [0; halo_net::play::firefight::FF_MAX_WIRE_ENEMIES],
            guest_dropship_phase: 0,
            spark_audio_started: false,
        };

        self.refresh_firefight_fort_pickups(col);
        self.refill_firefight_supplies();
        self.audio_queue.script_sound_looping_start(pack_format::SoundId::FirefightSparkAmbience, 0.78);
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
                EQIP_SUB_PLASMA_GRENADE => {
                    if self.plasma_grenade_model_idx != u16::MAX {
                        self.plasma_grenade_model_idx
                    } else {
                        self.pickup_model_idx[6]
                    }
                }
                EQIP_SUB_AR_AMMO | EQIP_SUB_SHOTGUN_AMMO => self.pickup_model_idx[7],
                EQIP_SUB_PISTOL_AMMO => self.pickup_model_idx[8],
                _ => u16::MAX,
            }
        }
    }

    /// Spawn/refresh authentic ODST/Reach holdout supplies:
    /// - `ff_halo`: 2× Health Packs, Sniper Rifle, Frag Grenades, AR/Pistol Ammo atop the First Structure.
    /// - `ff_spark`: M90 Shotgun, 2× Health Packs, Frag Grenades, AR/Pistol Ammo, AR & Pistol in the swamp clearing!
    pub fn refresh_firefight_fort_pickups(&mut self, col: Option<CollisionWorld<'_>>) {
        let racks: &[(bool, u8, [f32; 3], f32)] = if self.firefight.is_flood_firefight() {
            &SPARK_SUPPLY_RACKS
        } else {
            &FORT_SUPPLY_RACKS
        };
        for &(is_weapon, subtype, raw_pos, yaw) in racks {
            let pos = snap_to_floor(raw_pos, col);
            let mid = self.lookup_pickup_model_idx(is_weapon, subtype);
            let (loaded, reserve) = if is_weapon {
                match subtype {
                    1 => (12, 48), // M6D Pistol
                    4 => (4, 16),  // Sniper Rifle
                    7 => (12, 36), // M90 Shotgun
                    _ => (60, 180),
                }
            } else {
                match subtype {
                    EQIP_SUB_AR_AMMO => (0, 60),
                    EQIP_SUB_PISTOL_AMMO => (0, 24),
                    EQIP_SUB_SHOTGUN_AMMO => (0, 12),
                    EQIP_SUB_FRAG_GRENADE | EQIP_SUB_PLASMA_GRENADE => (0, 1),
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

    /// Pick a verified flat valley Landing Zone rotated away from `last_lz_idx` and far from all living players.
    fn pick_dropship_lz(&self, force_lz: Option<u8>) -> usize {
        if let Some(lz) = force_lz {
            return (lz as usize) % DROPSHIP_LZS.len();
        }
        let mut best_idx = ((self.firefight.last_lz_idx.wrapping_add(1)) as usize) % DROPSHIP_LZS.len();
        let mut best_score = -1.0f32;
        for (i, lz) in DROPSHIP_LZS.iter().enumerate() {
            if i as u8 == self.firefight.last_lz_idx {
                continue; // Always rotate LZs between consecutive drops like ODST / Reach!
            }
            let (_, nearest_p) = self.nearest_firefight_human(lz.hover);
            let dx = lz.hover[0] - nearest_p[0];
            let dy = lz.hover[1] - nearest_p[1];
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

    /// Find the nearest living human Spartan (co-op aware) to `pos`.
    pub(crate) fn nearest_firefight_human(&self, pos: [f32; 3]) -> (usize, [f32; 3]) {
        let mut target_pi = self.player_index;
        let mut best_pd2 = f32::INFINITY;
        let search_end = if self.firefight.coop_online {
            halo_net::play::firefight::FF_MAX_PLAYERS
        } else {
            self.player_index + 1
        };
        let search_start = if self.firefight.coop_online { 0 } else { self.player_index };
        for pi in search_start..search_end.min(MAX_BIPEDS) {
            let pb = &self.bipeds[pi];
            if pb.active && pb.health > 0.0 && pb.is_player {
                let dx = pb.pos[0] - pos[0];
                let dy = pb.pos[1] - pos[1];
                let d2 = dx * dx + dy * dy;
                if d2 < best_pd2 {
                    best_pd2 = d2;
                    target_pi = pi;
                }
            }
        }
        (target_pi, self.bipeds[target_pi].pos)
    }

    /// Spawn one Covenant trooper and board them physically inside Spirit troop-bay `bay` (`0..6`),
    /// OR eject them directly from the hovering bay (`boarded == false`, used for Bonus Round refills).
    fn spawn_firefight_bay_trooper(&mut self, vi: usize, bay: u8, boarded: bool) -> bool {
        if vi >= MAX_VEHICLES || !self.vehicles[vi].active {
            return false;
        }
        let v = self.vehicles[vi];
        let (bay_pos, bay_yaw, out_xy) = spirit_bay_world_pose(&v, bay as usize);
        let players = if self.firefight.coop_online {
            self.firefight.coop_player_count.max(1)
        } else {
            1
        };
        let (_, coop_sh_mult, coop_hp_mult, _) = FirefightState::coop_scaling(players);
        let (mut ak, mut wk, mut shield_mult, mut armor_tint) = FirefightState::pick_enemy_archetype(
            self.firefight.set,
            self.firefight.round,
            self.firefight.wave,
            self.firefight.wave_drop_stage,
            bay,
            self.firefight.bonus_round,
        );
        if !self.firefight.bonus_round && players >= 2 {
            if players >= 2 && self.firefight.wave == 1 && bay == 0 {
                ak = ACTOR_ELITE;
                wk = WeaponKind::PlasmaRifle as u8;
                armor_tint = if players >= 4 { 1 } else { 0 };
            } else if players >= 3 && ak == ACTOR_ELITE && armor_tint == 0 && self.firefight.wave >= 2 {
                armor_tint = 1;
            } else if players >= 4 && ak == ACTOR_ELITE && bay == 0 && self.firefight.wave >= 4 {
                armor_tint = 4;
            }
        }
        shield_mult *= coop_sh_mult;
        let mythic = self.firefight.has_skull(FF_SKULL_MYTHIC);
        if mythic {
            shield_mult *= 1.35;
        }
        let idx = match self.spawn_ai_actor(ak, TEAM_COVENANT, wk, bay_pos, bay_yaw, 0, 0) {
            Ok(i) => i,
            Err(_) => {
                if !self.reclaim_oldest_dead_ai() {
                    return false;
                }
                match self.spawn_ai_actor(ak, TEAM_COVENANT, wk, bay_pos, bay_yaw, 0, 0) {
                    Ok(i) => i,
                    Err(_) => return false,
                }
            }
        };
        let mut hp_mult = coop_hp_mult;
        if mythic {
            hp_mult *= 1.35;
        }
        if hp_mult > 1.01 {
            let hp = (self.bipeds[idx].max_health * hp_mult).min(260.0);
            self.bipeds[idx].max_health = hp;
            self.bipeds[idx].health = hp;
        }
        if self.bipeds[idx].max_shield > 0.0 {
            let s = (self.bipeds[idx].max_shield * shield_mult).min(300.0);
            self.bipeds[idx].max_shield = s;
            self.bipeds[idx].shield = s;
        }
        if ak == ACTOR_ELITE && armor_tint != 0 {
            self.bipeds[idx].armor_color = armor_tint;
        }
        let (target_pi, ppos) = self.nearest_firefight_human(bay_pos);
        self.bipeds[idx].sleeping = false;
        self.bipeds[idx].on_ground = false;
        self.bipeds[idx].dropship_safe_fall_ticks = 60;
        self.ai[idx].target_idx = target_pi as i16;
        self.ai[idx].last_known_pos = ppos;
        self.ai[idx].home_pos = FF_A30_PLAYER_SPAWN;
        if boarded {
            self.bipeds[idx].riding_obj_name_idx = FF_DROPSHIP_RIDE_BASE + (bay as i16 % 6);
            self.bipeds[idx].vel = [0.0; 3];
            self.ai[idx].seen_target = false;
        } else {
            self.bipeds[idx].riding_obj_name_idx = -1;
            self.bipeds[idx].vel = [out_xy[0] * 1.9, out_xy[1] * 1.9, -0.85];
            self.ai[idx].seen_target = true;
            if bay % 2 == 0 || ak == ACTOR_ELITE {
                match ak {
                    ACTOR_ELITE => self.audio_queue.push_3d(pack_format::SoundId::EliteAlert, bay_pos, 0.96),
                    ACTOR_GRUNT => self.audio_queue.push_3d(pack_format::SoundId::GruntAlert, bay_pos, 0.88),
                    ACTOR_JACKAL => self.audio_queue.push_3d(pack_format::SoundId::JackalAlert, bay_pos, 0.88),
                    _ => {}
                }
            }
        }
        self.firefight.wave_spawned = self.firefight.wave_spawned.saturating_add(1);
        true
    }

    /// Release any Covenant trooper currently riding in Spirit bay `bay` (`0..6`), launching them
    /// outward out of the twin side doors with fall-damage protection and battle cries!
    fn release_firefight_bay_trooper(&mut self, vi: usize, bay: u8) -> bool {
        if vi >= MAX_VEHICLES || !self.vehicles[vi].active {
            return false;
        }
        let ride_tag = FF_DROPSHIP_RIDE_BASE + (bay as i16 % 6);
        let first_ai = if self.firefight.coop_online {
            halo_net::play::firefight::FF_MAX_PLAYERS
        } else {
            1
        };
        let mut found = None;
        for bi in first_ai..MAX_BIPEDS {
            if self.bipeds[bi].active
                && self.bipeds[bi].health > 0.0
                && self.bipeds[bi].riding_obj_name_idx == ride_tag
            {
                found = Some(bi);
                break;
            }
        }
        let Some(bi) = found else { return false };
        let v = self.vehicles[vi];
        let (bay_pos, bay_yaw, out_xy) = spirit_bay_world_pose(&v, bay as usize);
        let (target_pi, ppos) = self.nearest_firefight_human(bay_pos);
        let b = &mut self.bipeds[bi];
        b.riding_obj_name_idx = -1;
        b.pos = bay_pos;
        b.yaw = bay_yaw;
        b.vel = [out_xy[0] * 1.9, out_xy[1] * 1.9, -0.85];
        b.on_ground = false;
        b.sleeping = false;
        b.dropship_safe_fall_ticks = 60;
        self.ai[bi].seen_target = true;
        self.ai[bi].target_idx = target_pi as i16;
        self.ai[bi].last_known_pos = ppos;
        self.ai[bi].home_pos = FF_A30_PLAYER_SPAWN;
        let ak = self.ai[bi].actor_kind;
        if bay == 0 || ak == ACTOR_ELITE || (bay % 2 == 1) {
            match ak {
                ACTOR_ELITE => self.audio_queue.push_3d(pack_format::SoundId::EliteAlert, bay_pos, 0.96),
                ACTOR_GRUNT => self.audio_queue.push_3d(pack_format::SoundId::GruntAlert, bay_pos, 0.88),
                ACTOR_JACKAL => self.audio_queue.push_3d(pack_format::SoundId::JackalAlert, bay_pos, 0.88),
                _ => {}
            }
        }
        true
    }

    /// Release any remaining Spirit riders immediately (safety guard on departure or despawn).
    fn release_all_firefight_riders(&mut self, vi: Option<usize>) {
        let first_ai = if self.firefight.coop_online {
            halo_net::play::firefight::FF_MAX_PLAYERS
        } else {
            1
        };
        for bi in first_ai..MAX_BIPEDS {
            let r = self.bipeds[bi].riding_obj_name_idx;
            if self.bipeds[bi].active && r >= FF_DROPSHIP_RIDE_BASE && r < FF_DROPSHIP_RIDE_BASE + 6 {
                let bay = (r - FF_DROPSHIP_RIDE_BASE) as usize;
                let out_xy = vi
                    .filter(|&i| i < MAX_VEHICLES && self.vehicles[i].active)
                    .map(|i| spirit_bay_world_pose(&self.vehicles[i], bay).2)
                    .unwrap_or([0.0, 0.0]);
                let pos = self.bipeds[bi].pos;
                let (target_pi, ppos) = self.nearest_firefight_human(pos);
                let b = &mut self.bipeds[bi];
                b.riding_obj_name_idx = -1;
                b.on_ground = false;
                b.sleeping = false;
                b.dropship_safe_fall_ticks = 60;
                b.vel = [out_xy[0] * 1.6, out_xy[1] * 1.6, -0.85];
                self.ai[bi].seen_target = true;
                self.ai[bi].target_idx = target_pi as i16;
                self.ai[bi].last_known_pos = ppos;
            }
        }
    }

    /// Sync every alive trooper riding aboard Spirit `vi` rigidly to their live twin-bay seat!
    fn sync_firefight_dropship_riders(&mut self, vi: usize) -> u8 {
        if vi >= MAX_VEHICLES || !self.vehicles[vi].active {
            return 0;
        }
        let v = self.vehicles[vi];
        let first_ai = if self.firefight.coop_online {
            halo_net::play::firefight::FF_MAX_PLAYERS
        } else {
            1
        };
        let mut aboard = 0u8;
        for bi in first_ai..MAX_BIPEDS {
            let r = self.bipeds[bi].riding_obj_name_idx;
            if self.bipeds[bi].active && r >= FF_DROPSHIP_RIDE_BASE && r < FF_DROPSHIP_RIDE_BASE + 6 {
                if self.bipeds[bi].health <= 0.0 {
                    // Sniped out of the Spirit's troop bay — fall freely to the grass!
                    self.bipeds[bi].riding_obj_name_idx = -1;
                    self.bipeds[bi].on_ground = false;
                    continue;
                }
                let bay = (r - FF_DROPSHIP_RIDE_BASE) as usize;
                let (bpos, byaw, _) = spirit_bay_world_pose(&v, bay);
                let b = &mut self.bipeds[bi];
                b.pos = bpos;
                b.yaw = byaw;
                b.vel = v.vel;
                b.on_ground = false;
                b.sleeping = false;
                aboard = aboard.saturating_add(1);
            }
        }
        aboard
    }

    /// Launch a Covenant Spirit Dropship carrying `cargo` Covenant troopers visibly inside its twin
    /// side troop bays into one of the 4 far-out valley LZs (`25–30 wu` from the fort). During Phase 2
    /// (`hover_drop`), the Spirit hovers ~4m above the grass and drops its fireteam one-by-one out of
    /// alternating Port & Starboard bays before banking slowly out over the canyon ridge!
    pub fn launch_firefight_dropship_squad(
        &mut self,
        cargo: u8,
        force_lz: Option<u8>,
        announce_reinforcements: bool,
    ) {
        if self.firefight.dropship_idx >= 0 {
            let prev = self.firefight.dropship_idx as usize;
            self.release_all_firefight_riders(Some(prev));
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
            self.firefight.dropship_phase = 1; // inbound carrying boarded fireteam
            self.firefight.dropship_timer = 0;
            self.firefight.dropship_lz_idx = lz_idx as u8;
            self.firefight.last_lz_idx = lz_idx as u8;
            self.firefight.dropship_bay_cursor = 0;
            self.firefight.spawn_cooldown = 0;

            // Physically board the Covenant squad into the Spirit's twin side troop bays on entry!
            let want_board = if self.firefight.bonus_round {
                6u8
            } else {
                let rem = self.firefight.wave_total.saturating_sub(self.firefight.wave_spawned);
                cargo.min(6).min(rem)
            };
            let mut boarded = 0u8;
            for bay in 0..want_board {
                if self.spawn_firefight_bay_trooper(vi, bay, true) {
                    boarded += 1;
                }
            }
            if !self.firefight.bonus_round && boarded == 0 {
                // Pool momentarily full (e.g. pending corpses) — abort empty sortie and retry next tick!
                self.vehicles[vi] = crate::vehicle::Vehicle::EMPTY;
                self.firefight.dropship_idx = -1;
                self.firefight.dropship_phase = 0;
                self.firefight.dropship_cargo = 0;
                return;
            }
            self.firefight.dropship_cargo = if self.firefight.bonus_round { 255 } else { boarded };
            self.audio_queue.push_3d(pack_format::SoundId::CovenantDropship, lz.entry, 0.92);
            if announce_reinforcements {
                self.firefight.trigger_banner(FF_BANNER_REINFORCEMENTS, 95);
                self.audio_queue.push_2d(pack_format::SoundId::TeleporterActivate, 0.55);
            }
        }
    }

    /// Animate the Covenant Spirit Dropship: Inbound (carrying boarded troops) -> Low Hover &
    /// Alternating Twin-Bay Drop -> Heavy Cruiser Bank-Out Departure.
    fn step_firefight_dropship(&mut self, _col: CollisionWorld<'_>, alive_enemies: &mut usize) {
        let di = self.firefight.dropship_idx;
        if di < 0 || (di as usize) >= MAX_VEHICLES {
            return;
        }
        let vi = di as usize;
        if !self.vehicles[vi].active || self.vehicles[vi].kind != VehicleKind::CovenantDropship {
            self.release_all_firefight_riders(None);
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
                // Inbound swoop from far canyon ridge down to LZ hover: NEVER drops early before arrival!
                let vp = self.vehicles[vi].pos;
                let rx = lz.hover[0] - vp[0];
                let ry = lz.hover[1] - vp[1];
                let rz = lz.hover[2] - vp[2];
                if (rx * rx + ry * ry + rz * rz) < 1.3 * 1.3 || t >= 240 {
                    self.firefight.dropship_phase = 2;
                    self.firefight.dropship_timer = 0;
                    self.firefight.dropship_bay_cursor = 0;
                    self.firefight.spawn_cooldown = 18; // 0.6s hover stabilization & bay-door opening hold!
                    self.audio_queue.push_3d(pack_format::SoundId::CovenantDropship, lz.hover, 0.96);
                }
                lz.hover
            }
            2 => {
                // Hover low over flat LZ & drop carried Covenant one-by-one out of alternating twin bays!
                let mut aboard = self.sync_firefight_dropship_riders(vi);
                if self.firefight.bonus_round {
                    if self.firefight.spawn_cooldown > 0 {
                        self.firefight.spawn_cooldown -= 1;
                    } else if aboard > 0 {
                        let bay = self.firefight.dropship_bay_cursor;
                        self.firefight.dropship_bay_cursor = (bay + 1) % 6;
                        if self.release_firefight_bay_trooper(vi, bay) {
                            self.firefight.spawn_cooldown = 10;
                        }
                    } else if *alive_enemies < 9 {
                        let bay = self.firefight.dropship_bay_cursor;
                        self.firefight.dropship_bay_cursor = (bay + 1) % 6;
                        if self.spawn_firefight_bay_trooper(vi, bay, false) {
                            *alive_enemies += 1;
                            self.firefight.spawn_cooldown = 18;
                        } else {
                            self.firefight.spawn_cooldown = 12;
                        }
                    }
                } else if aboard > 0 {
                    if self.firefight.spawn_cooldown > 0 {
                        self.firefight.spawn_cooldown -= 1;
                    } else {
                        // Advance through bays 0..6 until we release the next alive rider
                        let mut released = false;
                        for _ in 0..6 {
                            let bay = self.firefight.dropship_bay_cursor;
                            self.firefight.dropship_bay_cursor = (bay + 1) % 6;
                            if self.release_firefight_bay_trooper(vi, bay) {
                                aboard = aboard.saturating_sub(1);
                                released = true;
                                break;
                            }
                        }
                        self.firefight.dropship_cargo = aboard;
                        if released {
                            self.firefight.spawn_cooldown = 10; // Authentic 0.33s alternating Port/Starboard drop cadence!
                            if aboard == 0 {
                                self.firefight.dropship_timer = 0; // Start 1.3s post-drop hold before lift-off
                            }
                        } else {
                            self.firefight.dropship_cargo = 0;
                            self.firefight.dropship_timer = 0;
                        }
                    }
                } else {
                    self.firefight.dropship_cargo = 0;
                    if t >= 40 {
                        // Squad dropped & dispersed cleanly beneath the hull (~1.3s hold) -> lift off & depart!
                        self.firefight.dropship_phase = 3;
                        self.firefight.dropship_timer = 0;
                        self.firefight.wave_drop_stage = self.firefight.wave_drop_stage.saturating_add(1);
                    }
                }
                [lz.hover[0], lz.hover[1], lz.hover[2] + crate::sim_sin_cos((t as f32) * 0.08).0 * 0.22]
            }
            _ => {
                // Majestic slow Spirit lift-off & cruise out over the far canyon ridge (~12-14s total):
                // first 1.5s rises gently straight up from the LZ, then glides slowly away to `lz.exit`.
                self.release_all_firefight_riders(Some(vi));
                let vp = self.vehicles[vi].pos;
                let ex = lz.exit[0] - vp[0];
                let ey = lz.exit[1] - vp[1];
                let ez = lz.exit[2] - vp[2];
                if t >= 440 || (ex * ex + ey * ey + ez * ez) < 3.5 * 3.5 {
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
            1 => 13.5,
            2 => 2.4,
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
        if dist > 0.20 {
            let spd = (dist * if departing { 0.85 } else { 1.45 }).min(max_spd);
            let inv = 1.0 / dist;
            let want_vel = [dx * inv * spd, dy * inv * spd, dz * inv * spd];
            if departing {
                // Heavy inertia easing so liftoff & turn-out feel weighty with zero sudden lurch
                v.vel[0] += (want_vel[0] - v.vel[0]) * 0.06;
                v.vel[1] += (want_vel[1] - v.vel[1]) * 0.06;
                v.vel[2] += (want_vel[2] - v.vel[2]) * 0.06;
            } else {
                v.vel[0] += (want_vel[0] - v.vel[0]) * 0.22;
                v.vel[1] += (want_vel[1] - v.vel[1]) * 0.22;
                v.vel[2] += (want_vel[2] - v.vel[2]) * 0.22;
            }
            v.pos[0] += v.vel[0] * crate::DT;
            v.pos[1] += v.vel[1] * crate::DT;
            v.pos[2] += v.vel[2] * crate::DT;
            if self.firefight.dropship_phase == 1 {
                // Smoothly bank along approach trajectory, then swing nose toward fort as it flares into hover!
                let want_yaw = if dist < 8.5 { lz.hover_yaw } else { crate::lib_atan2(dy, dx) };
                let mut dyaw = want_yaw - v.yaw;
                while dyaw > core::f32::consts::PI { dyaw -= core::f32::consts::TAU; }
                while dyaw < -core::f32::consts::PI { dyaw += core::f32::consts::TAU; }
                v.yaw += dyaw * 0.09;
                v.roll = (dyaw * 0.42).clamp(-0.30, 0.30);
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
                v.yaw += dyaw * 0.10;
                v.roll *= 0.88;
            }
            v.pitch = (v.vel[2] * 0.028).clamp(-0.15, 0.15);
        } else {
            v.vel = [0.0; 3];
            v.roll *= 0.88;
            v.pitch *= 0.88;
        }
        // Keep all boarded Covenant locked pixel-tight to the Spirit's live moving twin troop bays!
        self.sync_firefight_dropship_riders(vi);
    }

    /// ODST / Reach Last-3-Hostiles navpoint: returns head position of nearest living deployed
    /// Covenant when `<= 3` enemies remain so players never hunt stragglers behind rocks!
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
        // On online co-op guests, `wave_total` isn't replicated over the wire so `remaining_enemies()`
        // only sees currently alive enemies — restrict guest navpoint to the final lone straggler
        // when no dropship is inbound/hovering so it never flashes prematurely mid-wave!
        if self.firefight.coop_online
            && self.firefight.wave_total == 0
            && (self.firefight.alive_enemies > 1 || matches!(self.firefight.dropship_phase, 1 | 2))
        {
            return None;
        }
        let ppos = self.bipeds[self.player_index].pos;
        let mut best: Option<(f32, [f32; 3])> = None;
        for i in 1..MAX_BIPEDS {
            let b = &self.bipeds[i];
            if b.active && b.health > 0.0 && is_firefight_enemy_team(b.team) && b.riding_obj_name_idx < 0 {
                let dx = b.pos[0] - ppos[0];
                let dy = b.pos[1] - ppos[1];
                let d2 = dx * dx + dy * dy;
                if best.is_none_or(|(bd, _)| d2 < bd) {
                    let head_z = if b.model_id == 23 { 0.35 } else { 0.85 };
                    best = Some((d2, [b.pos[0], b.pos[1], b.pos[2] + head_z]));
                }
            }
        }
        best.map(|(_, pos)| pos)
    }

    fn award_firefight_team_bonus(&mut self, pts: u32) {
        self.firefight.score = self.firefight.score.saturating_add(pts);
        if self.firefight.coop_online {
            for s in 0..halo_net::play::firefight::FF_MAX_PLAYERS {
                if self.bipeds[s].active && self.bipeds[s].is_player {
                    self.firefight.player_scores[s] = self.firefight.player_scores[s].saturating_add(pts);
                }
            }
        } else {
            let pi = self.player_index.min(halo_net::play::firefight::FF_MAX_PLAYERS - 1);
            self.firefight.player_scores[pi] = self.firefight.player_scores[pi].saturating_add(pts);
        }
    }

    fn refill_firefight_supplies(&mut self) {
        let range_end = if self.firefight.coop_online {
            halo_net::play::firefight::FF_MAX_PLAYERS
        } else {
            self.player_index + 1
        };
        let range_start = if self.firefight.coop_online { 0 } else { self.player_index };
        for pi in range_start..range_end.min(MAX_BIPEDS) {
            if self.bipeds[pi].active && self.bipeds[pi].health > 0.0 && self.bipeds[pi].is_player {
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
    }

    /// Award Firefight points, floating score popups, and Grunt Birthday Party bursts when enemies die.
    /// Credits both squad score and the killer's individual accumulated leaderboard score!
    pub fn on_firefight_enemy_killed(&mut self, killer_idx: usize, victim_idx: usize, headshot: bool) {
        if !self.firefight.active || self.firefight.game_over {
            return;
        }
        if victim_idx >= MAX_BIPEDS || !is_firefight_enemy_team(self.bipeds[victim_idx].team) {
            return;
        }
        let ak = self.ai[victim_idx].actor_kind;
        let (base, pkind): (u32, u8) = match ak {
            ACTOR_ELITE => (250, FF_POPUP_ELITE),
            ACTOR_JACKAL => (150, FF_POPUP_JACKAL),
            ACTOR_FLOOD_COMBAT_ELITE => (250, FF_POPUP_FLOOD_COMBAT),
            ACTOR_FLOOD_COMBAT_HUMAN => (175, FF_POPUP_FLOOD_COMBAT),
            ACTOR_FLOOD_CARRIER => (200, FF_POPUP_FLOOD_CARRIER),
            ACTOR_FLOOD_INFECTION => (50, FF_POPUP_FLOOD_INFECTION),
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
        if killer_idx < halo_net::play::firefight::FF_MAX_PLAYERS {
            self.firefight.player_scores[killer_idx] =
                self.firefight.player_scores[killer_idx].saturating_add(pts);
        }
        self.firefight.kills = self.firefight.kills.saturating_add(1);

        // Grunt Birthday Party skull (`ff_halo`) vs Popcorn Frenzy Carrier Bonus (`ff_spark`)!
        let birthday = !self.firefight.is_flood_firefight()
            && headshot
            && ak == ACTOR_GRUNT
            && self.firefight.has_skull(FF_SKULL_GRUNT_BIRTHDAY);
        let flood_popcorn = self.firefight.is_flood_firefight()
            && self.firefight.bonus_round
            && ak == ACTOR_FLOOD_CARRIER;
        if birthday {
            let vpos = self.bipeds[victim_idx].pos;
            let burst_pos = [vpos[0], vpos[1], vpos[2] + 0.65];
            self.firefight.score = self.firefight.score.saturating_add(200);
            if killer_idx < halo_net::play::firefight::FF_MAX_PLAYERS {
                self.firefight.player_scores[killer_idx] =
                    self.firefight.player_scores[killer_idx].saturating_add(200);
            }
            self.audio_queue.push_3d(pack_format::SoundId::NeedlerSupercombine, burst_pos, 0.95);
            if killer_idx == self.player_index {
                self.firefight.push_popup(FF_POPUP_BIRTHDAY, (pts + 200).min(u16::MAX as u32) as u16);
            }
        } else if flood_popcorn {
            self.firefight.score = self.firefight.score.saturating_add(100);
            if killer_idx < halo_net::play::firefight::FF_MAX_PLAYERS {
                self.firefight.player_scores[killer_idx] =
                    self.firefight.player_scores[killer_idx].saturating_add(100);
            }
            if killer_idx == self.player_index {
                self.firefight.push_popup(FF_POPUP_FLOOD_CARRIER, (pts + 100).min(u16::MAX as u32) as u16);
            }
        } else if killer_idx == self.player_index {
            if headshot {
                self.firefight.push_popup(FF_POPUP_HEADSHOT, pts.min(u16::MAX as u32) as u16);
            } else {
                self.firefight.push_popup(pkind, pts.min(u16::MAX as u32) as u16);
            }
        }
        if headshot {
            self.firefight.headshots = self.firefight.headshots.saturating_add(1);
        }
    }

    /// Free the oldest dead AI corpse slot when the biped pool is full.
    pub(crate) fn reclaim_oldest_dead_ai(&mut self) -> bool {
        let first_ai = if self.firefight.coop_online {
            halo_net::play::firefight::FF_MAX_PLAYERS
        } else {
            1
        };
        let end_ai = if self.firefight.coop_online {
            (first_ai + halo_net::play::firefight::FF_MAX_WIRE_ENEMIES).min(MAX_BIPEDS)
        } else {
            MAX_BIPEDS
        };
        let mut best: Option<(usize, u16)> = None;
        for i in first_ai..end_ai {
            let flood_pending = self.ai[i].flood_feign_ticks > 0
                || (self.ai[i].carrier_swell_ticks > 0 && !self.ai[i].carrier_detonated);
            if self.bipeds[i].active && self.bipeds[i].health <= 0.0 && !self.bipeds[i].is_player && !flood_pending {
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
        let players = if self.firefight.coop_online {
            self.firefight.coop_player_count.max(1)
        } else {
            1
        };
        let (_, coop_sh_mult, coop_hp_mult, _) = FirefightState::coop_scaling(players);
        let (mut ak, mut wk, mut shield_mult, mut armor_tint) = FirefightState::pick_enemy_archetype(
            self.firefight.set,
            self.firefight.round,
            self.firefight.wave,
            self.firefight.wave_drop_stage,
            slot_in_drop,
            self.firefight.bonus_round,
        );
        // Co-op dynamic escalation: more players bring tougher Covenant ranks earlier!
        if !self.firefight.bonus_round && players >= 2 {
            if players >= 2 && self.firefight.wave == 1 && slot_in_drop == 0 {
                ak = ACTOR_ELITE;
                wk = WeaponKind::PlasmaRifle as u8;
                armor_tint = if players >= 4 { 1 } else { 0 }; // Crimson Major on 4P Wave 1!
            } else if players >= 3 && ak == ACTOR_ELITE && armor_tint == 0 && self.firefight.wave >= 2 {
                armor_tint = 1; // Promote Blue Minors -> Crimson Majors for 3-4P squads
            } else if players >= 4 && ak == ACTOR_ELITE && slot_in_drop == 0 && self.firefight.wave >= 4 {
                armor_tint = 4; // Early Gold Zealot Commander for full 4-player squads!
            }
        }
        shield_mult *= coop_sh_mult;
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

        // Target the nearest living human Spartan (co-op aware!)
        let mut target_pi = self.player_index;
        let mut best_pd2 = f32::INFINITY;
        let search_end = if self.firefight.coop_online {
            halo_net::play::firefight::FF_MAX_PLAYERS
        } else {
            self.player_index + 1
        };
        let search_start = if self.firefight.coop_online { 0 } else { self.player_index };
        for pi in search_start..search_end.min(MAX_BIPEDS) {
            let pb = &self.bipeds[pi];
            if pb.active && pb.health > 0.0 && pb.is_player {
                let dx = pb.pos[0] - pos[0];
                let dy = pb.pos[1] - pos[1];
                let d2 = dx * dx + dy * dy;
                if d2 < best_pd2 {
                    best_pd2 = d2;
                    target_pi = pi;
                }
            }
        }
        let ppos = self.bipeds[target_pi].pos;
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

        // Apply co-op health scaling, wave shield, Mythic health scaling, and Elite Major/Zealot rank armor colors!
        let mut hp_mult = coop_hp_mult;
        if mythic {
            hp_mult *= 1.35;
        }
        if hp_mult > 1.01 {
            let hp = (self.bipeds[idx].max_health * hp_mult).min(260.0);
            self.bipeds[idx].max_health = hp;
            self.bipeds[idx].health = hp;
        }
        if self.bipeds[idx].max_shield > 0.0 {
            let s = (self.bipeds[idx].max_shield * shield_mult).min(300.0);
            self.bipeds[idx].max_shield = s;
            self.bipeds[idx].shield = s;
        }
        if ak == ACTOR_ELITE && armor_tint != 0 {
            self.bipeds[idx].armor_color = armor_tint;
        }
        self.ai[idx].seen_target = true;
        self.ai[idx].target_idx = target_pi as i16;
        self.ai[idx].last_known_pos = ppos;
        self.ai[idx].home_pos = FF_A30_PLAYER_SPAWN;
        // Authentic Halo CE Covenant landing battle cries when troopers drop from the Spirit!
        if slot_in_drop == 0 || ak == ACTOR_ELITE {
            match ak {
                ACTOR_ELITE => self.audio_queue.push_3d(pack_format::SoundId::EliteAlert, pos, 0.96),
                ACTOR_GRUNT => self.audio_queue.push_3d(pack_format::SoundId::GruntAlert, pos, 0.88),
                ACTOR_JACKAL => self.audio_queue.push_3d(pack_format::SoundId::JackalAlert, pos, 0.88),
                _ => {}
            }
        }
        self.firefight.wave_spawned = self.firefight.wave_spawned.saturating_add(1);
        true
    }

    /// Spawn a Bonus Round secondary flanker from the perimeter corridor farthest from all living players.
    fn spawn_flank_corridor_enemy(&mut self, col: CollisionWorld<'_>) -> bool {
        let mut best_corr = 0usize;
        let mut best_d2 = -1.0f32;
        for (ci, corr) in FLANK_CORRIDORS.iter().enumerate() {
            let (_, nearest_p) = self.nearest_firefight_human(corr[0].0);
            let dx = corr[0].0[0] - nearest_p[0];
            let dy = corr[0].0[1] - nearest_p[1];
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

    /// Choose a perimeter fog-line ambush pocket in `ff_spark` rotated away from `last_lz_idx`,
    /// preferring pockets `>= 18 wu` from EVERY living co-op player AND outside their forward sightline
    /// so Flood creepily emerge out of the swamp fog instead of popping in front of any player's face!
    fn pick_spark_ambush_pocket(&self) -> usize {
        let search_start = if self.firefight.coop_online { 0 } else { self.player_index };
        let search_end = if self.firefight.coop_online {
            halo_net::play::firefight::FF_MAX_PLAYERS.min(MAX_BIPEDS)
        } else {
            (self.player_index + 1).min(MAX_BIPEDS)
        };
        let mut best_idx = ((self.firefight.last_lz_idx.wrapping_add(1)) as usize) % SPARK_AMBUSH_POCKETS.len();
        let mut best_score = -1.0e9f32;
        for (i, &(pos, _)) in SPARK_AMBUSH_POCKETS.iter().enumerate() {
            if i as u8 == self.firefight.last_lz_idx {
                continue;
            }
            let mut min_d = f32::INFINITY;
            let mut max_fwd_dot = -1.0f32;
            let mut found_human = false;
            for pi in search_start..search_end {
                let pb = &self.bipeds[pi];
                if !pb.active || pb.health <= 0.0 || !pb.is_player {
                    continue;
                }
                found_human = true;
                let (psy, pcy) = crate::sim_sin_cos(pb.yaw);
                let dx = pos[0] - pb.pos[0];
                let dy = pos[1] - pb.pos[1];
                let d = crate::sqrtf_approx(dx * dx + dy * dy).max(0.01);
                let fwd_dot = (dx * pcy + dy * psy) / d;
                if d < min_d {
                    min_d = d;
                }
                if fwd_dot > max_fwd_dot {
                    max_fwd_dot = fwd_dot;
                }
            }
            let (d, fwd_dot) = if found_human {
                (min_d, max_fwd_dot)
            } else {
                let pb = &self.bipeds[self.player_index];
                let (psy, pcy) = crate::sim_sin_cos(pb.yaw);
                let dx = pos[0] - pb.pos[0];
                let dy = pos[1] - pb.pos[1];
                let d = crate::sqrtf_approx(dx * dx + dy * dy).max(0.01);
                (d, (dx * pcy + dy * psy) / d)
            };
            let mut score = d * 12.0;
            if d >= 18.0 {
                score += 220.0;
            } else if d < 14.0 {
                score -= 350.0;
            }
            // Prefer flanking/behind fog-line pockets outside every player's immediate forward cone!
            if fwd_dot < 0.65 {
                score += 360.0;
            } else {
                score -= fwd_dot * 220.0;
            }
            if i == (self.firefight.spawn_cursor as usize % SPARK_AMBUSH_POCKETS.len()) {
                score += 25.0;
            }
            if score > best_score {
                best_score = score;
                best_idx = i;
            }
        }
        best_idx
    }

    /// Spawn a cohesive Flood fog-line ambush pack (`count` parasites) at a rotated `ff_spark` pocket.
    fn spawn_spark_ambush_pack(
        &mut self,
        col: CollisionWorld<'_>,
        count: u8,
        announce_reinforcements: bool,
    ) -> u8 {
        if count == 0 {
            return 0;
        }
        let pocket_idx = self.pick_spark_ambush_pocket();
        let (base_pos, inward_yaw) = SPARK_AMBUSH_POCKETS[pocket_idx];
        let (iy_s, iy_c) = crate::sim_sin_cos(inward_yaw);
        let right = [-iy_s, iy_c];
        let mythic = self.firefight.has_skull(FF_SKULL_MYTHIC);
        let bsp_only = col.without_props();

        // Stagger cluster offsets cleanly inward toward clearing so Flood never clip perimeter walls!
        const OFFSETS: [[f32; 2]; 6] = [
            [0.0,  0.0],
            [0.9,  1.2],
            [0.9, -1.2],
            [1.8,  0.0],
            [1.7,  1.5],
            [1.7, -1.5],
        ];

        let mut spawned = 0u8;
        let mut played_alert = false;
        for slot in 0..count {
            let (ak, wk, mut shield_mult, mut hp_mult) = FirefightState::pick_flood_archetype(
                self.firefight.set,
                self.firefight.round,
                self.firefight.wave,
                self.firefight.wave_drop_stage,
                slot,
                self.firefight.bonus_round,
            );
            if mythic {
                shield_mult *= 1.35;
                hp_mult *= 1.35;
            }
            if self.firefight.coop_online {
                let (_, coop_sh, _, _) = FirefightState::coop_scaling(self.firefight.coop_player_count);
                shield_mult *= coop_sh;
                hp_mult *= 1.0 + (coop_sh - 1.0) * 0.55;
            }
            let off = OFFSETS[(slot as usize) % OFFSETS.len()];
            let raw_x = (base_pos[0] + iy_c * off[0] + right[0] * off[1])
                .clamp(FF_C10_X_MIN + 1.2, FF_C10_X_MAX - 1.2);
            let raw_y = (base_pos[1] + iy_s * off[0] + right[1] * off[1])
                .clamp(FF_C10_Y_MIN + 1.2, FF_C10_Y_MAX - 1.2);
            let mut pos = snap_to_floor([raw_x, raw_y, base_pos[2]], Some(col));
            if !bsp_only.tris.is_empty()
                && crate::collision::check_wall_segment(base_pos, pos, bsp_only).is_some()
            {
                pos = snap_to_floor(base_pos, Some(col));
            }
            let (target_pi, ppos) = self.nearest_firefight_human(pos);
            let idx = match self.spawn_ai_actor(ak, TEAM_FLOOD, wk, pos, inward_yaw, 0, 0) {
                Ok(i) => i,
                Err(_) => {
                    if !self.reclaim_oldest_dead_ai() {
                        break;
                    }
                    match self.spawn_ai_actor(ak, TEAM_FLOOD, wk, pos, inward_yaw, 0, 0) {
                        Ok(i) => i,
                        Err(_) => break,
                    }
                }
            };
            if ak != ACTOR_FLOOD_INFECTION && hp_mult > 1.01 {
                let hp = (self.bipeds[idx].max_health * hp_mult).min(280.0);
                self.bipeds[idx].max_health = hp;
                self.bipeds[idx].health = hp;
            }
            if self.bipeds[idx].max_shield > 0.0 && shield_mult > 1.01 {
                let s = (self.bipeds[idx].max_shield * shield_mult).min(300.0);
                self.bipeds[idx].max_shield = s;
                self.bipeds[idx].shield = s;
            }
            self.bipeds[idx].sleeping = false;
            self.ai[idx].seen_target = true;
            self.ai[idx].target_idx = target_pi as i16;
            self.ai[idx].last_known_pos = ppos;
            self.ai[idx].home_pos = FF_C10_PLAYER_SPAWN;
            self.ai[idx].alert_ticks = 300;
            if !played_alert || ak == ACTOR_FLOOD_CARRIER {
                let sid = match ak {
                    ACTOR_FLOOD_CARRIER => pack_format::SoundId::FloodCarrierAlert,
                    ACTOR_FLOOD_INFECTION => pack_format::SoundId::FloodInfectionMove,
                    _ => pack_format::SoundId::FloodCombatAlert,
                };
                self.audio_queue.push_3d(sid, pos, 0.94);
                played_alert = true;
            }
            if !self.firefight.bonus_round {
                self.firefight.wave_spawned = self.firefight.wave_spawned.saturating_add(1);
            }
            spawned += 1;
        }
        if spawned > 0 {
            self.firefight.last_lz_idx = pocket_idx as u8;
            self.firefight.dropship_lz_idx = pocket_idx as u8;
            self.firefight.spawn_cursor = self.firefight.spawn_cursor.wrapping_add(1);
            if !self.firefight.bonus_round {
                self.firefight.wave_drop_stage = self.firefight.wave_drop_stage.saturating_add(1);
            }
            if announce_reinforcements {
                self.firefight.trigger_banner(FF_BANNER_FLOOD_REINFORCEMENTS, 95);
            }
        }
        spawned
    }

    /// Enforce the enclosed Firefight arena bounds on the player and all active AI.
    /// Uses an inner capsule clearance (`0.45 wu`) with ZERO visible barrier walls, plus floor/ceiling Z safety clamp.
    pub(crate) fn enforce_firefight_bounds(&mut self) {
        const PAD: f32 = 0.45;
        let (x_lo, x_hi, y_lo, y_hi, z_lo, z_hi) = if self.firefight.is_flood_firefight() {
            (
                FF_C10_X_MIN + PAD,
                FF_C10_X_MAX - PAD,
                FF_C10_Y_MIN + PAD,
                FF_C10_Y_MAX - PAD,
                FF_C10_Z_MIN,
                FF_C10_Z_MAX,
            )
        } else {
            (
                FF_A30_X_MIN + PAD,
                FF_A30_X_MAX - PAD,
                FF_A30_Y_MIN + PAD,
                FF_A30_Y_MAX - PAD,
                57.0,
                73.5,
            )
        };
        let mut touched_player = false;
        for i in 0..MAX_BIPEDS {
            let b = &mut self.bipeds[i];
            if !b.active || b.riding_obj_name_idx >= FF_DROPSHIP_RIDE_BASE {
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
            // Safety Z guard: prevent anyone from ever falling under the terrain or climbing over cliffs
            if b.pos[2] < z_lo && b.health > 0.0 {
                b.pos = self.spawn_pos;
                b.vel = [0.0; 3];
                clamped = true;
            } else if b.pos[2] > z_hi && b.health > 0.0 {
                b.pos[2] = z_hi;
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
        let is_flood_ff = self.firefight.is_flood_firefight();
        if is_flood_ff && !self.firefight.spark_audio_started {
            self.firefight.spark_audio_started = true;
            self.audio_queue.script_sound_looping_start(pack_format::SoundId::FirefightSparkAmbience, 0.78);
        }
        if self.firefight.coop_online {
            // Dynamically scale Covenant AI difficulty & upcoming wave strength as players join/leave!
            let active_humans = (0..halo_net::play::firefight::FF_MAX_PLAYERS)
                .filter(|&i| self.bipeds[i].active && self.bipeds[i].is_player)
                .count()
                .clamp(1, halo_net::play::firefight::FF_MAX_PLAYERS) as u8;
            self.firefight.coop_player_count = active_humans;
            let (eff_diff, _, _, _) = FirefightState::coop_scaling(active_humans);
            self.difficulty = eff_diff;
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

        // Count live enemies (Covenant on `ff_halo`, Flood on `ff_spark`) and reclaim aged corpses cleanly
        let mut alive = 0usize;
        for i in 1..MAX_BIPEDS {
            if !self.bipeds[i].active {
                continue;
            }
            if is_firefight_enemy_team(self.bipeds[i].team) {
                let flood_pending = self.ai[i].flood_feign_ticks > 0
                    || (self.ai[i].carrier_swell_ticks > 0 && !self.ai[i].carrier_detonated);
                if self.bipeds[i].health > 0.0 || flood_pending {
                    alive += 1;
                    // Keep deployed ground stragglers hunting toward the nearest living Spartan so a wave can never stall
                    if self.bipeds[i].health > 0.0
                        && self.bipeds[i].riding_obj_name_idx < 0
                        && !self.ai[i].seen_target
                        && (self.tick_count & 63) == (i as u32 & 63)
                    {
                        let (target_pi, ppos) = self.nearest_firefight_human(self.bipeds[i].pos);
                        self.ai[i].seen_target = true;
                        self.ai[i].target_idx = target_pi as i16;
                        self.ai[i].last_known_pos = ppos;
                    }
                } else if self.bipeds[i].death_ticks > 210 {
                    // Clean up corpses after 7 seconds to keep rendering fast and pool open
                    self.bipeds[i] = Biped::EMPTY;
                    self.ai[i] = crate::ai::AiState::EMPTY;
                }
            }
        }

        // Step active Covenant Spirit Dropship on `ff_halo` (never on `ff_spark`)
        if !is_flood_ff {
            self.step_firefight_dropship(col, &mut alive);
        }
        self.firefight.alive_enemies = alive.min(255) as u8;

        if self.firefight.game_over {
            return;
        }

        // Timed End-of-Set Bonus Round (45s Grunt Blitz on `ff_halo`, Infection Frenzy Blitz on `ff_spark`!)
        if self.firefight.bonus_round {
            if self.firefight.bonus_ticks > 0 {
                self.firefight.bonus_ticks -= 1;
                if is_flood_ff {
                    if self.firefight.spawn_cooldown > 0 {
                        self.firefight.spawn_cooldown -= 1;
                    } else if alive < FF_MAX_CONCURRENT_ENEMIES {
                        let room = FF_MAX_CONCURRENT_ENEMIES.saturating_sub(alive).min(4) as u8;
                        let added = self.spawn_spark_ambush_pack(col, room, false);
                        alive += added as usize;
                        self.firefight.alive_enemies = alive.min(255) as u8;
                        self.firefight.spawn_cooldown = 42;
                    }
                } else if (self.tick_count % 45) == 0 && alive < 9 {
                    // Secondary Grunt pack rushes from the farthest perimeter flank corridor while the
                    // hovering Spirit simultaneously pours out Grunts onto the valley LZ!
                    if self.spawn_flank_corridor_enemy(col) {
                        alive += 1;
                        self.firefight.alive_enemies = alive.min(255) as u8;
                    }
                }
                return;
            } else {
                // Bonus Round Complete! Clear remaining bonus enemies, dismiss hovering Spirit, award +1 life + 2500 pts!
                for i in 1..MAX_BIPEDS {
                    if self.bipeds[i].active && is_firefight_enemy_team(self.bipeds[i].team) {
                        self.bipeds[i] = Biped::EMPTY;
                        self.ai[i] = crate::ai::AiState::EMPTY;
                    }
                }
                if !is_flood_ff && self.firefight.dropship_phase == 2 {
                    self.firefight.dropship_phase = 3;
                    self.firefight.dropship_timer = 0;
                    self.firefight.dropship_cargo = 0;
                }
                self.firefight.bonus_round = false;
                self.firefight.alive_enemies = 0;
                self.award_firefight_team_bonus(2500);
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
        let players = if self.firefight.coop_online { self.firefight.coop_player_count.max(1) } else { 1 };
        if self.firefight.intermission_ticks > 0 {
            self.firefight.intermission_ticks -= 1;
            if self.firefight.intermission_ticks == 0 {
                self.firefight.skulls = FirefightState::skulls_for(
                    self.firefight.set,
                    self.firefight.round,
                    self.firefight.bonus_round,
                );
                self.firefight.wave_total = FirefightState::wave_enemy_count_scaled(
                    self.firefight.set,
                    self.firefight.round,
                    self.firefight.wave,
                    players,
                );
                self.firefight.wave_spawned = 0;
                self.firefight.wave_drop_stage = 0;
                self.firefight.spawn_cooldown = 0;
                self.firefight.trigger_banner(
                    if is_flood_ff { FF_BANNER_FLOOD_WAVE_START } else { FF_BANNER_WAVE_START },
                    105,
                );
                if is_flood_ff {
                    self.audio_queue.push_2d(pack_format::SoundId::MatchCountdownEnd, 0.72);
                    let pack = FirefightState::dropship_squad_size_scaled(self.firefight.wave, 0, players)
                        .min(self.firefight.wave_total);
                    let added = self.spawn_spark_ambush_pack(col, pack, false);
                    alive += added as usize;
                    self.firefight.alive_enemies = alive.min(255) as u8;
                    self.firefight.spawn_cooldown = 55;
                } else {
                    self.audio_queue.push_2d(pack_format::SoundId::TeleporterActivate, 0.65);
                    // Launch the opening Vanguard Spirit Dropship for EVERY wave (authentic ODST / Reach!)
                    let cargo = FirefightState::dropship_squad_size_scaled(self.firefight.wave, 0, players)
                        .min(self.firefight.wave_total);
                    self.launch_firefight_dropship_squad(cargo, None, false);
                }
            }
            return;
        }

        // Authentic Halo Firefight Staged Reinforcements:
        // - `ff_spark`: creepy rotating perimeter fog-line Flood ambush pockets!
        // - `ff_halo`: Covenant Spirit Dropships rotating across far-out valley LZs!
        if self.firefight.wave_spawned < self.firefight.wave_total {
            if is_flood_ff {
                if self.firefight.spawn_cooldown > 0 {
                    self.firefight.spawn_cooldown -= 1;
                } else {
                    let reinforce_threshold: usize = if self.firefight.wave <= 2 { 3 } else { 4 };
                    if alive <= reinforce_threshold || self.firefight.wave_spawned == 0 {
                        let remaining = self.firefight.wave_total - self.firefight.wave_spawned;
                        let max_fit = FF_MAX_CONCURRENT_ENEMIES.saturating_sub(alive).max(1) as u8;
                        let stage = self.firefight.wave_drop_stage;
                        let want = FirefightState::dropship_squad_size_scaled(self.firefight.wave, stage, players);
                        let pack = remaining.min(want).min(max_fit);
                        let announce = self.firefight.wave_spawned > 0;
                        let added = self.spawn_spark_ambush_pack(col, pack, announce);
                        alive += added as usize;
                        self.firefight.alive_enemies = alive.min(255) as u8;
                        self.firefight.spawn_cooldown = 55;
                    }
                }
            } else {
                // Keep a departing Spirit (phase 3) flying out over the canyon ridge instead of
                // vanishing in mid-air right above the LZ, unless all ground hostiles are already dead!
                let spirit_busy = self.firefight.dropship_idx >= 0
                    && (matches!(self.firefight.dropship_phase, 1 | 2)
                        || (self.firefight.dropship_phase == 3
                            && self.firefight.dropship_timer < 165
                            && alive > 0));
                let reinforce_threshold: usize = if self.firefight.wave <= 2 { 3 } else { 4 };
                if !spirit_busy && alive <= reinforce_threshold {
                    let remaining = self.firefight.wave_total - self.firefight.wave_spawned;
                    let max_fit = FF_MAX_CONCURRENT_ENEMIES.saturating_sub(alive).max(1) as u8;
                    let stage = self.firefight.wave_drop_stage;
                    let want = FirefightState::dropship_squad_size_scaled(self.firefight.wave, stage, players);
                    let cargo = remaining.min(want).min(max_fit);
                    // On Wave 5 final Command Drop (stage >= 2), land dramatically right in front of the fort (LZ0)!
                    let force_lz = if self.firefight.wave >= 5 && stage >= 2 && self.firefight.last_lz_idx != 0 {
                        Some(0)
                    } else {
                        None
                    };
                    self.launch_firefight_dropship_squad(cargo, force_lz, self.firefight.wave_spawned > 0);
                }
            }
        } else if alive == 0 {
            // Wave cleared!
            self.firefight.total_waves_cleared = self.firefight.total_waves_cleared.saturating_add(1);
            self.award_firefight_team_bonus(500);
            self.firefight.push_popup(FF_POPUP_WAVE_CLEAR, 500);
            if self.firefight.wave < FF_WAVES_PER_ROUND {
                self.firefight.wave += 1;
                self.firefight.intermission_ticks = 150; // 5s breather
                self.firefight.trigger_banner(FF_BANNER_WAVE_CLEAR, 110);
                self.audio_queue.push_2d(pack_format::SoundId::MedalChime, 0.80);
            } else {
                // Round complete! Award +1 life, ammo refill & holdout supply rack refresh!
                self.award_firefight_team_bonus(1500);
                self.firefight.lives = (self.firefight.lives.saturating_add(1)).min(9);
                self.firefight.push_popup(FF_POPUP_ROUND_CLEAR, 1500);
                self.refill_firefight_supplies();
                self.refresh_firefight_fort_pickups(Some(col));
                self.firefight.wave = 1;
                self.audio_queue.push_2d(pack_format::SoundId::OvershieldPickup, 0.84);
                self.audio_queue.push_2d(pack_format::SoundId::MatchCountdownEnd, 0.72);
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
                    // End of Set -> trigger iconic ODST / Reach 45s Bonus Round!
                    self.firefight.bonus_round = true;
                    self.firefight.bonus_ticks = FF_BONUS_ROUND_TICKS;
                    self.firefight.skulls = FirefightState::skulls_for(self.firefight.set, self.firefight.round, true);
                    self.firefight.wave_spawned = 0;
                    self.firefight.wave_total = 255;
                    self.firefight.wave_drop_stage = 0;
                    self.firefight.spawn_cooldown = 15;
                    if is_flood_ff {
                        self.firefight.trigger_banner(FF_BANNER_FLOOD_BONUS_ROUND, 165);
                        self.audio_queue.push_2d(pack_format::SoundId::ActiveCamoPickup, 0.86);
                        let added = self.spawn_spark_ambush_pack(col, 5, false);
                        self.firefight.alive_enemies = added;
                        self.firefight.spawn_cooldown = 42;
                    } else {
                        self.firefight.trigger_banner(FF_BANNER_BONUS_ROUND, 165);
                        self.launch_firefight_dropship_squad(255, Some(0), false);
                    }
                }
            }
        }
    }

    /// Return the seat (`0..4`) with the highest accumulated Firefight score (tie-broken by kills).
    pub fn best_firefight_scorer_seat(&self, player_count: usize, active_mask: u8) -> usize {
        let n = player_count.min(halo_net::play::firefight::FF_MAX_PLAYERS);
        let mut best = 0usize;
        for i in 1..n {
            if (active_mask & (1 << i)) == 0 && (active_mask & (1 << best)) != 0 {
                continue;
            }
            let a = self.firefight.player_scores[i];
            let b = self.firefight.player_scores[best];
            if a > b || (a == b && self.bipeds[i].kills > self.bipeds[best].kills) {
                best = i;
            }
        }
        best
    }

    /// Server-side helper: scan this tick's `audio_queue` for 3D Covenant vocalizations / weapon SFX
    /// and bump the matching Covenant slot's 4-bit `enemy_sfx_cue` sequence so online clients replay
    /// every Elite roar, Grunt cry, Jackal squawk, shield pop, and death cry in 3D exactly once!
    pub fn harvest_firefight_sfx_from_audio_queue(&mut self) {
        use halo_net::play::firefight::*;
        use pack_format::SoundId;
        let first_ai = FF_MAX_PLAYERS;
        let enemy_team = if self.firefight.is_flood_firefight() { TEAM_FLOOD } else { TEAM_COVENANT };
        for idx in 0..self.audio_queue.count {
            let ev = self.audio_queue.events[idx];
            if ev.is_2d {
                continue;
            }
            let cue = match ev.sound_id {
                SoundId::EliteAlert
                | SoundId::GruntAlert
                | SoundId::JackalAlert
                | SoundId::FloodCombatAlert
                | SoundId::FloodCarrierAlert
                | SoundId::FloodInfectionMove => FF_SFX_ALERT,
                SoundId::EliteBerserk | SoundId::FloodCarrierSwell => FF_SFX_BERSERK,
                SoundId::ElitePain | SoundId::GruntPain | SoundId::JackalPain | SoundId::FloodCombatPain => FF_SFX_PAIN,
                SoundId::EliteDeath
                | SoundId::GruntDeath
                | SoundId::JackalDeath
                | SoundId::FloodCombatDeath
                | SoundId::FloodCarrierPop
                | SoundId::FloodInfectionPop => FF_SFX_DEATH,
                SoundId::EliteMelee | SoundId::FloodCombatMelee | SoundId::FloodInfectionMelee => FF_SFX_MELEE,
                SoundId::EliteGrenade | SoundId::GruntGrenade => FF_SFX_GRENADE,
                SoundId::GruntFlee | SoundId::FloodCombatLeap => FF_SFX_FLEE,
                SoundId::PlasmaRifleFire
                | SoundId::PlasmaPistolFire
                | SoundId::NeedlerFire
                | SoundId::AssaultRifleFire
                | SoundId::PistolFire
                | SoundId::RocketFire
                | SoundId::ShotgunFire => FF_SFX_FIRE,
                SoundId::ShieldPopExt => FF_SFX_SHIELD_POP,
                _ => continue,
            };
            let mut best_slot: Option<usize> = None;
            let mut best_d2 = 9.0f32; // within 3.0 wu
            for rel in 0..FF_MAX_WIRE_ENEMIES {
                let bi = first_ai + rel;
                if bi >= MAX_BIPEDS { break; }
                let b = &self.bipeds[bi];
                if !b.active || b.team != enemy_team { continue; }
                let dx = b.pos[0] - ev.pos[0];
                let dy = b.pos[1] - ev.pos[1];
                let dz = b.pos[2] - ev.pos[2];
                let d2 = dx * dx + dy * dy + dz * dz;
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_slot = Some(rel);
                }
            }
            if let Some(rel) = best_slot {
                let prev = self.firefight.enemy_sfx_cue[rel];
                let next_seq = ((prev >> 4).wrapping_add(1)) & 0x0F;
                self.firefight.enemy_sfx_cue[rel] = (next_seq << 4) | (cue & 0x0F);
            }
        }
    }

    /// Pack authoritative 4P Co-op Firefight state (scores, wave/round/lives, Spirit Dropship, and
    /// up to 12 Covenant enemies in `bipeds[4..16]`) into compact `WireFirefight` for `ArenaSnapshot`.
    pub fn snapshot_wire_firefight(&self) -> halo_net::play::firefight::WireFirefight {
        use halo_net::play::firefight::*;
        let ff = &self.firefight;
        let mut out = WireFirefight {
            set: ff.set,
            round: ff.round,
            wave: ff.wave,
            lives: ff.lives,
            skulls: ff.skulls,
            bonus_round: ff.bonus_round,
            game_over: ff.game_over,
            banner_kind: ff.banner_kind.min(31),
            banner_ticks: ff.banner_ticks.min(255) as u8,
            intermission_ticks: ff.intermission_ticks.min(255) as u8,
            total_waves_cleared: ff.total_waves_cleared,
            team_score: ff.score,
            player_scores: ff.player_scores,
            dropship_phase: 0,
            dropship_pos: [0.0; 3],
            dropship_yaw: 0.0,
            dropship_pitch: 0.0,
            enemy_count: 0,
            enemies: [WireFirefightEnemy::EMPTY; FF_MAX_WIRE_ENEMIES],
        };
        if ff.dropship_idx >= 0 && (ff.dropship_idx as usize) < MAX_VEHICLES {
            let v = &self.vehicles[ff.dropship_idx as usize];
            if v.active && v.kind == VehicleKind::CovenantDropship && ff.dropship_phase > 0 {
                out.dropship_phase = ff.dropship_phase.min(3);
                out.dropship_pos = v.pos;
                out.dropship_yaw = v.yaw;
                out.dropship_pitch = v.pitch;
            }
        }
        let is_flood = ff.is_flood_firefight();
        let enemy_team = if is_flood { TEAM_FLOOD } else { TEAM_COVENANT };
        let first_ai = FF_MAX_PLAYERS;
        let mut cnt = 0usize;
        for rel in 0..FF_MAX_WIRE_ENEMIES {
            let bi = first_ai + rel;
            if bi >= MAX_BIPEDS { break; }
            let b = &self.bipeds[bi];
            if !b.active || b.team != enemy_team {
                continue;
            }
            let ak_wire = if is_flood {
                match self.ai[bi].actor_kind {
                    ACTOR_FLOOD_COMBAT_HUMAN => 0u8,
                    ACTOR_FLOOD_COMBAT_ELITE => 1u8,
                    ACTOR_FLOOD_CARRIER => 2u8,
                    _ => 3u8, // ACTOR_FLOOD_INFECTION
                }
            } else {
                match self.ai[bi].actor_kind {
                    ACTOR_ELITE => 0u8,
                    ACTOR_GRUNT => 1u8,
                    ACTOR_JACKAL => 2u8,
                    _ => 3u8,
                }
            };
            let hspd = crate::sqrtf_approx(b.vel[0] * b.vel[0] + b.vel[1] * b.vel[1]);
            let speed_4bit = ((hspd / 0.4) as u8).min(15);
            let hp_pct = if b.max_health > 0.01 {
                ((b.health / b.max_health).clamp(0.0, 1.0) * 255.0) as u8
            } else {
                0
            };
            let sh_pct = if b.max_shield > 0.01 {
                ((b.shield / b.max_shield).clamp(0.0, 1.0) * 255.0) as u8
            } else {
                0
            };
            let anim_hint: u8 = if is_flood && self.ai[bi].carrier_swell_ticks > 0 {
                11
            } else if is_flood && self.ai[bi].flood_resurrect_ticks > 0 {
                10
            } else if is_flood && self.ai[bi].flood_feign_ticks > 0 {
                12
            } else if b.health <= 0.0 {
                7
            } else if is_flood && self.ai[bi].flood_leap_ticks > 0 {
                9
            } else if b.riding_obj_name_idx >= FF_DROPSHIP_RIDE_BASE {
                FF_ANIM_RIDING_BAY
            } else if b.melee_cooldown > 12 {
                3
            } else if b.throw_anim_ticks > 0 {
                4
            } else if b.fire_anim_ticks > 0 {
                2
            } else if b.hit_flash_ticks > 8 {
                5
            } else if speed_4bit >= 2 {
                1
            } else {
                0
            };
            out.enemies[cnt] = WireFirefightEnemy {
                slot: rel as u8,
                actor_kind: ak_wire,
                armor_tint: b.armor_color.min(7),
                weapon_kind: self.ai[bi].weapon_kind.min(7),
                pos: b.pos,
                yaw: b.yaw,
                speed_4bit,
                grounded: b.on_ground,
                dead: b.health <= 0.0,
                crouching: b.crouching,
                special: if is_flood {
                    self.ai[bi].flood_disarmed
                } else {
                    b.berserk || self.ai[bi].flee_ticks > 0
                },
                health_pct: hp_pct,
                shield_pct: sh_pct,
                anim_hint,
                hit_flash: b.hit_flash_ticks.min(15),
                sfx_cue: ff.enemy_sfx_cue[rel],
            };
            cnt += 1;
        }
        out.enemy_count = cnt as u8;
        out
    }

    /// Guest-side reconciliation of authoritative `WireFirefight` state from `ArenaSnapshot`:
    /// updates Wave/Round/Lives/Per-Player Scores, smoothly reconciles the Spirit Dropship and
    /// all <=12 Covenant enemies (`bipeds[4..16]`), and replays deduplicated 3D Covenant SFX!
    pub fn apply_wire_firefight(
        &mut self,
        wf: &halo_net::play::firefight::WireFirefight,
        first: bool,
    ) {
        use halo_net::play::firefight::*;
        let prev_banner = self.firefight.banner_kind;
        let prev_my_score = self.firefight.player_scores[self.player_index.min(FF_MAX_PLAYERS - 1)];

        let is_flood = self.script_vm.mission_id == FIREFIGHT_SPARK_MISSION_ID;
        let enemy_team = if is_flood { TEAM_FLOOD } else { TEAM_COVENANT };
        self.firefight.active = true;
        self.firefight.mission_id = if is_flood {
            FIREFIGHT_SPARK_MISSION_ID
        } else {
            FIREFIGHT_HALO_MISSION_ID
        };
        self.firefight.coop_online = true;
        if is_flood && !self.firefight.spark_audio_started {
            self.firefight.spark_audio_started = true;
            self.audio_queue.script_sound_looping_start(pack_format::SoundId::FirefightSparkAmbience, 0.78);
        }
        self.firefight.set = wf.set;
        self.firefight.round = wf.round;
        self.firefight.wave = wf.wave;
        self.firefight.lives = wf.lives;
        self.firefight.skulls = wf.skulls;
        self.firefight.bonus_round = wf.bonus_round;
        self.firefight.game_over = wf.game_over;
        self.firefight.banner_kind = wf.banner_kind;
        self.firefight.banner_ticks = wf.banner_ticks as u16;
        self.firefight.intermission_ticks = wf.intermission_ticks as u16;
        self.firefight.total_waves_cleared = wf.total_waves_cleared;
        self.firefight.score = wf.team_score;
        self.firefight.player_scores = wf.player_scores;

        // Trigger local score popup when our own score ticks upward!
        let new_my_score = wf.player_scores[self.player_index.min(FF_MAX_PLAYERS - 1)];
        if !first && new_my_score > prev_my_score {
            let delta = (new_my_score - prev_my_score).min(u16::MAX as u32) as u16;
            let pkind = if delta >= 1500 {
                FF_POPUP_ROUND_CLEAR
            } else if delta >= 500 {
                FF_POPUP_WAVE_CLEAR
            } else if is_flood {
                if delta >= 180 {
                    FF_POPUP_FLOOD_COMBAT
                } else if delta >= 100 {
                    FF_POPUP_FLOOD_CARRIER
                } else {
                    FF_POPUP_FLOOD_INFECTION
                }
            } else if delta >= 250 {
                FF_POPUP_ELITE
            } else if delta >= 150 {
                FF_POPUP_JACKAL
            } else {
                FF_POPUP_GRUNT
            };
            self.firefight.push_popup(pkind, delta);
        }

        // Banner audio cues on guest when Wave/Round/Bonus/Skull banners transition
        if !first && wf.banner_kind != prev_banner && wf.banner_ticks > 0 {
            match wf.banner_kind {
                FF_BANNER_WAVE_START | FF_BANNER_REINFORCEMENTS => {
                    self.audio_queue.push_2d(pack_format::SoundId::TeleporterActivate, 0.65);
                }
                FF_BANNER_FLOOD_WAVE_START => {
                    self.audio_queue.push_2d(pack_format::SoundId::MatchCountdownEnd, 0.72);
                }
                FF_BANNER_WAVE_CLEAR => {
                    self.audio_queue.push_2d(pack_format::SoundId::MedalChime, 0.80);
                }
                FF_BANNER_ROUND_COMPLETE
                | FF_BANNER_SET_COMPLETE
                | FF_BANNER_BONUS_COMPLETE
                | FF_BANNER_SKULL_TOUGH_LUCK
                | FF_BANNER_SKULL_CATCH
                | FF_BANNER_SKULL_MYTHIC => {
                    self.audio_queue.push_2d(pack_format::SoundId::OvershieldPickup, 0.84);
                }
                FF_BANNER_FLOOD_BONUS_ROUND | FF_BANNER_BONUS_ROUND => {
                    self.audio_queue.push_2d(pack_format::SoundId::ActiveCamoPickup, 0.86);
                }
                FF_BANNER_LAST_LIFE => {
                    self.audio_queue.push_2d(pack_format::SoundId::ShieldDepleted, 0.85);
                }
                FF_BANNER_GAME_OVER => {
                    self.queue_announcer(pack_format::SoundId::AnnGameOver);
                }
                _ => {}
            }
        }

        // Local guest containment zone warning (server enforces bounds for all seats,
        // so guests detect edge proximity locally for HUD parity without extra wire bytes!)
        if self.player_index < MAX_BIPEDS {
            let pb = &self.bipeds[self.player_index];
            if pb.active && pb.health > 0.0 {
                let (x_lo, x_hi, y_lo, y_hi) = if is_flood {
                    (FF_C10_X_MIN, FF_C10_X_MAX, FF_C10_Y_MIN, FF_C10_Y_MAX)
                } else {
                    (FF_A30_X_MIN, FF_A30_X_MAX, FF_A30_Y_MIN, FF_A30_Y_MAX)
                };
                if pb.pos[0] <= x_lo + 0.35
                    || pb.pos[0] >= x_hi - 0.35
                    || pb.pos[1] <= y_lo + 0.35
                    || pb.pos[1] >= y_hi - 0.35
                {
                    self.firefight.boundary_warn_ticks = 30;
                }
            }
        }

        // Reconcile Covenant Spirit Dropship (fixed slot `vehicles[0]` on Firefight guests)
        if wf.dropship_phase != 0 {
            let v = &mut self.vehicles[0];
            let was_active = v.active && v.kind == VehicleKind::CovenantDropship;
            if !was_active || first {
                *v = crate::vehicle::Vehicle::EMPTY;
                v.active = true;
                v.kind = VehicleKind::CovenantDropship;
                v.pos = wf.dropship_pos;
                v.yaw = wf.dropship_yaw;
                v.pitch = wf.dropship_pitch;
            } else {
                // Smooth 30 Hz lerp matching carried Covenant troopers so riders stay locked inside the bays
                v.pos[0] += (wf.dropship_pos[0] - v.pos[0]) * 0.55;
                v.pos[1] += (wf.dropship_pos[1] - v.pos[1]) * 0.55;
                v.pos[2] += (wf.dropship_pos[2] - v.pos[2]) * 0.55;
                let mut dyaw = wf.dropship_yaw - v.yaw;
                while dyaw > core::f32::consts::PI { dyaw -= core::f32::consts::TAU; }
                while dyaw < -core::f32::consts::PI { dyaw += core::f32::consts::TAU; }
                v.yaw += dyaw * 0.55;
                v.pitch += (wf.dropship_pitch - v.pitch) * 0.55;
            }
            if wf.dropship_phase != self.firefight.guest_dropship_phase
                && matches!(wf.dropship_phase, 1 | 2)
            {
                self.audio_queue.push_3d(pack_format::SoundId::CovenantDropship, wf.dropship_pos, 0.94);
            }
            self.firefight.dropship_idx = 0;
            self.firefight.dropship_phase = wf.dropship_phase;
            self.firefight.guest_dropship_phase = wf.dropship_phase;
        } else {
            if self.vehicles[0].active && self.vehicles[0].kind == VehicleKind::CovenantDropship {
                self.vehicles[0] = crate::vehicle::Vehicle::EMPTY;
            }
            self.firefight.dropship_idx = -1;
            self.firefight.dropship_phase = 0;
            self.firefight.guest_dropship_phase = 0;
        }

        // Reconcile Covenant enemies `bipeds[4..16]`
        let first_ai = FF_MAX_PLAYERS;
        let mut seen_mask: u16 = 0;
        let mut alive_cnt = 0u8;
        for ei in 0..(wf.enemy_count as usize).min(FF_MAX_WIRE_ENEMIES) {
            let we = wf.enemies[ei];
            let rel = we.slot as usize;
            let bi = first_ai + rel;
            if rel >= FF_MAX_WIRE_ENEMIES || bi >= MAX_BIPEDS {
                continue;
            }
            seen_mask |= 1u16 << rel;
            let (ak, model_id, max_hp, max_sh) = if is_flood {
                match we.actor_kind {
                    0 => (ACTOR_FLOOD_COMBAT_HUMAN, 20u8, 115.0f32, 0.0f32),
                    1 => (ACTOR_FLOOD_COMBAT_ELITE, 21u8, 130.0f32, 75.0f32),
                    2 => (ACTOR_FLOOD_CARRIER, 22u8, 50.0f32, 0.0f32),
                    _ => (ACTOR_FLOOD_INFECTION, 23u8, 1.0f32, 0.0f32),
                }
            } else {
                match we.actor_kind {
                    0 => (ACTOR_ELITE, 3u8, 100.0f32, 100.0f32),
                    1 => (ACTOR_GRUNT, 4u8, 45.0f32, 0.0f32),
                    2 => (ACTOR_JACKAL, 11u8, 75.0f32, 75.0f32),
                    _ => (crate::ai::ACTOR_HUNTER, 15u8, 45.0f32, 0.0f32),
                }
            };
            let b = &mut self.bipeds[bi];
            let fresh = !b.active || b.team != enemy_team || b.model_id != model_id;
            let prev_sh = b.shield;
            let prev_hp = b.health;
            if fresh {
                *b = Biped::EMPTY;
                b.active = true;
                b.sleeping = false;
                b.is_player = false;
                b.team = enemy_team;
                b.model_id = model_id;
                b.pos = we.pos;
                b.yaw = we.yaw;
                self.ai[bi] = crate::ai::AiState::EMPTY;
                self.firefight.guest_enemy_sfx_seen[rel] = we.sfx_cue;
            } else {
                let dx = we.pos[0] - b.pos[0];
                let dy = we.pos[1] - b.pos[1];
                let dz = we.pos[2] - b.pos[2];
                if dx * dx + dy * dy + dz * dz > 16.0 {
                    b.pos = we.pos;
                } else {
                    b.pos[0] += dx * 0.55;
                    b.pos[1] += dy * 0.55;
                    b.pos[2] += dz * 0.55;
                }
                let mut dyaw = we.yaw - b.yaw;
                while dyaw > core::f32::consts::PI { dyaw -= core::f32::consts::TAU; }
                while dyaw < -core::f32::consts::PI { dyaw += core::f32::consts::TAU; }
                b.yaw += dyaw * 0.55;
            }
            let spd = (we.speed_4bit as f32) * 0.4;
            let (sy, cy) = crate::sim_sin_cos(b.yaw);
            b.vel[0] = cy * spd;
            b.vel[1] = sy * spd;
            let riding_bay = !we.dead && we.anim_hint == FF_ANIM_RIDING_BAY;
            b.riding_obj_name_idx = if riding_bay { FF_DROPSHIP_RIDE_BASE } else { -1 };
            b.on_ground = we.grounded;
            b.crouching = we.crouching;
            b.berserk = ak == ACTOR_ELITE && we.special;
            b.armor_color = we.armor_tint;
            b.max_health = max_hp;
            b.max_shield = max_sh;
            b.health = if we.dead { 0.0 } else { (we.health_pct as f32 / 255.0) * max_hp };
            b.shield = if we.dead { 0.0 } else { (we.shield_pct as f32 / 255.0) * max_sh };
            if !we.dead {
                alive_cnt = alive_cnt.saturating_add(1);
                b.death_ticks = 0;
            } else {
                b.death_ticks = b.death_ticks.saturating_add(2);
            }
            b.hit_flash_ticks = we.hit_flash;
            b.fire_anim_ticks = if we.anim_hint == 2 { 6 } else { 0 };
            b.melee_cooldown = if we.anim_hint == 3 { 16 } else { 0 };
            b.throw_anim_ticks = if we.anim_hint == 4 { 10 } else { 0 };
            let disarmed_flood = is_flood
                && (we.special || matches!(ak, ACTOR_FLOOD_CARRIER | ACTOR_FLOOD_INFECTION));
            b.weapons[0].kind = crate::weapon_kind_from_sub(we.weapon_kind);
            b.active_weapon = 0;
            self.ai[bi].actor_kind = ak;
            self.ai[bi].weapon_kind = if disarmed_flood { 255 } else { we.weapon_kind };
            self.ai[bi].flood_disarmed = is_flood && we.special;
            self.ai[bi].flee_ticks = if ak == ACTOR_GRUNT && we.special { 30 } else { 0 };
            self.ai[bi].flood_leap_ticks = if is_flood && we.anim_hint == 9 { 12 } else { 0 };
            self.ai[bi].flood_resurrect_ticks = if is_flood && we.anim_hint == 10 { 20 } else { 0 };
            self.ai[bi].carrier_swell_ticks = if is_flood && we.anim_hint == 11 { 12 } else { 0 };
            self.ai[bi].flood_feign_ticks = if is_flood && we.anim_hint == 12 { 30 } else { 0 };

            // Drive walking/running anim phase cleanly on guest (pause while seated in Spirit bay!)
            if !we.dead && !riding_bay && we.grounded && spd > 0.3 {
                b.anim_phase = (b.anim_phase + 0.16 * (spd / 2.2).clamp(0.4, 1.8)) % 1.0;
            }

            let b_pos = b.pos;
            let b_shield = b.shield;
            // Shield-pop visual burst on guest when Elite or Flood Elite shield drops to 0
            if !fresh && prev_sh > 0.5 && b_shield <= 0.0 && matches!(ak, ACTOR_ELITE | ACTOR_FLOOD_COMBAT_ELITE) {
                let p = b_pos;
                for k in 0..6 {
                    let ang = (k as f32) * (core::f32::consts::TAU / 6.0);
                    let (sa, ca) = crate::sim_sin_cos(ang);
                    self.spawn_particle(
                        [p[0] + ca * 0.22, p[1] + sa * 0.22, p[2] + 0.48],
                        [ca * 1.9, sa * 1.9, 1.4],
                        0xFFFF_F098,
                        0.09,
                        12,
                    );
                }
            }
            // Flood Carrier spore cloud burst on guest when Carrier pops!
            if !fresh && prev_hp > 0.0 && we.dead && ak == ACTOR_FLOOD_CARRIER {
                let bp = [b_pos[0], b_pos[1], b_pos[2] + 0.45];
                for k in 0..10 {
                    let ang = (k as f32) * (core::f32::consts::TAU / 10.0);
                    let (sa, ca) = crate::sim_sin_cos(ang);
                    let col_abgr = if (k & 1) == 0 { 0xB82A_6054u32 } else { 0xA034_6E66u32 };
                    self.spawn_particle(bp, [ca * 2.4, sa * 2.4, 1.8], col_abgr, 0.12, 16);
                }
            }
            // Grunt Birthday burst on guest when Grunt dies with Birthday skull!
            if !fresh && prev_hp > 0.0 && we.dead && ak == ACTOR_GRUNT && self.firefight.has_skull(FF_SKULL_GRUNT_BIRTHDAY) {
                self.audio_queue.push_3d(pack_format::SoundId::NeedlerSupercombine, b_pos, 0.90);
            }

            // Replay deduplicated 1-shot 3D Covenant / Flood vocalizations & SFX!
            if !fresh && we.sfx_cue != self.firefight.guest_enemy_sfx_seen[rel] {
                self.firefight.guest_enemy_sfx_seen[rel] = we.sfx_cue;
                let cue = we.sfx_cue & 0x0F;
                let pos = we.pos;
                let sid = if is_flood {
                    match (cue, ak) {
                        (FF_SFX_ALERT, ACTOR_FLOOD_CARRIER) => Some(pack_format::SoundId::FloodCarrierAlert),
                        (FF_SFX_ALERT, ACTOR_FLOOD_INFECTION) => Some(pack_format::SoundId::FloodInfectionMove),
                        (FF_SFX_ALERT, _) => Some(pack_format::SoundId::FloodCombatAlert),
                        (FF_SFX_BERSERK, _) => Some(pack_format::SoundId::FloodCarrierSwell),
                        (FF_SFX_PAIN, _) => Some(pack_format::SoundId::FloodCombatPain),
                        (FF_SFX_DEATH, ACTOR_FLOOD_CARRIER) => Some(pack_format::SoundId::FloodCarrierPop),
                        (FF_SFX_DEATH, ACTOR_FLOOD_INFECTION) => Some(pack_format::SoundId::FloodInfectionPop),
                        (FF_SFX_DEATH, _) => Some(pack_format::SoundId::FloodCombatDeath),
                        (FF_SFX_MELEE, ACTOR_FLOOD_INFECTION) => Some(pack_format::SoundId::FloodInfectionMelee),
                        (FF_SFX_MELEE, _) => Some(pack_format::SoundId::FloodCombatMelee),
                        (FF_SFX_FLEE, _) => Some(pack_format::SoundId::FloodCombatLeap),
                        (FF_SFX_SHIELD_POP, _) => Some(pack_format::SoundId::ShieldPopExt),
                        (FF_SFX_FIRE, _) => Some(match we.weapon_kind {
                            1 => pack_format::SoundId::PistolFire,
                            2 => pack_format::SoundId::PlasmaRifleFire,
                            3 => pack_format::SoundId::PlasmaPistolFire,
                            5 => pack_format::SoundId::NeedlerFire,
                            6 => pack_format::SoundId::RocketFire,
                            7 => pack_format::SoundId::ShotgunFire,
                            _ => pack_format::SoundId::AssaultRifleFire,
                        }),
                        _ => None,
                    }
                } else {
                    match (cue, ak) {
                        (FF_SFX_ALERT, ACTOR_ELITE) => Some(pack_format::SoundId::EliteAlert),
                        (FF_SFX_ALERT, ACTOR_GRUNT) => Some(pack_format::SoundId::GruntAlert),
                        (FF_SFX_ALERT, ACTOR_JACKAL) => Some(pack_format::SoundId::JackalAlert),
                        (FF_SFX_BERSERK, _) => Some(pack_format::SoundId::EliteBerserk),
                        (FF_SFX_PAIN, ACTOR_ELITE) => Some(pack_format::SoundId::ElitePain),
                        (FF_SFX_PAIN, ACTOR_GRUNT) => Some(pack_format::SoundId::GruntPain),
                        (FF_SFX_PAIN, ACTOR_JACKAL) => Some(pack_format::SoundId::JackalPain),
                        (FF_SFX_DEATH, ACTOR_ELITE) => Some(pack_format::SoundId::EliteDeath),
                        (FF_SFX_DEATH, ACTOR_GRUNT) => Some(pack_format::SoundId::GruntDeath),
                        (FF_SFX_DEATH, ACTOR_JACKAL) => Some(pack_format::SoundId::JackalDeath),
                        (FF_SFX_MELEE, _) => Some(pack_format::SoundId::EliteMelee),
                        (FF_SFX_GRENADE, ACTOR_ELITE) => Some(pack_format::SoundId::EliteGrenade),
                        (FF_SFX_GRENADE, _) => Some(pack_format::SoundId::GruntGrenade),
                        (FF_SFX_FLEE, _) => Some(pack_format::SoundId::GruntFlee),
                        (FF_SFX_SHIELD_POP, _) => Some(pack_format::SoundId::ShieldPopExt),
                        (FF_SFX_FIRE, _) => Some(match we.weapon_kind {
                            2 => pack_format::SoundId::PlasmaRifleFire,
                            5 => pack_format::SoundId::NeedlerFire,
                            _ => pack_format::SoundId::PlasmaPistolFire,
                        }),
                        _ => None,
                    }
                };
                if let Some(s) = sid {
                    self.audio_queue.push_3d(s, pos, 0.90);
                }
            }
        }
        // Clear any vacated enemy slots not present in this snapshot
        for rel in 0..FF_MAX_WIRE_ENEMIES {
            if (seen_mask & (1u16 << rel)) == 0 {
                let bi = first_ai + rel;
                if bi < MAX_BIPEDS && self.bipeds[bi].active && self.bipeds[bi].team == enemy_team {
                    self.bipeds[bi] = Biped::EMPTY;
                    self.ai[bi] = crate::ai::AiState::EMPTY;
                    self.firefight.guest_enemy_sfx_seen[rel] = 0;
                }
            }
        }
        self.firefight.alive_enemies = alive_cnt;
        self.enforce_firefight_bounds();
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
                w.on_firefight_enemy_killed(0, i, true);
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
                w.on_firefight_enemy_killed(0, i, true);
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
        for i in 1..MAX_BIPEDS {
            w.bipeds[i] = Biped::EMPTY;
        }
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
        // Every valley LZ must be farther out (`>= 25.0 wu` from First Structure fort)
        for (li, lz) in DROPSHIP_LZS.iter().enumerate() {
            let d = crate::sqrtf_approx(
                (lz.hover[0] - FF_A30_PLAYER_SPAWN[0]).powi(2)
                    + (lz.hover[1] - FF_A30_PLAYER_SPAWN[1]).powi(2),
            );
            assert!(d >= 25.0, "LZ {li} should be >= 25 wu from fort, got {d:.2}");
        }

        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.init_a30_firefight(Difficulty::Normal, None);
        let empty_col = CollisionWorld::EMPTY;

        // While Spirit #1 is still inbound (phase 1), all 6 troopers must ride visibly INSIDE the
        // Spirit's twin side troop bays — ZERO troopers dropped prematurely onto the valley floor!
        for _ in 0..45 {
            w.tick_count += 1;
            w.step_firefight(empty_col);
        }
        assert_eq!(w.firefight.dropship_phase, 1, "Spirit must still be swooping inbound");
        let di0 = w.firefight.dropship_idx as usize;
        let spos = w.vehicles[di0].pos;
        let riding_cnt = (1..MAX_BIPEDS)
            .filter(|&i| {
                w.bipeds[i].active
                    && w.bipeds[i].team == TEAM_COVENANT
                    && w.bipeds[i].riding_obj_name_idx >= FF_DROPSHIP_RIDE_BASE
            })
            .count();
        let dropped_cnt = (1..MAX_BIPEDS)
            .filter(|&i| {
                w.bipeds[i].active
                    && w.bipeds[i].team == TEAM_COVENANT
                    && w.bipeds[i].riding_obj_name_idx < 0
            })
            .count();
        assert_eq!(riding_cnt, 6, "All 6 Wave 1 troopers must ride aboard the approaching Spirit!");
        assert_eq!(dropped_cnt, 0, "Zero troopers may drop before Spirit arrives over the LZ!");
        for i in 1..MAX_BIPEDS {
            if w.bipeds[i].active && w.bipeds[i].riding_obj_name_idx >= FF_DROPSHIP_RIDE_BASE {
                let d2 = (w.bipeds[i].pos[0] - spos[0]).powi(2)
                    + (w.bipeds[i].pos[1] - spos[1]).powi(2)
                    + (w.bipeds[i].pos[2] - spos[2]).powi(2);
                assert!(d2 <= 3.5 * 3.5, "Boarded trooper must stay locked to Spirit bay, d2={d2:.2}");
            }
        }

        // Advance until Spirit #1 finishes hover deployment of all 6 Wave 1 Vanguard Covenant at LZ0
        for _ in 0..240 {
            w.tick_count += 1;
            w.step_firefight(empty_col);
        }
        assert_eq!(w.firefight.wave_spawned, 6);
        let lz0 = DROPSHIP_LZS[0].hover;
        for i in 1..MAX_BIPEDS {
            if w.bipeds[i].active && w.bipeds[i].team == TEAM_COVENANT {
                assert!(w.bipeds[i].riding_obj_name_idx < 0, "All Wave 1 troopers must be released from bays");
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
        // Step through 150-tick intermission + far Drop 1 Spirit deployment (4 Grunt/Jackal probe, zero Elites)
        for _ in 0..420 {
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
        for _ in 0..280 {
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
        for _ in 0..340 {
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
                assert!(b.riding_obj_name_idx < 0, "biped[{i}] should have landed after 340 ticks");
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

    #[test]
    fn firefight_covenant_audio_and_dropship_cues() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.init_a30_firefight(Difficulty::Normal, None);
        let col = CollisionWorld::from_flat(&[]);
        let view = crate::ai::AiViewParams::from_player(&w);

        let mut saw_dropship = false;
        let mut saw_cov_alert = false;
        for _ in 0..240 {
            w.tick_controls_world(crate::controls::ControlValues::default(), col);
            w.step_ai(col, &[], &[], view, false);
            for ev in w.audio_queue.slice() {
                if ev.sound_id == pack_format::SoundId::CovenantDropship {
                    saw_dropship = true;
                }
                if matches!(
                    ev.sound_id,
                    pack_format::SoundId::EliteAlert
                        | pack_format::SoundId::GruntAlert
                        | pack_format::SoundId::JackalAlert
                ) {
                    saw_cov_alert = true;
                }
            }
        }
        assert!(saw_dropship, "Spirit Dropship must emit SoundId::CovenantDropship on arrival/hover");
        assert!(saw_cov_alert, "Dropped Covenant squad must emit species alert battle cries");

        // Verify Elite shield break triggers both ShieldPopExt and ElitePain reliably on any tick
        let ei = w.spawn_ai_actor(ACTOR_ELITE, TEAM_COVENANT, 3, [32.0, -90.0, 62.0], 0.0, 0, 1).unwrap();
        w.tick_count = 7; // odd tick (previously phase-locked out by `tick_count & 3 == 0`)
        w.audio_queue.clear_tick();
        let ps = w.bipeds[ei].shield;
        let ph = w.bipeds[ei].health;
        w.bipeds[ei].shield = 0.0;
        w.emit_damage_audio(ei, ps, ph);
        assert!(
            w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::ShieldPopExt),
            "Elite shield break must emit ShieldPopExt"
        );
        assert!(
            w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::ElitePain),
            "Elite shield break must emit ElitePain even on odd ticks"
        );
    }

    #[test]
    fn coop_firefight_4p_difficulty_scaling_scores_and_wire_roundtrip() {
        use halo_net::lobby::{Bots, LoadTicket, Map, Rules, Seat};
        use halo_net::play::{
            effects::Effects, objective::ObjectiveState, pickups::Pickups,
            projectiles::ArenaProjectiles, vehicles::ArenaVehicles, ArenaEvent, Body, Packet,
            Player, RemotePlayer, MAX_BYTES, MAX_PLAYERS,
        };
        use pack_format::campaign::{MpMode, MpVariant};

        // 1. Verify dynamic player-count difficulty scaling monotonically increases difficulty & wave count
        let (d1, sh1, hp1, ex1) = FirefightState::coop_scaling(1);
        let (d2, sh2, hp2, ex2) = FirefightState::coop_scaling(2);
        let (d3, sh3, hp3, ex3) = FirefightState::coop_scaling(3);
        let (d4, sh4, hp4, ex4) = FirefightState::coop_scaling(4);
        assert_eq!(d1, Difficulty::Normal);
        assert_eq!(d2, Difficulty::Normal);
        assert_eq!(d3, Difficulty::Heroic);
        assert_eq!(d4, Difficulty::Legendary);
        assert!(sh1 < sh2 && sh2 < sh3 && sh3 < sh4);
        assert!(hp1 < hp2 && hp2 < hp3 && hp3 < hp4);
        assert!(ex1 < ex2 && ex2 < ex3 && ex3 < ex4);
        assert!(
            FirefightState::wave_enemy_count_scaled(1, 1, 1, 4)
                > FirefightState::wave_enemy_count_scaled(1, 1, 1, 1)
        );

        // 2. Initialize 4-player Co-op Firefight, verify friendly fire is blocked & per-player scores accumulate
        let mut srv = World::new([4.8, 34.5, 64.0], 2.75);
        srv.mp_config.mode = MpMode::Firefight;
        for s in 0..4 {
            let mut b = Biped::human([4.8 + s as f32, 34.5, 64.0], 2.75);
            b.team = TEAM_HUMAN;
            srv.bipeds[s] = b;
        }
        srv.init_a30_firefight_coop(4, None);
        assert_eq!(srv.difficulty, Difficulty::Legendary, "4P Co-op must escalate to Legendary");
        assert!(srv.is_blocked_friendly_fire(0, 1), "Co-op Spartans must not damage each other");
        assert!(srv.is_blocked_friendly_fire(2, 3));

        // Step until Wave 1 Spirit Dropship deploys Covenant into slots 4..16 (never 0..4!)
        let col = CollisionWorld::from_flat(&[]);
        for _ in 0..160 {
            srv.step_firefight(col);
        }
        let mut first_cov = None;
        for i in 4..MAX_BIPEDS {
            if srv.bipeds[i].active && srv.bipeds[i].team == TEAM_COVENANT {
                first_cov = Some(i);
                break;
            }
        }
        let ci = first_cov.expect("Spirit Dropship must deploy Covenant in slots 4..16");
        assert!(ci >= 4, "Covenant must never overwrite human co-op seats 0..4");
        assert!(!srv.is_blocked_friendly_fire(0, ci), "Spartans must be able to damage Covenant");

        // Credit kills to different players and verify individual leaderboard scores!
        srv.on_firefight_enemy_killed(1, ci, true);
        srv.on_firefight_enemy_killed(2, ci, false);
        assert!(srv.firefight.player_scores[1] > srv.firefight.player_scores[2]);
        assert_eq!(srv.firefight.player_scores[0], 0);
        assert_eq!(srv.best_firefight_scorer_seat(4, 0x0F), 1);

        // 3. Worst-case 4P + Dropship + 12 Covenant ArenaSnapshot MTU & guest wire round-trip
        let mut wf = srv.snapshot_wire_firefight();
        wf.dropship_phase = 2;
        wf.dropship_pos = [-8.5, 49.0, 65.4];
        wf.enemy_count = 12;
        for k in 0..12 {
            wf.enemies[k] = halo_net::play::firefight::WireFirefightEnemy {
                slot: k as u8,
                actor_kind: (k % 3) as u8,
                armor_tint: if k == 0 { 4 } else { 1 },
                weapon_kind: 2,
                pos: [-8.0 + k as f32, 48.0, 60.5],
                yaw: 1.5,
                speed_4bit: 6,
                grounded: true,
                dead: false,
                crouching: false,
                special: k == 0,
                health_pct: 220,
                shield_pct: 180,
                anim_hint: 2,
                hit_flash: 4,
                sfx_cue: (1u8 << 4) | halo_net::play::firefight::FF_SFX_ALERT,
            };
        }
        let rules = Rules {
            map: Map::FirefightHalo,
            mode: MpMode::Firefight,
            variant: MpVariant::Classic,
            score_limit: 0,
            bots: Bots::Off,
            friendly_fire: false,
        };
        let ticket = LoadTicket {
            session: 9,
            attempt: 1,
            revision: 1,
            round: 1,
            seat: Seat::Guest,
            rules,
            digest: 0x1234_5678,
        };
        let alive_p = Player { health: 75.0, shield: 75.0, next_start: 1, ..Player::default() };
        let mut remotes = [None; MAX_PLAYERS];
        for s in 1..4 {
            remotes[s] = Some(RemotePlayer::from_player(alive_p));
        }
        let pkt = Packet {
            start: 1,
            tick: 120,
            body: Body::ArenaSnapshot {
                accepted: Some(118),
                local_seat: 0,
                player_count: 4,
                active_mask: 0x0F,
                team_mask: 0,
                bot_mask: 0,
                pings: [24, 35, 48, 62, u16::MAX, u16::MAX, u16::MAX, u16::MAX],
                event: ArenaEvent::default(),
                local: alive_p,
                remotes,
                pickups: Pickups::default(),
                projectiles: ArenaProjectiles::default(),
                vehicles: ArenaVehicles::default(),
                objective: ObjectiveState::Firefight(wf),
                effects: Effects::default(),
            },
        };
        let mut buf = [0u8; MAX_BYTES];
        let wire = pkt.encode(ticket, &mut buf).expect("4P Firefight snapshot must fit MTU");
        assert!(wire.len() <= MAX_BYTES, "4P Firefight snapshot {} B exceeds MTU", wire.len());
        let decoded = Packet::decode(ticket, wire).expect("4P Firefight snapshot must decode");
        let Body::ArenaSnapshot { objective: ObjectiveState::Firefight(dec_ff), .. } = decoded.body else {
            panic!("Expected ObjectiveState::Firefight");
        };
        assert_eq!(dec_ff.player_scores, wf.player_scores);
        assert_eq!(dec_ff.enemy_count, 12);
        assert_eq!(dec_ff.dropship_phase, 2);

        // Apply on Guest world and verify Spirit Dropship + all 12 Covenant + all 4 scores materialize!
        let mut guest = World::new([4.8, 34.5, 64.0], 2.75);
        guest.mp_config.mode = MpMode::Firefight;
        guest.apply_wire_firefight(&dec_ff, true);
        assert_eq!(guest.firefight.player_scores, wf.player_scores);
        assert_eq!(guest.firefight.alive_enemies, 12);
        assert!(guest.vehicles[0].active && guest.vehicles[0].kind == VehicleKind::CovenantDropship);
        assert_eq!(guest.bipeds[4].armor_color, 4, "Gold Zealot tint synced to guest");
    }

    #[test]
    fn firefight_spark_bounds_supply_racks_escalation_and_bonus_round() {
        // Every perimeter ambush pocket must be >= 18 wu from spawn and safely inside bounds
        for (pi, &(pos, _)) in SPARK_AMBUSH_POCKETS.iter().enumerate() {
            let d = crate::sqrtf_approx(
                (pos[0] - FF_C10_PLAYER_SPAWN[0]).powi(2)
                    + (pos[1] - FF_C10_PLAYER_SPAWN[1]).powi(2),
            );
            assert!(d >= 18.0, "Ambush pocket {pi} must be >= 18 wu from spawn, got {d:.2}");
            assert!(pos[0] >= FF_C10_X_MIN + 1.5 && pos[0] <= FF_C10_X_MAX - 1.5);
            assert!(pos[1] >= FF_C10_Y_MIN + 1.5 && pos[1] <= FF_C10_Y_MAX - 1.5);
        }

        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.init_c10_firefight(Difficulty::Normal, None);
        assert!(w.firefight.active);
        assert!(w.firefight.is_flood_firefight());
        assert_eq!(w.script_vm.mission_id, FIREFIGHT_SPARK_MISSION_ID);
        assert_eq!(w.firefight.dropship_idx, -1, "ff_spark must NEVER spawn Covenant Spirit Dropships");
        assert!(w.vehicles.iter().all(|v| !v.active));
        assert_eq!(w.bipeds[0].pos, FF_C10_PLAYER_SPAWN);
        // Verify holdout supply racks (Shotgun, 2x Health Packs, Ammo, Frags, AR, Pistol)
        assert_eq!(w.pickups.iter().filter(|p| p.active).count(), SPARK_SUPPLY_RACKS.len());
        assert!(w.pickups.iter().any(|p| p.active && p.is_weapon && p.subtype == WeaponKind::Shotgun as u8));
        assert_eq!(
            w.pickups.iter().filter(|p| p.active && !p.is_weapon && p.subtype == EQIP_SUB_HEALTH_PACK).count(),
            2
        );
        // Verify eerie rain/swamp ambience queued on init (zero background music or campaign dialog!)
        assert!(!w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::FirefightSparkMusic));
        assert!(w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::FirefightSparkAmbience));

        // Verify ALL 4 perimeter bounds clamp with PAD=0.45 wu + Z safety guard!
        w.bipeds[0].pos = [-165.0, -55.0, 38.5];
        w.bipeds[0].vel = [-4.0, -4.0, 0.0];
        w.enforce_firefight_bounds();
        assert!((w.bipeds[0].pos[0] - (FF_C10_X_MIN + 0.45)).abs() < 1e-4);
        assert!((w.bipeds[0].pos[1] - (FF_C10_Y_MIN + 0.45)).abs() < 1e-4);
        assert!(w.firefight.boundary_warn_ticks > 0);
        w.bipeds[0].pos = [-85.0, 12.0, 59.0];
        w.bipeds[0].vel = [4.0, 4.0, 3.0];
        w.enforce_firefight_bounds();
        assert!((w.bipeds[0].pos[0] - (FF_C10_X_MAX - 0.45)).abs() < 1e-4);
        assert!((w.bipeds[0].pos[1] - (FF_C10_Y_MAX - 0.45)).abs() < 1e-4);
        assert!((w.bipeds[0].pos[2] - FF_C10_Z_MAX).abs() < 1e-4);
        w.bipeds[0].pos = [-120.0, -20.0, 30.0];
        w.enforce_firefight_bounds();
        assert_eq!(w.bipeds[0].pos, FF_C10_PLAYER_SPAWN);

        // Step director to spawn Wave 1 Flood ambush pack (Infection scouts + Human Combat vanguard)
        let empty_col = CollisionWorld::EMPTY;
        for _ in 0..80 {
            w.tick_count += 1;
            w.step_firefight(empty_col);
        }
        assert_eq!(w.firefight.wave_spawned, 6);
        assert_eq!(w.firefight.alive_enemies, 6);
        assert!(w.vehicles.iter().all(|v| !v.active), "ff_spark must keep zero dropships");
        let first_pocket = w.firefight.last_lz_idx;
        let has_combat_human = (1..MAX_BIPEDS)
            .any(|i| w.bipeds[i].active && w.bipeds[i].team == TEAM_FLOOD && w.ai[i].actor_kind == ACTOR_FLOOD_COMBAT_HUMAN);
        let has_infection = (1..MAX_BIPEDS)
            .any(|i| w.bipeds[i].active && w.bipeds[i].team == TEAM_FLOOD && w.ai[i].actor_kind == ACTOR_FLOOD_INFECTION);
        assert!(has_combat_human && has_infection, "Wave 1 must spawn Human Combat + Infection scouts");

        // Kill 4 Flood -> straggler navpoint activates for <= 3 remaining Flood!
        let mut killed = 0;
        for i in 1..MAX_BIPEDS {
            if w.bipeds[i].active && w.bipeds[i].team == TEAM_FLOOD && killed < 4 {
                w.bipeds[i].health = 0.0;
                w.on_firefight_enemy_killed(0, i, false);
                killed += 1;
            }
        }
        w.step_firefight(empty_col);
        assert_eq!(w.firefight.alive_enemies, 2);
        assert!(w.firefight_straggler_target().is_some(), "Straggler navpoint must track <= 3 remaining Flood");

        // Verify escalating Flood archetypes across Waves 2..5 & Bonus Round
        let (w2_ak, _, _, _) = FirefightState::pick_flood_archetype(1, 1, 2, 1, 0, false);
        assert_eq!(w2_ak, ACTOR_FLOOD_CARRIER, "Wave 2 Stage 1 must introduce Carrier Forms");
        let (w3_ak, _, _, _) = FirefightState::pick_flood_archetype(1, 1, 3, 0, 0, false);
        assert_eq!(w3_ak, ACTOR_FLOOD_COMBAT_ELITE, "Wave 3 must introduce Shielded Elite Combat Forms");
        let (w5_ak, w5_wk, w5_sm, _) = FirefightState::pick_flood_archetype(1, 1, 5, 2, 0, false);
        assert_eq!(w5_ak, ACTOR_FLOOD_COMBAT_ELITE);
        assert_eq!(w5_wk, WeaponKind::Shotgun as u8);
        assert!(w5_sm >= 1.6, "Wave 5 Finale Commander must have boosted Elite shields");
        assert_eq!(firefight_popup_label(FF_POPUP_FLOOD_COMBAT), "COMBAT");
        assert_eq!(firefight_popup_label(FF_POPUP_FLOOD_CARRIER), "CARRIER");
        assert_eq!(firefight_popup_label(FF_POPUP_FLOOD_INFECTION), "INFECTION");

        // Clear Wave 1 -> advance into Wave 2 and verify pocket rotation!
        for i in 1..MAX_BIPEDS {
            if w.bipeds[i].active && w.bipeds[i].team == TEAM_FLOOD {
                w.bipeds[i].health = 0.0;
            }
        }
        w.step_firefight(empty_col);
        assert_eq!(w.firefight.wave, 2);
        for _ in 0..170 {
            w.tick_count += 1;
            w.step_firefight(empty_col);
        }
        assert_ne!(w.firefight.last_lz_idx, first_pocket, "Ambush pocket must rotate away from previous pocket");

        // Trigger End-of-Set 45s Infection Frenzy Bonus Round!
        for i in 1..MAX_BIPEDS {
            w.bipeds[i] = Biped::EMPTY;
        }
        w.firefight.round = FF_ROUNDS_PER_SET;
        w.firefight.wave = FF_WAVES_PER_ROUND;
        w.firefight.wave_spawned = w.firefight.wave_total;
        w.firefight.alive_enemies = 0;
        w.step_firefight(empty_col);
        assert!(w.firefight.bonus_round);
        assert_eq!(w.firefight.banner_kind, FF_BANNER_FLOOD_BONUS_ROUND);
        assert_eq!(w.firefight.bonus_ticks, FF_BONUS_ROUND_TICKS);
        assert!(w.firefight.alive_enemies >= 3, "Infection Frenzy Bonus Round must immediately deploy swarm");
    }

    #[test]
    fn firefight_flood_carrier_spore_burst_and_audio_cues() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.init_c10_firefight(Difficulty::Normal, None);
        let col = CollisionWorld::from_flat(&[]);
        let ppos = w.bipeds[0].pos;

        // 1. Flood Carrier proximity swell -> FloodCarrierSwell -> FloodCarrierPop -> splash damage + 4-6 Infection Forms!
        let ci = w
            .spawn_ai_actor(ACTOR_FLOOD_CARRIER, TEAM_FLOOD, 255, [ppos[0] + 1.8, ppos[1], ppos[2]], core::f32::consts::PI, 0, 0)
            .unwrap();
        assert!((w.bipeds[ci].max_health - 50.0).abs() < 0.01, "Carrier HP must be 50");
        w.ai[ci].seen_target = true;
        w.ai[ci].target_idx = 0;
        w.ai[ci].alert_ticks = 200;
        let player_sh_before = w.bipeds[0].shield;

        let mut saw_swell = false;
        let mut saw_pop = false;
        let view = crate::ai::AiViewParams::from_player(&w);
        for _ in 0..40 {
            w.audio_queue.clear_tick();
            w.tick_count += 1;
            w.step_ai(col, &[], &[], view, false);
            for ev in w.audio_queue.slice() {
                if ev.sound_id == pack_format::SoundId::FloodCarrierSwell {
                    saw_swell = true;
                }
                if ev.sound_id == pack_format::SoundId::FloodCarrierPop {
                    saw_pop = true;
                }
            }
            if w.ai[ci].carrier_detonated {
                break;
            }
        }
        assert!(saw_swell, "Carrier proximity must emit FloodCarrierSwell before popping");
        assert!(saw_pop, "Carrier detonation must emit FloodCarrierPop");
        assert!(w.ai[ci].carrier_detonated && w.bipeds[ci].health <= 0.0);
        assert!(
            w.bipeds[0].shield < player_sh_before,
            "Carrier spore explosion must deal splash damage to nearby player"
        );
        let spawned_inf: usize = (1..MAX_BIPEDS)
            .filter(|&i| w.bipeds[i].active && w.bipeds[i].health > 0.0 && w.ai[i].actor_kind == ACTOR_FLOOD_INFECTION)
            .count();
        assert!(
            (4..=6).contains(&spawned_inf),
            "Carrier detonation must spawn 4–6 live Flood Infection Forms, got {spawned_inf}"
        );

        // 1b. Lethal-hit Carrier windup + staggered domino chain-detonation to an adjacent Carrier!
        let c1 = w
            .spawn_ai_actor(ACTOR_FLOOD_CARRIER, TEAM_FLOOD, 255, [ppos[0] + 10.0, ppos[1], ppos[2]], core::f32::consts::PI, 0, 0)
            .unwrap();
        let c2 = w
            .spawn_ai_actor(ACTOR_FLOOD_CARRIER, TEAM_FLOOD, 255, [ppos[0] + 11.4, ppos[1], ppos[2]], core::f32::consts::PI, 0, 0)
            .unwrap();
        w.audio_queue.clear_tick();
        w.bipeds[c1].health = 0.0;
        w.record_kill_and_blood(0, c1, col);
        assert!(
            w.ai[c1].carrier_swell_ticks > 0 && !w.ai[c1].carrier_detonated,
            "Killed Carrier must play visible swell windup before exploding"
        );
        assert_eq!(w.bipeds[c1].anim_clip, pack_format::ANIM_CLIP_MELEE_RIFLE);
        assert!(w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::FloodCarrierSwell));
        for _ in 0..30 {
            w.tick_controls_world(crate::controls::ControlValues::default(), col);
            if w.ai[c1].carrier_detonated && w.ai[c2].carrier_detonated {
                break;
            }
        }
        assert!(w.ai[c1].carrier_detonated, "Killed Carrier must detonate after swell windup");
        assert!(w.ai[c2].carrier_detonated, "Adjacent Carrier must chain-detonate in staggered cascade");

        // 2. Popping a Flood Infection Form in 1 hit emits FloodInfectionPop, awards INFECTION popup,
        //    AND chain-pops adjacent Infection Forms within 0.85 wu!
        let inf_a = w
            .spawn_ai_actor(ACTOR_FLOOD_INFECTION, TEAM_FLOOD, 255, [ppos[0] - 8.0, ppos[1], ppos[2]], 0.0, 0, 0)
            .unwrap();
        let inf_b = w
            .spawn_ai_actor(ACTOR_FLOOD_INFECTION, TEAM_FLOOD, 255, [ppos[0] - 7.5, ppos[1], ppos[2]], 0.0, 0, 0)
            .unwrap();
        assert!((w.bipeds[inf_a].max_health - 1.0).abs() < 0.01, "Retail c10 Infection HP must be 1.0");
        w.audio_queue.clear_tick();
        let prev_hp = w.bipeds[inf_a].health;
        w.bipeds[inf_a].apply_damage(10.0); // Single AR bullet (10 dmg) must 1-hit pop!
        assert!(w.bipeds[inf_a].health <= 0.0, "Infection Form must die in 1 hit");
        w.emit_damage_audio(inf_a, 0.0, prev_hp);
        w.record_kill_and_blood(0, inf_a, col);
        assert!(
            w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::FloodInfectionPop),
            "Popped Infection Form must emit FloodInfectionPop"
        );
        assert!(
            w.bipeds[inf_b].health <= 0.0,
            "Adjacent Infection Form within 0.85 wu must chain-pop on sibling death"
        );
        assert_eq!(w.firefight.popups[0].kind, FF_POPUP_FLOOD_INFECTION);

        // 3. Shielded Flood Elite Combat Form has retail HP + rechargeable shields & emits FloodCombatPain/Death!
        let ei = w
            .spawn_ai_actor(ACTOR_FLOOD_COMBAT_ELITE, TEAM_FLOOD, WeaponKind::PlasmaRifle as u8, [ppos[0] + 6.0, ppos[1], ppos[2]], core::f32::consts::PI, 0, 0)
            .unwrap();
        assert!((w.bipeds[ei].max_health - 130.0).abs() < 0.01);
        assert!((w.bipeds[ei].max_shield - 75.0).abs() < 0.01 && w.bipeds[ei].shield > 0.0, "Flood Elite Combat must have 75 energy shields");
        w.audio_queue.clear_tick();
        let ps = w.bipeds[ei].shield;
        let ph = w.bipeds[ei].health;
        w.bipeds[ei].shield = 0.0;
        w.emit_damage_audio(ei, ps, ph);
        assert!(w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::ShieldPopExt));
        assert!(w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::FloodCombatPain));
        w.audio_queue.clear_tick();
        w.bipeds[ei].health = 0.0;
        w.emit_damage_audio(ei, 0.0, ph);
        assert!(w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::FloodCombatDeath));
    }

    #[test]
    fn firefight_flood_combat_leap_and_resurrection_parity() {
        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.init_c10_firefight(Difficulty::Normal, None);
        let zf = w.bipeds[0].pos[2];
        let floor_tris = [
            pack_format::PackCollisionTri {
                v0: [FF_C10_X_MIN - 2.0, FF_C10_Y_MIN - 2.0, zf],
                v1: [FF_C10_X_MAX + 2.0, FF_C10_Y_MIN - 2.0, zf],
                v2: [FF_C10_X_MAX + 2.0, FF_C10_Y_MAX + 2.0, zf],
                normal: [0.0, 0.0, 1.0],
                d: zf,
                flags: 0,
                _p1: 0.0,
                _p2: 0.0,
            },
            pack_format::PackCollisionTri {
                v0: [FF_C10_X_MIN - 2.0, FF_C10_Y_MIN - 2.0, zf],
                v1: [FF_C10_X_MAX + 2.0, FF_C10_Y_MAX + 2.0, zf],
                v2: [FF_C10_X_MIN - 2.0, FF_C10_Y_MAX + 2.0, zf],
                normal: [0.0, 0.0, 1.0],
                d: zf,
                flags: 0,
                _p1: 0.0,
                _p2: 0.0,
            },
        ];
        let col = CollisionWorld::from_flat(&floor_tris);
        w.bipeds[0].on_ground = true;
        let ppos = w.bipeds[0].pos;

        // 1. Flood Combat Human ballistic leap (`ANIM_CLIP_LEAP_START = 59` -> `ANIM_CLIP_LEAP_AIRBORNE = 60` + `FloodCombatLeap`)
        let fi = w
            .spawn_ai_actor(ACTOR_FLOOD_COMBAT_HUMAN, TEAM_FLOOD, 255, [ppos[0] + 4.2, ppos[1], zf], core::f32::consts::PI, 0, 0)
            .unwrap();
        w.bipeds[fi].on_ground = true;
        assert!((w.bipeds[fi].max_health - 115.0).abs() < 0.01, "Combat Human HP must be 115");
        w.ai[fi].seen_target = true;
        w.ai[fi].target_idx = 0;
        w.ai[fi].alert_ticks = 240;
        let view = crate::ai::AiViewParams::from_player(&w);
        let mut saw_leap_sfx = false;
        let mut saw_leap_start = false;
        let mut saw_leap_air = false;
        for _ in 0..75 {
            w.audio_queue.clear_tick();
            w.step_ai(col, &[], &[], view, false);
            if w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::FloodCombatLeap) {
                saw_leap_sfx = true;
            }
            w.tick_controls_world(crate::controls::ControlValues::default(), col);
            if w.bipeds[fi].anim_clip == pack_format::ANIM_CLIP_LEAP_START {
                saw_leap_start = true;
            }
            if w.bipeds[fi].anim_clip == pack_format::ANIM_CLIP_LEAP_AIRBORNE {
                saw_leap_air = true;
            }
            if saw_leap_sfx && saw_leap_start && saw_leap_air {
                break;
            }
        }
        assert!(saw_leap_sfx, "Flood Combat Form must emit FloodCombatLeap on 2.5..5.5 wu pounce");
        assert!(saw_leap_start, "Flood Combat Form leap must play ANIM_CLIP_LEAP_START (59)");
        assert!(saw_leap_air, "Flood Combat Form leap must transition to ANIM_CLIP_LEAP_AIRBORNE (60)");

        // 2. Body-shot knockdown triggers Halo CE feign-death -> resurrection (`ANIM_CLIP_RESURRECT = 63` + `FloodCombatAlert`) ONCE!
        //    Pick a deterministic RNG seed that hits the 65% feign-death roll cleanly.
        let mut ri = 0usize;
        for attempt in 0..16u32 {
            let idx = w
                .spawn_ai_actor(ACTOR_FLOOD_COMBAT_HUMAN, TEAM_FLOOD, 255, [ppos[0] + 8.0 + attempt as f32, ppos[1], ppos[2]], core::f32::consts::PI, 0, 0)
                .unwrap();
            w.bipeds[idx].on_ground = true;
            w.bipeds[idx].health = 0.0;
            w.ai[idx].flood_perma_kill = false;
            w.record_kill_and_blood(0, idx, col);
            if w.ai[idx].flood_feign_ticks > 0 {
                ri = idx;
                break;
            }
            w.bipeds[idx] = Biped::EMPTY;
            w.ai[idx] = crate::ai::AiState::EMPTY;
        }
        assert!(ri != 0, "Non-Shotgun body kills must trigger Flood Combat feign-death (~65%)");
        assert!(w.ai[ri].flood_resurrected, "Feign-death must mark flood_resurrected so it can only revive once");
        let kills_before_revive = w.firefight.kills;
        let mut saw_resurrect_clip = false;
        let mut saw_alert_sfx = false;
        for _ in 0..120 {
            w.audio_queue.clear_tick();
            w.tick_controls_world(crate::controls::ControlValues::default(), col);
            if w.bipeds[ri].anim_clip == pack_format::ANIM_CLIP_RESURRECT {
                saw_resurrect_clip = true;
            }
            if w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::FloodCombatAlert) {
                saw_alert_sfx = true;
            }
            if w.bipeds[ri].health > 0.0 && saw_resurrect_clip {
                break;
            }
        }
        assert!(w.bipeds[ri].health > 0.0, "Feigning Flood Combat Form must resurrect with restored HP");
        assert!(saw_resurrect_clip, "Resurrecting Flood Combat Form must play ANIM_CLIP_RESURRECT (63)");
        assert!(saw_alert_sfx, "Resurrecting Flood Combat Form must emit FloodCombatAlert shriek");
        assert_eq!(w.firefight.kills, kills_before_revive, "Feign-death must NOT double-award Firefight kills");

        // Second death MUST be permanent (never resurrects twice!) and award kill credit!
        w.bipeds[ri].health = 0.0;
        w.record_kill_and_blood(0, ri, col);
        assert_eq!(w.ai[ri].flood_feign_ticks, 0, "Resurrected Flood Combat Form must die permanently on second kill");
        assert_eq!(w.firefight.kills, kills_before_revive + 1, "Permanent kill must award Firefight kill credit");

        // 3. Shotgun / headshot / melee / explosive kill (`flood_perma_kill = true`) NEVER resurrects!
        for attempt in 0..8u32 {
            let pk = w
                .spawn_ai_actor(ACTOR_FLOOD_COMBAT_HUMAN, TEAM_FLOOD, 255, [ppos[0] - 6.0 - attempt as f32, ppos[1], ppos[2]], 0.0, 0, 0)
                .unwrap();
            w.bipeds[pk].health = 0.0;
            w.ai[pk].flood_perma_kill = true;
            w.record_kill_and_blood(0, pk, col);
            assert_eq!(w.ai[pk].flood_feign_ticks, 0, "Shotgun/Headshot/Melee/Explosive kills must prevent resurrection 100% of the time");
            w.bipeds[pk] = Biped::EMPTY;
            w.ai[pk] = crate::ai::AiState::EMPTY;
        }
    }

    #[test]
    fn firefight_real_c10_bsp0_solid_ground_zero_wall_crossings_and_zero_marines() {
        extern crate std;
        let path = "/Users/alexchung/.config/ppsspp/PSP/GAME/HALO/packs/ff_spark/bsp0.hpak";
        let Ok(bytes) = std::fs::read(path) else { return };
        let hdr = pack_format::parse_header(&bytes).expect("ff_spark bsp0 hdr");
        let (ch, cells, tris) = pack_format::pack_collision(&bytes, hdr).expect("ff_spark collision");
        let col = CollisionWorld::from_pack(ch, cells, tris);
        let nav = pack_format::pack_pathfinding(&bytes, hdr)
            .map(|(_, n, _)| n)
            .unwrap_or(&[]);

        let mut w = World::new([0.0, 0.0, 0.0], 0.0);
        w.init_c10_firefight(Difficulty::Normal, Some(col));
        assert_eq!(w.script_vm.mission_id, FIREFIGHT_SPARK_MISSION_ID);
        assert!(
            w.bipeds[0].pos[2] > 37.5 && w.bipeds[0].pos[2] < 40.5,
            "Player must stand solidly on ff_spark swamp clearing: {:?}",
            w.bipeds[0].pos
        );
        // Zero AI Marines/soldiers, zero Spirit dropships!
        assert!(
            (1..MAX_BIPEDS).all(|i| !w.bipeds[i].active || w.bipeds[i].team != TEAM_HUMAN),
            "ff_spark must have ZERO friendly AI Marines!"
        );
        assert!(w.vehicles.iter().all(|v| !v.active), "ff_spark must have ZERO Dropships/vehicles!");

        let view = crate::ai::AiViewParams::from_player(&w);
        let mut saw_spark_music = false;
        let mut saw_spark_ambience = false;
        for _ in 0..360 {
            w.tick_controls_world(crate::controls::ControlValues::default(), col);
            w.step_ai(col, nav, &[], view, false);
            for ev in w.audio_queue.slice() {
                if ev.sound_id == pack_format::SoundId::FirefightSparkMusic {
                    saw_spark_music = true;
                }
                if ev.sound_id == pack_format::SoundId::FirefightSparkAmbience {
                    saw_spark_ambience = true;
                }
                assert!(
                    !matches!(
                        ev.sound_id,
                        pack_format::SoundId::DialogIntro
                            | pack_format::SoundId::DialogCombat
                            | pack_format::SoundId::MusicLoop
                    ),
                    "ff_spark must NEVER queue Cortana/campaign dialog or campaign music!"
                );
            }
        }
        assert!(!saw_spark_music, "ff_spark must keep eerie swamp silence/rain with no background music");
        assert!(saw_spark_ambience, "ff_spark must trigger FirefightSparkAmbience");
        assert!(w.firefight.wave_spawned >= 6, "Wave 1 must spawn all 6 Flood");
        assert_eq!(w.wall_crossings, 0, "Zero wall crossings in sliced ff_spark arena");
        assert!(
            (1..MAX_BIPEDS).all(|i| !w.bipeds[i].active || w.bipeds[i].team != TEAM_HUMAN),
            "ff_spark must NEVER spawn AI Marines"
        );
        for i in 0..MAX_BIPEDS {
            let b = w.bipeds[i];
            if b.active && b.health > 0.0 {
                assert!(
                    b.pos[0] >= FF_C10_X_MIN - 0.01 && b.pos[0] <= FF_C10_X_MAX + 0.01,
                    "biped[{i}] X out of ff_spark bounds: {:?}",
                    b.pos
                );
                assert!(
                    b.pos[1] >= FF_C10_Y_MIN - 0.01 && b.pos[1] <= FF_C10_Y_MAX + 0.01,
                    "biped[{i}] Y out of ff_spark bounds: {:?}",
                    b.pos
                );
                assert!(
                    b.pos[2] >= FF_C10_Z_MIN && b.pos[2] <= FF_C10_Z_MAX,
                    "biped[{i}] Z out of ff_spark solid ground range: {:?}",
                    b.pos
                );
            }
        }
    }

    #[test]
    fn firefight_flood_ce_combat_parity_damage_mutilation_shield_pop_disarm_and_rockets() {
        let mut w = World::new([0.0; 3], 0.0);
        w.init_c10_firefight(Difficulty::Normal, None);
        assert!(w.bipeds[0].flashlight, "ff_spark must auto-enable helmet flashlight in dark swamp");
        assert!(
            w.pickups.iter().any(|p| p.active && !p.is_weapon && p.subtype == EQIP_SUB_PLASMA_GRENADE),
            "ff_spark supply racks must include sticky Plasma Grenades"
        );
        assert!(
            w.pickups.iter().any(|p| p.active && !p.is_weapon && p.subtype == EQIP_SUB_SHOTGUN_AMMO),
            "ff_spark supply racks must include M90 Shotgun shell resupply"
        );

        // 1. Late-wave Rocket Launcher Flood & BLOATED skull extra Carrier escalation
        let (r3w4_ak, r3w4_wk, _, _) = FirefightState::pick_flood_archetype(1, 3, 4, 1, 0, false);
        assert_eq!(r3w4_ak, ACTOR_FLOOD_COMBAT_HUMAN);
        assert_eq!(r3w4_wk, WeaponKind::RocketLauncher as u8, "Round 3 Wave 4 must introduce Rocket Flood!");
        let (r3w3_ak, _, _, _) = FirefightState::pick_flood_archetype(1, 3, 3, 0, 3, false);
        assert_eq!(r3w3_ak, ACTOR_FLOOD_CARRIER, "Round 3 BLOATED skull must add extra Carriers!");

        // 2. Retail Halo CE Flood no-headshot instakill & Sniper pass-through resistance
        let col = CollisionWorld::from_flat(&[]);
        let ppos = w.bipeds[0].pos;
        w.bipeds[0].yaw = 0.0;
        w.bipeds[0].pitch = 0.0;
        w.bipeds[0].weapons[0] = crate::WeaponSlot {
            kind: WeaponKind::SniperRifle,
            mag_ammo: 4,
            reserve_ammo: 16,
        };
        w.bipeds[0].active_weapon = 0;
        let fi = w
            .spawn_ai_actor(ACTOR_FLOOD_COMBAT_HUMAN, TEAM_FLOOD, WeaponKind::AssaultRifle as u8, [ppos[0] + 5.0, ppos[1], ppos[2]], core::f32::consts::PI, 0, 0)
            .expect("spawn Flood Combat");
        let hp_before = w.bipeds[fi].health;
        // Aim squarely at Flood Combat head height
        w.bipeds[0].pitch = 0.025;
        let cv_fire = crate::controls::ControlValues { fire: true, ..Default::default() };
        w.tick_controls_world(cv_fire, col);
        assert!(
            w.bipeds[fi].health > 0.0 && w.bipeds[fi].health > hp_before - 40.0,
            "Sniper shot to Flood Combat head must NOT instakill and must apply ~0.25x pass-through (before={hp_before}, after={})",
            w.bipeds[fi].health
        );

        // 3. Weapon-arm dismemberment: non-lethal damage below 38% HP drops gun & switches to melee-only (`weapon_kind == 255`)
        w.bipeds[fi].health = w.bipeds[fi].max_health * 0.42;
        w.bipeds[0].weapons[0] = crate::WeaponSlot {
            kind: WeaponKind::AssaultRifle,
            mag_ammo: 60,
            reserve_ammo: 180,
        };
        w.bipeds[0].pitch = 0.0;
        w.bipeds[0].fire_cooldown = 0;
        w.tick_controls_world(cv_fire, col);
        assert!(w.ai[fi].flood_disarmed, "Flood Combat dropping below 38% HP must disarm its weapon arm!");
        assert_eq!(w.ai[fi].weapon_kind, 255, "Disarmed Flood Combat must switch to melee-only rush!");

        // 4. Corpse mutilation ("double-tap"): shooting/mutilating a feigning Flood corpse permanently stops resurrection!
        w.bipeds[fi].health = 0.0;
        w.ai[fi].flood_feign_ticks = 60;
        w.ai[fi].flood_resurrected = true;
        let kills_before = w.firefight.kills;
        assert!(w.mutilate_feigning_flood_corpse(0, fi, w.bipeds[fi].pos, col));
        assert_eq!(w.ai[fi].flood_feign_ticks, 0, "Mutilated Flood corpse must cancel resurrection!");
        assert!(w.ai[fi].flood_perma_kill);
        assert_eq!(w.firefight.kills, kills_before + 1, "Mutilating feigning corpse must credit deferred kill!");

        // 5. Infection Form shield-pop: leaping onto shielded Spartan pops Infection Form immediately!
        w.bipeds[0].shield = 75.0;
        w.bipeds[0].health = 75.0;
        let inf = w
            .spawn_ai_actor(ACTOR_FLOOD_INFECTION, TEAM_FLOOD, 255, [ppos[0] + 0.65, ppos[1], ppos[2]], core::f32::consts::PI, 0, 0)
            .expect("spawn Infection Form");
        w.ai[inf].melee_cd = 0;
        w.ai[inf].seen_target = true;
        w.ai[inf].target_idx = 0;
        w.ai[inf].alert_ticks = 120;
        w.ai[inf].behavior = crate::ai::AiBehavior::Attack;
        let view = crate::ai::AiViewParams::from_player(&w);
        for _ in 0..8 {
            w.step_ai(col, &[], &[], view, false);
            if w.bipeds[inf].health <= 0.0 {
                break;
            }
        }
        assert!(w.bipeds[inf].health <= 0.0, "Infection Form must pop immediately when hitting active MJOLNIR shields!");
        assert!(w.bipeds[0].shield < 75.0, "Shield-popped Infection Form must drain a small chunk of shield!");
        assert_eq!(w.bipeds[0].health, 75.0, "Active shields must block Infection Form health damage!");
    }

    #[test]
    fn firefight_audit_fixes_coop_damage_spirit_disarm_banners_and_targeting() {
        let col = CollisionWorld::from_flat(&[]);

        // 1. Round 2 / Round 3 / Set 2 Skull banners must never be blank on either Covenant or Flood!
        assert!(firefight_banner_text_for(FF_BANNER_SKULL_TOUGH_LUCK, false).contains("TOUGH LUCK"));
        assert!(firefight_banner_text_for(FF_BANNER_SKULL_TOUGH_LUCK, true).contains("FRENZIED"));
        assert!(firefight_banner_text_for(FF_BANNER_SKULL_CATCH, false).contains("CATCH"));
        assert!(firefight_banner_text_for(FF_BANNER_SKULL_CATCH, true).contains("BLOATED"));
        assert!(firefight_banner_text_for(FF_BANNER_SKULL_MYTHIC, true).contains("MYTHIC"));

        // 2. Online Co-op Seat 2 takes identical player-scaled Flood Shotgun & Carrier damage as Seat 0
        //    even when `effects.is_some()` (authoritative multiplayer projectile path)!
        let mut w = World::new([0.0; 3], 0.0);
        w.init_c10_firefight_coop(3, None);
        for s in 0..3 {
            w.bipeds[s] = Biped::EMPTY;
            w.bipeds[s].active = true;
            w.bipeds[s].is_player = true;
            w.bipeds[s].team = TEAM_HUMAN;
            w.bipeds[s].health = 75.0;
            w.bipeds[s].max_health = 75.0;
            w.bipeds[s].shield = 75.0;
            w.bipeds[s].max_shield = 75.0;
            w.bipeds[s].pos = [FF_C10_PLAYER_SPAWN[0] + (s as f32) * 3.0, FF_C10_PLAYER_SPAWN[1], FF_C10_PLAYER_SPAWN[2]];
        }
        let fi = w
            .spawn_ai_actor(
                ACTOR_FLOOD_COMBAT_HUMAN,
                TEAM_FLOOD,
                WeaponKind::Shotgun as u8,
                [w.bipeds[2].pos[0] + 2.0, w.bipeds[2].pos[1], w.bipeds[2].pos[2]],
                core::f32::consts::PI,
                0,
                0,
            )
            .expect("spawn Flood Shotgunner");
        // Fire a Flood Shotgun pellet straight into Seat 2 with `duel = true` and `effects: Some(...)`
        let p_origin = [w.bipeds[2].pos[0] + 0.5, w.bipeds[2].pos[1], w.bipeds[2].pos[2] + 0.45];
        w.spawn_projectile(crate::ProjectileKind::Bullet, fi as u16, p_origin, [-24.0, 0.0, 0.0], 20)
            .expect("spawn pellet");
        let mut fx = crate::Effects::default();
        w.integrate_world(
            col,
            None,
            [false; halo_net::play::MAX_PLAYERS],
            Some(&mut fx),
            crate::multiplayer::BulletTargets::default(),
        );
        let seat2_dmg = 75.0 - w.bipeds[2].shield;
        assert!(
            seat2_dmg > 0.2 && seat2_dmg < 3.0,
            "Co-op Seat 2 Flood Shotgun pellet must deal fair scaled damage (~0.7-1.5), NOT 12.0 PvP damage! got {seat2_dmg}"
        );

        // Carrier detonation on Seat 2 must deal fair player splash (<= 55), NOT 110.0 AI-vs-AI!
        w.bipeds[2].shield = 75.0;
        w.bipeds[2].health = 75.0;
        let ci = w
            .spawn_ai_actor(
                ACTOR_FLOOD_CARRIER,
                TEAM_FLOOD,
                255,
                [w.bipeds[2].pos[0] + 0.5, w.bipeds[2].pos[1], w.bipeds[2].pos[2]],
                0.0,
                0,
                0,
            )
            .expect("spawn Carrier");
        w.detonate_flood_carrier(ci, col);
        let carrier_dmg = (75.0 - w.bipeds[2].shield) + (75.0 - w.bipeds[2].health);
        assert!(
            carrier_dmg > 10.0 && carrier_dmg < 75.0,
            "Co-op Seat 2 Carrier detonation must deal fair player splash (~42 * diff), NOT 110.0! got {carrier_dmg}"
        );

        // 3. Disarmed Flood Combat round-trips cleanly over WireFirefight without turning into Shotgun (`7`)!
        w.ai[fi].flood_disarmed = true;
        w.ai[fi].weapon_kind = 255;
        w.firefight.player_scores[1] = 200;
        let wf = w.snapshot_wire_firefight();
        let mut guest = World::new([0.0; 3], 0.0);
        guest.init_c10_firefight_coop(3, None);
        guest.player_index = 1;
        guest.firefight.player_scores[1] = 0;
        guest.bipeds[1].active = true;
        guest.bipeds[1].health = 75.0;
        guest.bipeds[1].pos = [FF_C10_X_MIN + 0.1, FF_C10_PLAYER_SPAWN[1], FF_C10_PLAYER_SPAWN[2]];
        guest.apply_wire_firefight(&wf, false);
        assert!(guest.ai[fi].flood_disarmed, "Disarmed Flood Combat must stay disarmed on co-op guest!");
        assert_eq!(guest.ai[fi].weapon_kind, 255, "Disarmed Flood Combat must NEVER become Shotgun (7) on guest!");
        assert_eq!(guest.firefight.popups[0].kind, FF_POPUP_FLOOD_COMBAT, "Flood guest kill popup must say COMBAT, not GRUNT!");
        assert!(guest.firefight.boundary_warn_ticks > 0, "Co-op guest near containment edge must see boundary warning!");

        // 4. Departing Covenant Spirit Dropship (phase 3) must NOT vanish mid-air while `alive > 0` & timer < 165!
        let mut wc = World::new([0.0; 3], 0.0);
        wc.init_a30_firefight(Difficulty::Normal, None);
        wc.firefight.intermission_ticks = 0;
        wc.firefight.wave_total = 12;
        wc.firefight.wave_spawned = 4;
        wc.launch_firefight_dropship_squad(2, Some(0), false);
        let spirit_idx = wc.firefight.dropship_idx as usize;
        wc.release_all_firefight_riders(Some(spirit_idx));
        wc.firefight.dropship_phase = 3;
        wc.firefight.dropship_timer = 40;
        wc.step_firefight(col);
        assert_eq!(
            wc.firefight.dropship_phase, 3,
            "Departing Spirit Dropship must finish flying out instead of vanishing mid-air over the LZ!"
        );

        // 5. Co-op straggler hunter targets living Seat 2 when Seat 0 is dead!
        w.bipeds[0].health = 0.0;
        w.bipeds[1].health = 0.0;
        w.bipeds[2].health = 75.0;
        w.ai[fi].seen_target = false;
        w.ai[fi].target_idx = -1;
        w.tick_count = (fi as u32) & 63;
        w.step_firefight(col);
        assert_eq!(w.ai[fi].target_idx, 2, "Co-op straggler hunter must target living Seat 2 when Seat 0 is dead!");
    }
}
