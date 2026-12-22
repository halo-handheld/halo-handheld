//! Authoritative Wave 3 Objective Modes: Capture the Flag (CTF) & King of the Hill (KotH).
//! Uses 100% retail Xbox Halo CE `scnr.netgame_flags` flag bases (`type=0`) and hill zones
//! (`type=8`) across all 6 multiplayer maps (`Blood Gulch`, `Battle Creek`, `Hang 'Em High`,
//! `Chill Out`, `Wizard`, `Damnation`), with authentic Halo CE Jeff Steitzer announcer audio.

use crate::collision::{self, CollisionWorld};
use crate::{sqrtf_approx, World, MAX_BIPEDS};
use halo_net::play::objective::{
    ObjectiveState, WireFlag, FLAG_AT_BASE, FLAG_CARRIED, FLAG_DROPPED, HILL_CONTESTED,
    HILL_NEUTRAL,
};
use halo_net::play::MAX_PLAYERS;
use pack_format::campaign::{
    MpMode, BATTLE_CREEK_MISSION_ID, BLOOD_GULCH_MISSION_ID, CHILL_OUT_MISSION_ID,
    DAMNATION_MISSION_ID, HANG_EM_HIGH_MISSION_ID, WIZARD_MISSION_ID,
};
use pack_format::SoundId;

/// 30 seconds (`900` ticks @ 30 Hz) before a dropped CTF flag auto-returns to base.
pub const CTF_DROP_RESET_TICKS: u16 = 900;
/// 60 seconds (`1800` ticks @ 30 Hz) before the active King of the Hill zone rotates.
pub const KOTH_HILL_MOVE_TICKS: u16 = 1800;

/// Objective HUD banner event IDs (`0` = none).
pub const OBJ_BANNER_NONE: u8 = 0;
pub const OBJ_BANNER_RED_TAKEN: u8 = 1;
pub const OBJ_BANNER_BLUE_TAKEN: u8 = 2;
pub const OBJ_BANNER_RED_DROPPED: u8 = 3;
pub const OBJ_BANNER_BLUE_DROPPED: u8 = 4;
pub const OBJ_BANNER_RED_RETURNED: u8 = 5;
pub const OBJ_BANNER_BLUE_RETURNED: u8 = 6;
pub const OBJ_BANNER_RED_SCORED: u8 = 7;
pub const OBJ_BANNER_BLUE_SCORED: u8 = 8;
pub const OBJ_BANNER_HILL_CONTROLLED: u8 = 9;
pub const OBJ_BANNER_HILL_CONTESTED: u8 = 10;
pub const OBJ_BANNER_HILL_MOVED: u8 = 11;

pub const fn objective_banner_text(id: u8) -> &'static str {
    match id {
        OBJ_BANNER_RED_TAKEN => "RED TEAM HAS THE FLAG!",
        OBJ_BANNER_BLUE_TAKEN => "BLUE TEAM HAS THE FLAG!",
        OBJ_BANNER_RED_DROPPED => "RED FLAG DROPPED",
        OBJ_BANNER_BLUE_DROPPED => "BLUE FLAG DROPPED",
        OBJ_BANNER_RED_RETURNED => "RED FLAG RETURNED",
        OBJ_BANNER_BLUE_RETURNED => "BLUE FLAG RETURNED",
        OBJ_BANNER_RED_SCORED => "RED TEAM SCORED!",
        OBJ_BANNER_BLUE_SCORED => "BLUE TEAM SCORED!",
        OBJ_BANNER_HILL_CONTROLLED => "HILL CONTROLLED",
        OBJ_BANNER_HILL_CONTESTED => "HILL CONTESTED!",
        OBJ_BANNER_HILL_MOVED => "HILL MOVED!",
        _ => "",
    }
}

/// Exact retail Xbox `scnr.netgame_flags` (`type=0`) CTF Red (`[0]`) & Blue (`[1]`) flag bases.
pub const fn ctf_flag_bases(mission_id: u8) -> [[f32; 3]; 2] {
    match mission_id {
        BLOOD_GULCH_MISSION_ID => [[95.69, -159.45, -0.10], [40.24, -79.12, -0.10]],
        BATTLE_CREEK_MISSION_ID => [[29.06, 13.73, -0.10], [-0.86, 13.76, -0.01]],
        HANG_EM_HIGH_MISSION_ID => [[13.05, 9.03, -3.36], [32.66, -16.50, -1.70]],
        CHILL_OUT_MISSION_ID => [[7.49, -4.49, 2.50], [-7.51, 9.75, 0.10]],
        WIZARD_MISSION_ID => [[-9.25, 9.33, -2.60], [9.18, -9.18, -2.60]],
        DAMNATION_MISSION_ID => [[9.69, -13.34, 6.80], [-12.18, 14.98, -0.20]],
        _ => [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
    }
}

/// Exact retail Xbox `scnr.netgame_flags` (`type=8`) King of the Hill zones `(center, radius_wu)`.
pub const fn koth_hills(mission_id: u8) -> &'static [([f32; 3], f32)] {
    const BG: [([f32; 3], f32); 6] = [
        ([67.35, -119.58, 0.27], 3.10),  // Center Canyon
        ([70.23, -88.00, 5.65], 2.50),   // Blue Ridge Cave
        ([62.07, -179.39, 4.53], 2.50),  // Red Ridge
        ([95.50, -159.32, 1.70], 2.90),  // Red Base Roof
        ([40.10, -79.26, 1.70], 2.90),   // Blue Base Roof
        ([60.71, -150.87, 6.26], 2.40),  // South Cliff Overlook
    ];
    const BC: [([f32; 3], f32); 6] = [
        ([14.07, 14.06, -0.46], 3.24),   // Center Creek Bridge
        ([19.79, 13.73, -0.22], 2.40),   // Red Front Courtyard
        ([7.45, 13.82, -0.22], 2.40),    // Blue Front Courtyard
        ([18.34, 8.73, -0.21], 2.91),    // South Rock Arch
        ([33.11, 13.96, -0.22], 3.10),   // Rear Red Canyon
        ([-4.94, 13.78, -0.22], 2.75),   // Rear Blue Canyon
    ];
    const HH: [([f32; 3], f32); 6] = [
        ([20.99, -3.66, -4.29], 3.27),   // Center Tombstone Overlook
        ([29.97, -20.15, -3.91], 3.28),  // Blue Trench Terrace
        ([33.02, -3.30, -3.91], 3.80),   // East Catwalk
        ([31.02, -15.76, -1.87], 2.40),  // Blue High Base
        ([15.96, -7.24, -3.47], 2.30),   // West Tombstone
        ([15.02, 9.55, -3.36], 2.30),    // Red Base Balcony
    ];
    const CO: [([f32; 3], f32); 4] = [
        ([7.40, -1.47, 2.38], 2.40),     // Pink Room Balcony
        ([0.22, 10.24, 0.75], 3.40),     // North Rocket Deck
        ([-6.57, 6.91, 0.00], 3.80),     // Shotgun Hall
        ([10.61, 2.64, 3.54], 2.20),     // Top Sniper Perch
    ];
    const WZ: [([f32; 3], f32); 5] = [
        ([-0.02, 0.01, -2.30], 2.75),    // Center Platform
        ([8.66, -8.68, -2.75], 3.30),    // SE Corner Balcony
        ([8.67, 8.67, -2.75], 3.30),     // NE Corner Balcony
        ([-8.67, -8.66, -2.75], 3.30),   // SW Corner Balcony
        ([-8.67, 8.67, -2.75], 3.30),    // NW Corner Balcony
    ];
    const DM: [([f32; 3], f32); 6] = [
        ([1.54, 1.49, -0.02], 3.50),     // Lower Center Basin
        ([-9.83, 1.51, -0.20], 3.60),    // Hydro Basin West
        ([-0.26, 11.83, 1.20], 2.30),    // Blue Lower Room
        ([2.55, -8.20, 6.70], 2.30),     // Top Base Overlook
        ([7.80, -9.69, 4.50], 2.30),     // Upper Ramp Ledge
        ([-5.91, 9.48, 3.40], 3.60),     // Upper Blue Bridge
    ];
    match mission_id {
        BLOOD_GULCH_MISSION_ID => &BG,
        BATTLE_CREEK_MISSION_ID => &BC,
        HANG_EM_HIGH_MISSION_ID => &HH,
        CHILL_OUT_MISSION_ID => &CO,
        WIZARD_MISSION_ID => &WZ,
        DAMNATION_MISSION_ID => &DM,
        _ => &BG,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimFlag {
    /// `FLAG_AT_BASE` (0), `FLAG_CARRIED` (1), or `FLAG_DROPPED` (2).
    pub state: u8,
    /// Biped index carrying this flag (`u8::MAX` when not carried).
    pub carrier: u8,
    /// Remaining ticks until auto-return when `FLAG_DROPPED`.
    pub reset_ticks: u16,
    /// Live world position of this flag (base, carrier, or dropped ground spot).
    pub pos: [f32; 3],
    /// Home base position (exact retail `scnr.netgame_flags` `type=0`).
    pub base_pos: [f32; 3],
    /// Brief pickup grace cooldown (ticks) after manual drop so carrier doesn't re-grab on same tick.
    pub drop_grace_ticks: u8,
    pub last_dropper: u8,
}

impl SimFlag {
    pub const EMPTY: Self = Self {
        state: FLAG_AT_BASE,
        carrier: u8::MAX,
        reset_ticks: 0,
        pos: [0.0; 3],
        base_pos: [0.0; 3],
        drop_grace_ticks: 0,
        last_dropper: u8::MAX,
    };

    pub fn at_base(base: [f32; 3]) -> Self {
        Self {
            state: FLAG_AT_BASE,
            carrier: u8::MAX,
            reset_ticks: 0,
            pos: base,
            base_pos: base,
            drop_grace_ticks: 0,
            last_dropper: u8::MAX,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MpObjectiveState {
    /// CTF Red (`[0]`) and Blue (`[1]`) flags.
    pub flags: [SimFlag; 2],
    /// CTF team capture counts (`[red, blue]`).
    pub ctf_scores: [u16; 2],
    /// KotH active hill index into `koth_hills(mission_id)`.
    pub hill_index: u8,
    /// KotH ticks remaining until the hill moves (`KOTH_HILL_MOVE_TICKS` -> 0).
    pub hill_move_ticks: u16,
    /// KotH live status: `HILL_NEUTRAL` (-1), `HILL_CONTESTED` (-2), or controlling biped index `0..MAX_BIPEDS`.
    pub hill_owner: i8,
    /// KotH sub-second accumulator (0..30 ticks) per biped.
    pub hill_sub_ticks: [u8; MAX_BIPEDS],
    /// KotH accumulated control seconds per biped.
    pub hill_seconds: [u16; MAX_BIPEDS],
    /// Brief HUD objective banner ID (`OBJ_BANNER_*`) + countdown ticks.
    pub banner: u8,
    pub banner_ticks: u16,
}

impl MpObjectiveState {
    pub const EMPTY: Self = Self {
        flags: [SimFlag::EMPTY; 2],
        ctf_scores: [0; 2],
        hill_index: 0,
        hill_move_ticks: KOTH_HILL_MOVE_TICKS,
        hill_owner: HILL_NEUTRAL,
        hill_sub_ticks: [0; MAX_BIPEDS],
        hill_seconds: [0; MAX_BIPEDS],
        banner: OBJ_BANNER_NONE,
        banner_ticks: 0,
    };

    pub fn reset_for_map(&mut self, mission_id: u8) {
        let bases = ctf_flag_bases(mission_id);
        *self = Self::EMPTY;
        self.flags[0] = SimFlag::at_base(bases[0]);
        self.flags[1] = SimFlag::at_base(bases[1]);
    }

    pub fn set_banner(&mut self, id: u8) {
        self.banner = id;
        self.banner_ticks = 90;
    }

    /// Returns `Some(flag_team)` (`0` = Red flag, `1` = Blue flag) if `biped_idx` is carrying a flag.
    pub fn is_carrying_flag(&self, biped_idx: usize) -> Option<u8> {
        for ft in 0..2 {
            if self.flags[ft].state == FLAG_CARRIED && self.flags[ft].carrier as usize == biped_idx {
                return Some(ft as u8);
            }
        }
        None
    }

    /// Active King of the Hill `(center, radius_wu)` for `mission_id`.
    pub fn active_hill(&self, mission_id: u8) -> ([f32; 3], f32) {
        let hills = koth_hills(mission_id);
        let idx = (self.hill_index as usize) % hills.len().max(1);
        hills[idx]
    }

    /// Encode current objective state into compact `halo-net` wire representation (`<= 20 B`).
    pub fn to_wire(&self, mode: MpMode, player_count: usize) -> ObjectiveState {
        match mode {
            MpMode::CaptureTheFlag => {
                let mut wf = [WireFlag::default(); 2];
                for ft in 0..2 {
                    let f = self.flags[ft];
                    wf[ft] = WireFlag {
                        state: f.state,
                        carrier_or_reset: match f.state {
                            FLAG_CARRIED => f.carrier.min((MAX_PLAYERS - 1) as u8),
                            FLAG_DROPPED => ((f.reset_ticks + 29) / 30).min(60) as u8,
                            _ => 0,
                        },
                        pos: f.pos,
                    };
                }
                ObjectiveState::Ctf {
                    scores: [
                        self.ctf_scores[0].min(255) as u8,
                        self.ctf_scores[1].min(255) as u8,
                    ],
                    flags: wf,
                }
            }
            MpMode::KingOfTheHill => {
                let mut scores = [0u8; MAX_PLAYERS];
                let n = player_count.min(MAX_PLAYERS);
                for i in 0..n {
                    scores[i] = self.hill_seconds[i].min(255) as u8;
                }
                let owner = if self.hill_owner >= 0 && (self.hill_owner as usize) < MAX_PLAYERS {
                    self.hill_owner
                } else if self.hill_owner == HILL_CONTESTED {
                    HILL_CONTESTED
                } else {
                    HILL_NEUTRAL
                };
                ObjectiveState::Koth {
                    hill_index: self.hill_index,
                    move_secs: ((self.hill_move_ticks + 29) / 30).min(120) as u8,
                    owner,
                    scores,
                }
            }
            _ => ObjectiveState::None,
        }
    }
}

impl World {
    pub fn init_mp_objective(&mut self) {
        self.mp_objective.reset_for_map(self.script_vm.mission_id);
        if self.mp_config.mode.is_objective() {
            self.mp_scores = [0; 2];
        }
    }

    /// Manually or automatically drop any CTF flag currently carried by `biped_idx` (Halo CE flag juggling / death / driving).
    pub fn drop_carried_flag(&mut self, biped_idx: usize, col: Option<CollisionWorld<'_>>) -> bool {
        if self.mp_config.mode != MpMode::CaptureTheFlag || biped_idx >= MAX_BIPEDS {
            return false;
        }
        let Some(ft) = self.mp_objective.is_carrying_flag(biped_idx) else {
            return false;
        };
        self.bipeds[biped_idx].melee_hit_delay = 0;
        let fti = ft as usize;
        let mut p = self.bipeds[biped_idx].pos;
        if let Some(c) = col {
            if let Some(hit) = collision::raycast_world([p[0], p[1], p[2] + 0.85], [0.0, 0.0, -1.0], 24.0, c) {
                if hit.normal[2] >= 0.45 {
                    p[2] = hit.point[2] + 0.04;
                }
            }
        }
        // If carrier died falling out of bounds / kill-void, immediately return the flag to its stand.
        if p[2] < -12.0 {
            let base = self.mp_objective.flags[fti].base_pos;
            self.mp_objective.flags[fti] = SimFlag::at_base(base);
            if biped_idx == self.player_index {
                let cur_w = self.bipeds[biped_idx].weapons[(self.bipeds[biped_idx].active_weapon as usize).min(1)].kind;
                self.fp_weapon.on_flag_drop(cur_w);
            }
            self.mp_objective.set_banner(if fti == 0 {
                OBJ_BANNER_RED_RETURNED
            } else {
                OBJ_BANNER_BLUE_RETURNED
            });
            self.queue_announcer(if fti == 0 {
                SoundId::AnnFlagReturnedRed
            } else {
                SoundId::AnnFlagReturnedBlue
            });
            return true;
        }
        let alive_now = self.bipeds[biped_idx].active && self.bipeds[biped_idx].health > 0.0;
        if biped_idx == self.player_index {
            let cur_w = self.bipeds[biped_idx].weapons[(self.bipeds[biped_idx].active_weapon as usize).min(1)].kind;
            self.fp_weapon.on_flag_drop(cur_w);
        }
        let f = &mut self.mp_objective.flags[fti];
        f.state = FLAG_DROPPED;
        f.carrier = u8::MAX;
        f.reset_ticks = CTF_DROP_RESET_TICKS;
        f.pos = p;
        // ~0.73s grace only on manual alive drop/juggle; dead drop has zero grace delay.
        f.drop_grace_ticks = if alive_now { 22 } else { 0 };
        f.last_dropper = biped_idx as u8;
        self.mp_objective.set_banner(if fti == 0 {
            OBJ_BANNER_RED_DROPPED
        } else {
            OBJ_BANNER_BLUE_DROPPED
        });
        self.audio_queue.push_2d(SoundId::AnnFlagDropped, 0.88);
        true
    }

    /// Apply server-authoritative `ObjectiveState` on a network client and trigger local Halo CE announcer audio on transitions.
    pub fn apply_wire_objective(&mut self, first: bool, wire: ObjectiveState) {
        let mode = self.mp_config.mode;
        let limit = self.mp_config.score_limit;
        match wire {
            ObjectiveState::Ctf { scores, flags } if mode == MpMode::CaptureTheFlag => {
                let prev_scores = self.mp_objective.ctf_scores;
                let prev_states = [self.mp_objective.flags[0].state, self.mp_objective.flags[1].state];
                let local_carried_before = self.mp_objective.is_carrying_flag(self.player_index).is_some();
                let bases = ctf_flag_bases(self.script_vm.mission_id);
                self.mp_objective.ctf_scores = [scores[0] as u16, scores[1] as u16];
                self.mp_scores = self.mp_objective.ctf_scores;
                for ft in 0..2 {
                    let wf = flags[ft];
                    let f = &mut self.mp_objective.flags[ft];
                    f.base_pos = bases[ft];
                    f.state = wf.state;
                    f.pos = wf.pos;
                    match wf.state {
                        FLAG_CARRIED => {
                            f.carrier = wf.carrier_or_reset;
                            f.reset_ticks = 0;
                        }
                        FLAG_DROPPED => {
                            f.carrier = u8::MAX;
                            f.reset_ticks = (wf.carrier_or_reset as u16) * 30;
                        }
                        _ => {
                            f.carrier = u8::MAX;
                            f.reset_ticks = 0;
                            f.pos = bases[ft];
                        }
                    }
                }
                if !first {
                    if self.mp_objective.ctf_scores[0] > prev_scores[0] {
                        self.mp_objective.set_banner(OBJ_BANNER_RED_SCORED);
                        self.queue_announcer(SoundId::AnnRedScore);
                    } else if self.mp_objective.ctf_scores[1] > prev_scores[1] {
                        self.mp_objective.set_banner(OBJ_BANNER_BLUE_SCORED);
                        self.queue_announcer(SoundId::AnnBlueScore);
                    } else {
                        for ft in 0..2 {
                            let cur = flags[ft].state;
                            if cur == prev_states[ft] {
                                continue;
                            }
                            match cur {
                                FLAG_CARRIED => {
                                    // Red flag (0) is carried by Blue team; Blue flag (1) is carried by Red team!
                                    if ft == 0 {
                                        self.mp_objective.set_banner(OBJ_BANNER_BLUE_TAKEN);
                                        self.queue_announcer(SoundId::AnnFlagTakenBlue);
                                    } else {
                                        self.mp_objective.set_banner(OBJ_BANNER_RED_TAKEN);
                                        self.queue_announcer(SoundId::AnnFlagTakenRed);
                                    }
                                    if !local_carried_before && flags[ft].carrier_or_reset as usize == self.player_index {
                                        self.fp_weapon.on_flag_pickup();
                                        self.audio_queue.push_2d(SoundId::FlagReady, 0.88);
                                    }
                                }
                                FLAG_DROPPED => {
                                    self.mp_objective.set_banner(if ft == 0 {
                                        OBJ_BANNER_RED_DROPPED
                                    } else {
                                        OBJ_BANNER_BLUE_DROPPED
                                    });
                                    self.audio_queue.push_2d(SoundId::AnnFlagDropped, 0.88);
                                }
                                FLAG_AT_BASE if prev_states[ft] != FLAG_AT_BASE => {
                                    if ft == 0 {
                                        self.mp_objective.set_banner(OBJ_BANNER_RED_RETURNED);
                                        self.queue_announcer(SoundId::AnnFlagReturnedRed);
                                    } else {
                                        self.mp_objective.set_banner(OBJ_BANNER_BLUE_RETURNED);
                                        self.queue_announcer(SoundId::AnnFlagReturnedBlue);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                if self.mp_winner < 0 {
                    if local_carried_before && self.mp_objective.is_carrying_flag(self.player_index).is_none() {
                        let pi = self.player_index;
                        let cur_w = self.bipeds[pi].weapons[(self.bipeds[pi].active_weapon as usize).min(1)].kind;
                        if self.bipeds[pi].health > 0.0 {
                            self.fp_weapon.on_flag_drop(cur_w);
                        } else {
                            self.fp_weapon.carrying_flag = false;
                        }
                    }
                    if self.mp_objective.ctf_scores[0] >= limit {
                        self.mp_winner = 0;
                    } else if self.mp_objective.ctf_scores[1] >= limit {
                        self.mp_winner = 1;
                    }
                }
            }
            ObjectiveState::Koth { hill_index, move_secs, owner, scores }
                if mode == MpMode::KingOfTheHill =>
            {
                let prev_hill = self.mp_objective.hill_index;
                let prev_owner = self.mp_objective.hill_owner;
                self.mp_objective.hill_index = hill_index;
                self.mp_objective.hill_move_ticks = (move_secs as u16) * 30;
                self.mp_objective.hill_owner = owner;
                for i in 0..MAX_PLAYERS {
                    self.mp_objective.hill_seconds[i] = scores[i] as u16;
                }
                if !first {
                    if hill_index != prev_hill {
                        self.mp_objective.set_banner(OBJ_BANNER_HILL_MOVED);
                        self.audio_queue.push_2d(SoundId::AnnHillMoved, 0.90);
                    } else if owner != prev_owner {
                        if owner == HILL_CONTESTED {
                            self.mp_objective.set_banner(OBJ_BANNER_HILL_CONTESTED);
                            self.queue_announcer(SoundId::AnnHillContested);
                        } else if owner >= 0 && owner as usize == self.player_index {
                            self.mp_objective.set_banner(OBJ_BANNER_HILL_CONTROLLED);
                            self.queue_announcer(SoundId::AnnHillControlled);
                        }
                    }
                }
                if self.mp_winner < 0 {
                    for i in 0..MAX_PLAYERS {
                        if self.mp_objective.hill_seconds[i] >= limit {
                            self.mp_winner = i as i8;
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Authoritative 30 Hz step for Capture the Flag and King of the Hill.
    /// Runs identically in Local Practice (up to `MAX_BIPEDS`) and Online `Duel` (`2..=6` seats).
    pub fn step_mp_objective(
        &mut self,
        participant_count: usize,
        active_mask: u64,
        col: Option<CollisionWorld<'_>>,
    ) {
        self.mp_objective.banner_ticks = self.mp_objective.banner_ticks.saturating_sub(1);
        if self.mp_objective.banner_ticks == 0 {
            self.mp_objective.banner = OBJ_BANNER_NONE;
        }
        if self.mp_winner >= 0 {
            return;
        }
        let n = participant_count.min(MAX_BIPEDS);
        match self.mp_config.mode {
            MpMode::CaptureTheFlag => self.step_ctf(n, active_mask, col),
            MpMode::KingOfTheHill => self.step_koth(n, active_mask),
            _ => {}
        }
    }

    fn step_ctf(&mut self, n: usize, active_mask: u64, col: Option<CollisionWorld<'_>>) {
        // 1. Update carried flags & drop if carrier died, left, or entered Driver/Gunner vehicle seat.
        for ft in 0..2 {
            let f = self.mp_objective.flags[ft];
            if f.drop_grace_ticks > 0 {
                self.mp_objective.flags[ft].drop_grace_ticks -= 1;
            }
            if f.state == FLAG_CARRIED {
                let ci = f.carrier as usize;
                let alive = ci < n
                    && (active_mask & (1u64 << ci)) != 0
                    && self.bipeds[ci].active
                    && self.bipeds[ci].health > 0.0;
                let driving_or_gunning = !self.seat_allows_handheld_weapons(ci);
                if !alive || driving_or_gunning {
                    self.drop_carried_flag(ci, col);
                } else {
                    self.mp_objective.flags[ft].pos = self.bipeds[ci].pos;
                }
            } else if f.state == FLAG_DROPPED {
                if f.reset_ticks <= 1 {
                    let base = f.base_pos;
                    self.mp_objective.flags[ft] = SimFlag::at_base(base);
                    self.mp_objective.set_banner(if ft == 0 {
                        OBJ_BANNER_RED_RETURNED
                    } else {
                        OBJ_BANNER_BLUE_RETURNED
                    });
                    self.queue_announcer(if ft == 0 {
                        SoundId::AnnFlagReturnedRed
                    } else {
                        SoundId::AnnFlagReturnedBlue
                    });
                } else {
                    self.mp_objective.flags[ft].reset_ticks -= 1;
                }
            }
        }

        // 2. Check flag pickups, friendly touch-returns, and base captures!
        for bi in 0..n {
            if (active_mask & (1u64 << bi)) == 0 {
                continue;
            }
            let b = &self.bipeds[bi];
            if !b.active || b.health <= 0.0 {
                continue;
            }
            let team = (b.team as usize).min(1);
            let enemy_ft = 1 - team;
            let pos = b.pos;
            let in_driver_gunner = !self.seat_allows_handheld_weapons(bi);

            // 2a. Touch own DROPPED flag on foot -> instant return to base (standard Halo CE CTF)!
            if self.mp_objective.flags[team].state == FLAG_DROPPED && self.biped_vehicle(bi).is_none() {
                let fp = self.mp_objective.flags[team].pos;
                let (dx, dy) = (pos[0] - fp[0], pos[1] - fp[1]);
                let dxy = sqrtf_approx(dx * dx + dy * dy);
                if dxy < 1.55 && (pos[2] - fp[2]).abs() < 1.65 {
                    let base = self.mp_objective.flags[team].base_pos;
                    self.mp_objective.flags[team] = SimFlag::at_base(base);
                    self.mp_objective.set_banner(if team == 0 {
                        OBJ_BANNER_RED_RETURNED
                    } else {
                        OBJ_BANNER_BLUE_RETURNED
                    });
                    self.queue_announcer(if team == 0 {
                        SoundId::AnnFlagReturnedRed
                    } else {
                        SoundId::AnnFlagReturnedBlue
                    });
                }
            }

            // 2b. Touch enemy AT_BASE or DROPPED flag (not driving/gunning, not in drop grace) -> pick up!
            let ef = self.mp_objective.flags[enemy_ft];
            if !in_driver_gunner
                && (ef.state == FLAG_AT_BASE || ef.state == FLAG_DROPPED)
                && !(ef.drop_grace_ticks > 0 && ef.last_dropper as usize == bi)
            {
                let (dx, dy) = (pos[0] - ef.pos[0], pos[1] - ef.pos[1]);
                let dxy = sqrtf_approx(dx * dx + dy * dy);
                if dxy < 1.40 && (pos[2] - ef.pos[2]).abs() < 1.60 {
                    let f = &mut self.mp_objective.flags[enemy_ft];
                    f.state = FLAG_CARRIED;
                    f.carrier = bi as u8;
                    f.reset_ticks = 0;
                    f.pos = pos;
                    f.drop_grace_ticks = 0;
                    if bi == self.player_index {
                        self.fp_weapon.on_flag_pickup();
                        self.audio_queue.push_2d(SoundId::FlagReady, 0.88);
                    } else {
                        self.audio_queue.push_3d(SoundId::FlagReady, pos, 0.72);
                    }
                    self.mp_objective.set_banner(if team == 0 {
                        OBJ_BANNER_RED_TAKEN
                    } else {
                        OBJ_BANNER_BLUE_TAKEN
                    });
                    self.queue_announcer(if team == 0 {
                        SoundId::AnnFlagTakenRed
                    } else {
                        SoundId::AnnFlagTakenBlue
                    });
                }
            }

            // 2c. Carrying enemy flag at OWN base while own flag is AT_BASE -> CAPTURE!
            if self.mp_objective.flags[enemy_ft].state == FLAG_CARRIED
                && self.mp_objective.flags[enemy_ft].carrier as usize == bi
                && self.mp_objective.flags[team].state == FLAG_AT_BASE
            {
                let home = self.mp_objective.flags[team].base_pos;
                let (dx, dy) = (pos[0] - home[0], pos[1] - home[1]);
                let dxy = sqrtf_approx(dx * dx + dy * dy);
                if dxy < 1.85 && (pos[2] - home[2]).abs() < 1.80 {
                    let enemy_base = self.mp_objective.flags[enemy_ft].base_pos;
                    self.mp_objective.flags[enemy_ft] = SimFlag::at_base(enemy_base);
                    self.bipeds[bi].melee_hit_delay = 0;
                    if bi == self.player_index {
                        let cur_w = self.bipeds[bi].weapons[(self.bipeds[bi].active_weapon as usize).min(1)].kind;
                        self.fp_weapon.on_flag_drop(cur_w);
                    }
                    self.mp_objective.ctf_scores[team] =
                        self.mp_objective.ctf_scores[team].saturating_add(1);
                    self.mp_scores = self.mp_objective.ctf_scores;
                    self.mp_objective.set_banner(if team == 0 {
                        OBJ_BANNER_RED_SCORED
                    } else {
                        OBJ_BANNER_BLUE_SCORED
                    });
                    self.queue_announcer(if team == 0 {
                        SoundId::AnnRedScore
                    } else {
                        SoundId::AnnBlueScore
                    });
                    if self.mp_objective.ctf_scores[team] >= self.mp_config.score_limit {
                        self.mp_winner = team as i8;
                        self.mp_round_end_ticks = crate::MP_ROUND_END_HOLD_TICKS;
                        self.queue_announcer(SoundId::AnnGameOver);
                        return;
                    }
                }
            }
        }
    }

    fn step_koth(&mut self, n: usize, active_mask: u64) {
        let hills = koth_hills(self.script_vm.mission_id);
        let hlen = hills.len().max(1);
        if self.mp_objective.hill_move_ticks <= 1 {
            self.mp_objective.hill_index = ((self.mp_objective.hill_index as usize + 1) % hlen) as u8;
            self.mp_objective.hill_move_ticks = KOTH_HILL_MOVE_TICKS;
            self.mp_objective.hill_owner = HILL_NEUTRAL;
            self.mp_objective.set_banner(OBJ_BANNER_HILL_MOVED);
            self.audio_queue.push_2d(SoundId::AnnHillMoved, 0.92);
        } else {
            self.mp_objective.hill_move_ticks -= 1;
        }
        let (center, rad) = self.mp_objective.active_hill(self.script_vm.mission_id);
        let rad_sq = rad * rad;
        let mut inside_cnt = 0usize;
        let mut sole_holder: usize = 0;
        for bi in 0..n {
            if (active_mask & (1u64 << bi)) == 0 {
                continue;
            }
            let b = &self.bipeds[bi];
            if !b.active || b.health <= 0.0 {
                continue;
            }
            let dx = b.pos[0] - center[0];
            let dy = b.pos[1] - center[1];
            let dz = (b.pos[2] - center[2]).abs();
            if dx * dx + dy * dy <= rad_sq && dz <= 2.2 {
                inside_cnt += 1;
                sole_holder = bi;
            }
        }
        let prev_owner = self.mp_objective.hill_owner;
        if inside_cnt == 0 {
            self.mp_objective.hill_owner = HILL_NEUTRAL;
        } else if inside_cnt > 1 {
            self.mp_objective.hill_owner = HILL_CONTESTED;
            if prev_owner != HILL_CONTESTED {
                self.mp_objective.set_banner(OBJ_BANNER_HILL_CONTESTED);
                self.queue_announcer(SoundId::AnnHillContested);
            }
        } else {
            let new_owner = sole_holder as i8;
            self.mp_objective.hill_owner = new_owner;
            if prev_owner != new_owner && sole_holder == self.player_index {
                self.mp_objective.set_banner(OBJ_BANNER_HILL_CONTROLLED);
                self.queue_announcer(SoundId::AnnHillControlled);
            }
            self.mp_objective.hill_sub_ticks[sole_holder] =
                self.mp_objective.hill_sub_ticks[sole_holder].saturating_add(1);
            if self.mp_objective.hill_sub_ticks[sole_holder] >= 30 {
                self.mp_objective.hill_sub_ticks[sole_holder] = 0;
                self.mp_objective.hill_seconds[sole_holder] =
                    self.mp_objective.hill_seconds[sole_holder].saturating_add(1);
                if self.mp_objective.hill_seconds[sole_holder] >= self.mp_config.score_limit {
                    self.mp_winner = sole_holder as i8;
                    self.mp_round_end_ticks = crate::MP_ROUND_END_HOLD_TICKS;
                    self.queue_announcer(SoundId::AnnGameOver);
                }
            }
        }
    }

    /// Objective navigation waypoint for AI bots in CTF & King of the Hill (`None` in Slayer).
    pub fn mp_objective_bot_goal(&self, biped_idx: usize) -> Option<[f32; 3]> {
        match self.mp_config.mode {
            MpMode::CaptureTheFlag => {
                let team = (self.bipeds[biped_idx].team as usize).min(1);
                let enemy_ft = 1 - team;
                // 1. If carrying enemy flag -> sprint home to own base!
                if self.mp_objective.is_carrying_flag(biped_idx) == Some(enemy_ft as u8) {
                    return Some(self.mp_objective.flags[team].base_pos);
                }
                // 2. If own flag is dropped or carried -> defenders chase own flag!
                if self.mp_objective.flags[team].state != FLAG_AT_BASE && (biped_idx & 1) == 0 {
                    return Some(self.mp_objective.flags[team].pos);
                }
                // 3. Otherwise attack the enemy flag!
                Some(self.mp_objective.flags[enemy_ft].pos)
            }
            MpMode::KingOfTheHill => Some(self.mp_objective.active_hill(self.script_vm.mission_id).0),
            _ => None,
        }
    }
}
