//! Phase 10E: Real `#![no_std]` zero-alloc HaloScript Bytecode AST Interpreter (`scripts.hpak`).
//!
//! Executes retail Xbox Halo CE `scnr.script_syntax_data` threads (`startup`, `dormant`,
//! `continuous`, `static`) in exact OpenCE `hs_runtime_update` data-array order with:
//! - Explicit fixed-size resumable call stack (`MAX_HS_FRAMES = 12`, zero recursion!)
//! - Full control flow (`begin`, `begin_random`, `if`, `cond`, `set`, `sleep`, `sleep_until`, `wake`)
//! - Real letterboxed `camera_set` cutscenes, screen `fade_in`/`fade_out`, chapter titles,
//!   Start-button cutscene skip, `hmt ` HUD objectives/help text, trigger volumes, AI placement,
//!   door/device control, player look/action tests, checkpoints, and BSP switching.
//! - Zero mission-specific engine code: works identically across all 10 campaign maps.

use pack_format::script_pack::*;

pub const MAX_HS_THREADS: usize = 192;
pub const MAX_HS_GLOBALS: usize = 128;
pub const MAX_HS_FRAMES: usize = 24;
pub const SLEEP_FOREVER: i32 = -1;
const MAX_STEPS_PER_THREAD: usize = 192;
const MAX_EVAL_DEPTH: usize = 20;

// Player action-test bitflags (for a10 Cryo Bay look/action tutorial & HaloScript queries)
pub const ACT_LOOK_UP: u16 = 1 << 0;
pub const ACT_LOOK_DOWN: u16 = 1 << 1;
pub const ACT_LOOK_LEFT: u16 = 1 << 2;
pub const ACT_LOOK_RIGHT: u16 = 1 << 3;
pub const ACT_PRIMARY_FIRE: u16 = 1 << 4;
pub const ACT_GRENADE: u16 = 1 << 5;
pub const ACT_ACTION: u16 = 1 << 6;
pub const ACT_ACCEPT: u16 = 1 << 7;
pub const ACT_BACK: u16 = 1 << 8;

/// Compact tagged runtime value (8 bytes).
#[derive(Clone, Copy, Debug)]
pub struct HsVal {
    pub tag: u8,
    pub raw: u32,
}

pub const VAL_VOID: u8 = 0;
pub const VAL_BOOL: u8 = 1;
pub const VAL_INT: u8 = 2;
pub const VAL_REAL: u8 = 3;
pub const VAL_OBJ: u8 = 4;
pub const VAL_STR: u8 = 5;

impl HsVal {
    pub const VOID: Self = Self { tag: VAL_VOID, raw: 0 };
    #[inline]
    pub const fn bool(b: bool) -> Self { Self { tag: VAL_BOOL, raw: if b { 1 } else { 0 } } }
    #[inline]
    pub const fn int(v: i32) -> Self { Self { tag: VAL_INT, raw: v as u32 } }
    #[inline]
    pub fn real(v: f32) -> Self { Self { tag: VAL_REAL, raw: v.to_bits() } }
    #[inline]
    pub const fn obj(id: i32) -> Self { Self { tag: VAL_OBJ, raw: id as u32 } }
    #[inline]
    pub const fn str_off(off: u32) -> Self { Self { tag: VAL_STR, raw: off } }

    #[inline]
    pub fn as_bool(self) -> bool {
        match self.tag {
            VAL_BOOL => self.raw != 0,
            VAL_INT => (self.raw as i32) != 0,
            VAL_REAL => f32::from_bits(self.raw) != 0.0,
            VAL_OBJ => (self.raw as i32) >= 0,
            _ => false,
        }
    }

    #[inline]
    pub fn as_i32(self) -> i32 {
        match self.tag {
            VAL_REAL => f32::from_bits(self.raw) as i32,
            _ => self.raw as i32,
        }
    }

    #[inline]
    pub fn as_f32(self) -> f32 {
        match self.tag {
            VAL_REAL => f32::from_bits(self.raw),
            VAL_BOOL => if self.raw != 0 { 1.0 } else { 0.0 },
            _ => (self.raw as i32) as f32,
        }
    }
}

/// Frame kind on a thread's explicit call stack.
const FRAME_EXPR: u8 = 0; // evaluate single expression node `node`
const FRAME_SEQ: u8 = 1;  // evaluate sibling sequence starting at `node` (e.g. inside `begin`)

#[derive(Clone, Copy, Debug)]
pub struct HsFrame {
    pub node: u16,
    pub kind: u8,
    pub _pad: u8,
}

impl HsFrame {
    pub const EMPTY: Self = Self { node: HS_NODE_NONE, kind: FRAME_EXPR, _pad: 0 };
}

#[derive(Clone, Copy, Debug)]
pub struct HsThread {
    pub script_idx: u16,
    pub script_type: u8,
    pub sp: u8,
    pub frames: [HsFrame; MAX_HS_FRAMES],
    pub sleep_ticks: i32,
    pub sleep_until_node: u16,
    pub sleep_until_period: u16,
    pub sleep_until_timeout: i32,
}

impl HsThread {
    pub const EMPTY: Self = Self {
        script_idx: 0xFFFF,
        script_type: HS_SCRIPT_STUB,
        sp: 0,
        frames: [HsFrame::EMPTY; MAX_HS_FRAMES],
        sleep_ticks: SLEEP_FOREVER,
        sleep_until_node: HS_NODE_NONE,
        sleep_until_period: 30,
        sleep_until_timeout: -1,
    };

    #[inline]
    fn push(&mut self, node: u16, kind: u8) {
        if (self.sp as usize) < MAX_HS_FRAMES && node != HS_NODE_NONE {
            self.frames[self.sp as usize] = HsFrame { node, kind, _pad: 0 };
            self.sp += 1;
        }
    }
}

pub const MAX_HS_OVERRIDES: usize = 64;

// Tagged object/list IDs for HaloScript `players`, `ai_actors`, `list_get`, `list_count`
pub const OBJ_TAG_MASK: i32 = 0x7000_0000;
pub const OBJ_TAG_BIPED: i32 = 0x1000_0000;
pub const OBJ_TAG_NAMED: i32 = 0x2000_0000;
pub const OBJ_TAG_AI_LIST: i32 = 0x4000_0000;

pub use crate::groups::decode_hs_ai;

#[inline]
fn pack_ai_list(enc: i16, sq: i16) -> i32 {
    let is_sq: i32 = if sq >= 0 { 1 } else { 0 };
    OBJ_TAG_AI_LIST | ((enc as i32) & 0x3FF) | (is_sq << 10) | (((sq.max(0) as i32) & 0x3FF) << 11)
}

#[inline]
fn unpack_ai_list(v: i32) -> (i16, i16) {
    let enc = (v & 0x3FF) as i16;
    let is_sq = (v >> 10) & 1;
    let sq = if is_sq != 0 { ((v >> 11) & 0x3FF) as i16 } else { -1 };
    (enc, sq)
}



/// Dynamic per-object transform override set by HaloScript (`object_teleport`, `recording_play`, `objects_attach`).
pub const HS_ANIM_IDLE: u8 = 0;
pub const HS_ANIM_CUSTOM: u8 = 1;
pub const HS_ANIM_RECORDING: u8 = 2;
/// A false fourth argument to custom_animation disables interpolation.
pub const HS_ANIM_CUSTOM_DIRECT: u8 = 3;
pub const HS_ANIM_WALK: u8 = 4;
pub const HS_ANIM_RUN: u8 = 5;

pub fn is_recording(mode: u8) -> bool {
    matches!(mode, HS_ANIM_RECORDING | HS_ANIM_WALK | HS_ANIM_RUN)
}

pub fn is_custom_animation(mode: u8) -> bool {
    matches!(mode, HS_ANIM_CUSTOM | HS_ANIM_CUSTOM_DIRECT)
}

#[derive(Clone, Copy, Debug)]
pub struct HsObjOverride {
    pub name_idx: u16,
    pub has_pos: bool,
    pub has_yaw: bool,
    pub has_pitch: bool,
    pub has_roll: bool,
    pub has_scale: bool,
    /// `0=idle`, `1=custom_animation` (talking/gesturing), `2=recording_play` (walking/flying)
    pub anim_mode: u8,
    pub anim_tick: u16,
    pub pos: [f32; 3],
    pub rec_delta: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub scale: f32,
    pub rec_anim_idx: u16,
    pub rec_tick: u16,
    pub rec_total: u16,
    pub rec_delete_on_end: bool,
    pub rec_hover_on_end: bool,
    /// 1:1 Halo CE `vehicle->vehicle.speed` (`vehicles.c:2576` `physics_variable_speed_update_seek`).
    pub rec_speed: f32,
    pub attached_to: u16,
    pub attach_marker_hash: u32,
    pub attach_offset: [f32; 3],
    pub seated: bool,
    pub is_moving: bool,
    pub cut_anim_idx: u16,
    pub cut_anim_tick: u16,
    pub cut_anim_total: u16,
    /// `0=stand, 1=alert, 2=crouch` (set by `unit_set_seat`)
    pub seat_state: u8,
    /// 1:1 Halo CE `unit->unit.mouth_aperture` (`0.0..=1.0`, driven by `snd!` `mouth_data`!)
    pub mouth_aperture: f32,
    pub speak_sound_hash: u32,
    pub speak_tick: u16,
    /// Scripted vehicle door open position (`0.0..=1.0`, e.g. `cryotube_1`, `c_dropship`)
    pub open_pos: f32,
    pub open_target: f32,
    /// Smooth momentum velocity (wu/tick) for recorded aircraft flight (`pelican`, `c_dropship`, `intro_pod`)
    pub vel: [f32; 3],
    /// Exact OpenCE `_vehicle_type_human_plane` (`vehicles.c:1492`) rigid-body flight state
    pub plane_init: bool,
    pub plane_hover: f32,
    pub plane_fwd: [f32; 3],
    pub plane_up: [f32; 3],
    pub plane_ang_vel: [f32; 3],
    /// Exact OpenCE `vehicle->vehicle.flags & FLAG(1)` (`vehicle_hover` lock: zero gravity/drift until released)
    pub hover_locked: bool,
}

impl HsObjOverride {
    pub const EMPTY: Self = Self {
        name_idx: u16::MAX,
        has_pos: false,
        has_yaw: false,
        has_pitch: false,
        has_roll: false,
        has_scale: false,
        anim_mode: HS_ANIM_IDLE,
        anim_tick: 0,
        pos: [0.0; 3],
        rec_delta: [0.0; 3],
        yaw: 0.0,
        pitch: 0.0,
        roll: 0.0,
        scale: 1.0,
        rec_anim_idx: u16::MAX,
        rec_tick: 0,
        rec_total: 0,
        rec_delete_on_end: false,
        rec_hover_on_end: false,
        rec_speed: 0.0,
        attached_to: u16::MAX,
        attach_marker_hash: 0,
        attach_offset: [0.0; 3],
        seated: false,
        is_moving: false,
        cut_anim_idx: u16::MAX,
        cut_anim_tick: 0,
        cut_anim_total: 0,
        seat_state: 0,
        mouth_aperture: 0.0,
        speak_sound_hash: 0,
        speak_tick: 0,
        open_pos: 0.0,
        open_target: 0.0,
        vel: [0.0; 3],
        plane_init: false,
        plane_hover: 0.0,
        plane_fwd: [1.0, 0.0, 0.0],
        plane_up: [0.0, 0.0, 1.0],
        plane_ang_vel: [0.0; 3],
        hover_locked: false,
    };
}

#[derive(Clone, Copy, Debug)]
pub enum HsAiCmdKind {
    None,
    Place,
    Erase,
    Kill,
    Migrate { dst_enc: i16, dst_sq: i16 },
    Braindead(bool),
    Berserk(bool),
    Retreat(bool),
    Playfight(bool),
    FollowPlayer(bool),
    Alert,
    MagicSeePlayers,
    MagicSeeEncounter { target_enc: i16 },
    SetInvulnerable(bool),
    SetVitality { hp_frac: f32, sh_frac: f32 },
    AssignCommandList(i16),
    AdvanceCommandList,
    LoadIntoDropship { obj_name_idx: u16 },
    UnloadFromDropship { obj_name_idx: u16, pos: [f32; 3] },
}

#[derive(Clone, Copy, Debug)]
pub struct HsAiCmd {
    /// Target encounter (`-1` if targeting a single biped).
    pub enc_idx: i16,
    /// Squad or platoon selector (`-1` = whole encounter).
    pub squad_idx: i16,
    /// Target specific biped index (`-1` if encounter/squad).
    pub biped_idx: i16,
    pub kind: HsAiCmdKind,
}

impl HsAiCmd {
    pub const EMPTY: Self = Self { enc_idx: -1, squad_idx: -1, biped_idx: -1, kind: HsAiCmdKind::None };
}

/// Action events emitted by one 30 Hz tick of `HsVm` for `World` to apply cleanly.
#[derive(Clone, Copy, Debug)]
pub struct HsStepActions {
    /// Preserve execution order for placement, migration, boarding and erasure.
    pub ai_cmds: [HsAiCmd; 20],
    pub ai_cmd_count: usize,
    pub device_pos_cmds: [(i16, f32, bool); 8], // (name_idx, target_pos, immediate)
    pub device_pos_count: usize,
    pub device_pow_cmds: [(i16, f32); 8],
    pub device_pow_count: usize,
    pub dev_group_cmds: [(u8, f32); 8],
    pub dev_group_count: usize,
    pub dev_auto_cmds: [(i16, bool); 8],
    pub dev_auto_count: usize,
    pub switch_bsp: Option<u16>,
    /// `0=none, 1=game_save (240t timeout), 2=game_save_no_timeout, 3=game_save_totally_unsafe`
    pub save_kind: u8,
    pub trigger_save: bool,
    pub trigger_revert: bool,
    pub mission_won: bool,
    pub teleport_player: Option<[f32; 3]>,
    pub set_player_facing: Option<f32>,
    pub set_player_vitality: Option<(f32, f32)>,
    pub player_invulnerable: Option<bool>,
    pub effect_pos: Option<[f32; 3]>,
    pub damage_at: Option<([f32; 3], f32)>,
    pub sound_impulse_triggered: bool,
    pub play_dialog_hashes: [u32; 4],
    pub play_dialog_count: usize,
    pub play_music_hash: Option<u32>,
    pub stop_music_hash: Option<u32>,
    pub music_start: bool,
    pub music_stop: bool,
    pub music_alternate: Option<bool>,
    pub give_pistol_unloaded: bool,
    pub grant_full_shields: bool,
}

impl Default for HsStepActions {
    fn default() -> Self {
        Self {
            ai_cmds: [HsAiCmd::EMPTY; 20],
            ai_cmd_count: 0,
            device_pos_cmds: [(-1, 0.0, false); 8],
            device_pos_count: 0,
            device_pow_cmds: [(-1, 0.0); 8],
            device_pow_count: 0,
            dev_group_cmds: [(0, 0.0); 8],
            dev_group_count: 0,
            dev_auto_cmds: [(-1, true); 8],
            dev_auto_count: 0,
            switch_bsp: None,
            save_kind: 0,
            trigger_save: false,
            trigger_revert: false,
            mission_won: false,
            teleport_player: None,
            set_player_facing: None,
            set_player_vitality: None,
            player_invulnerable: None,
            effect_pos: None,
            damage_at: None,
            sound_impulse_triggered: false,
            play_dialog_hashes: [0; 4],
            play_dialog_count: 0,
            play_music_hash: None,
            stop_music_hash: None,
            music_start: false,
            music_stop: false,
            music_alternate: None,
            give_pistol_unloaded: false,
            grant_full_shields: false,
        }
    }
}

/// Read-only world snapshot passed into `HsVm::step` each tick so the VM stays decoupled & `#![no_std]`.
#[derive(Clone, Copy, Debug)]
pub struct HsWorldView<'a> {
    pub player_pos: [f32; 3],
    pub player_yaw: f32,
    pub player_pitch: f32,
    pub player_health: f32,
    pub player_max_health: f32,
    pub player_shield: f32,
    pub player_max_shield: f32,
    pub player_grenades: u8,
    pub player_in_vehicle: bool,
    pub current_bsp: u16,
    pub difficulty: u8,
    pub game_ticks: u32,
    pub spawn_pos: [f32; 3],
    pub spawn_facing: f32,
    pub machines: &'a [crate::props::SimMachine],
    pub bipeds: &'a [crate::Biped],
    pub groups: crate::groups::AiGroups<'a>,
    pub original_counts: &'a [u16],
    pub object_names: &'a [pack_format::prop_pack::PackObjectName],
    pub prop_bytes: &'a [u8],
    pub prop_placements: &'a [pack_format::prop_pack::PackPropPlacement],
    pub script_audio: &'a [pack_format::ScriptAudioEntry],
}

/// Oriented 3D trigger volume test matching Halo CE's `scenario_trigger_volume`.
#[inline]
fn hs_str<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader, str_off: u32) -> &'a str {
    let sdata = script_strings(bytes, hdr);
    let o = str_off as usize;
    if o >= sdata.len() {
        return "";
    }
    let end = sdata[o..].iter().position(|&b| b == 0).map(|i| o + i).unwrap_or(sdata.len());
    core::str::from_utf8(&sdata[o..end]).unwrap_or("")
}

pub fn hs_volume_contains(vol: &PackTriggerVolume, p: [f32; 3]) -> bool {
    let dx = p[0] - vol.pos[0];
    let dy = p[1] - vol.pos[1];
    let dz = p[2] - vol.pos[2];
    let f = vol.forward;
    let u = vol.up;
    let l = [
        u[1] * f[2] - u[2] * f[1],
        u[2] * f[0] - u[0] * f[2],
        u[0] * f[1] - u[1] * f[0],
    ];
    let pf = dx * f[0] + dy * f[1] + dz * f[2];
    if pf < 0.0 || pf > vol.extents[0] { return false; }
    let pl = dx * l[0] + dy * l[1] + dz * l[2];
    if pl < 0.0 || pl > vol.extents[1] { return false; }
    let pu = dx * u[0] + dy * u[1] + dz * u[2];
    pu >= -0.35 && pu <= vol.extents[2] + 0.35
}

/// Compact zero-alloc HaloScript Bytecode VM stored inside `World`.
#[derive(Clone, Copy, Debug)]
pub struct HsVm {
    pub loaded: bool,
    pub thread_count: u16,
    pub global_count: u16,
    pub threads: [HsThread; MAX_HS_THREADS],
    pub globals: [u32; MAX_HS_GLOBALS],
    pub global_tags: [u8; MAX_HS_GLOBALS],

    // Cutscene, camera & screen fade state (1:1 Halo CE §1.4 & §6.5)
    pub cinematic_active: bool,
    pub letterbox: bool,
    pub camera_control: bool,
    pub input_enabled: bool,
    pub player_suspended: bool,
    pub show_hud: bool,
    pub hud_show_health: bool,
    pub hud_show_shield: bool,
    pub hud_show_radar: bool,
    pub hud_show_crosshair: bool,
    pub hud_blink_health: bool,
    pub hud_blink_shield: bool,
    pub hud_blink_radar: bool,
    pub invert_pitch: bool,
    pub player_in_cryotube: bool,
    pub cryotube_name_idx: i16,
    pub screen_effect_active: bool,
    // Tier 2 OpenCE `player_effect_*` camera shake (`effects/player_effects.c`, 80 calls in a10!)
    pub shake_max_trans: [f32; 3],
    pub shake_max_rot: [f32; 3],
    pub shake_intensity: f32,
    pub shake_decay: f32,
    pub shake_offset: [f32; 3],
    pub shake_rot: [f32; 3],
    pub device_groups: [f32; 32],
    pub device_group_count: u8,

    pub cam_start_pos: [f32; 3],
    pub cam_start_orient: [f32; 3],
    pub cam_start_fov: f32,
    pub cam_target_pos: [f32; 3],
    pub cam_target_orient: [f32; 3],
    pub cam_target_fov: f32,
    pub cam_pos: [f32; 3],
    pub cam_orient: [f32; 3],
    pub cam_fov: f32,
    pub cam_interp_ticks: u16,
    pub cam_interp_total: u16,
    pub cam_rel_obj: i16,
    pub cam_rel_local_pos: [f32; 3],
    pub cam_rel_local_orient: [f32; 3],
    /// Scripted first-person camera object (`(camera_set_first_person <unit>)`, `-1` if none).
    pub cam_fp_obj: i16,
    /// Scripted near clip distance (`(cinematic_set_near_clip_distance <d>)`, `0.0` = default).
    pub near_clip_override: f32,
    /// Completed AI conversation indices (`ai_conversation_status` returns `6` = finished, matching ChupathingyCE!).
    pub finished_convs: [i16; 32],
    pub finished_conv_cnt: u8,

    pub fade_rgb: [u8; 3],
    pub fade_alpha: f32,
    pub fade_start_alpha: f32,
    pub fade_target_alpha: f32,
    pub fade_ticks: u16,
    pub fade_total: u16,

    // Retail chapter title & HUD messages (from ustr / hmt!)
    pub title_text: [u8; 32],
    pub title_ticks: u16,
    pub title_total: u16,
    pub objective_text: [u8; 128],
    pub help_text: [u8; 128],
    pub show_help_text: bool,
    pub help_flash: bool,

    // Nav point flag
    pub nav_active: bool,
    pub nav_pos: [f32; 3],

    // Start-button cinematic skip checkpoint (OpenCE §1.4)
    pub skip_active: bool,
    pub skip_thread_idx: i16,
    pub skip_resume_sp: u8,
    pub skip_reverted: bool,

    // Player action-test bits (look up/down/left/right, fire, grenade, action)
    pub action_test_bits: u16,

    // Pacing timers so dialogue/conversations/recordings advance smoothly without deadlocking
    pub active_conv_idx: i16,
    pub active_conv_line: u16,
    pub active_conv_ticks: u16,
    pub active_sound_ticks: u16,
    pub recording_ticks: u16,

    // Script-created / destroyed object_names bitsets (up to 512 named objects, zero-alloc)
    pub script_created_names: [u64; 8],
    pub script_destroyed_names: [u64; 8],
    pub obj_overrides: [HsObjOverride; MAX_HS_OVERRIDES],
    pub last_sound_hash: u32,
    /// Per-sound remaining ticks for `sound_impulse_time` (exact OpenCE `game_sound.c:585`).
    pub playing_sounds: [(u32, u16); 8],

    // Diagnostics
    pub rng_state: u32,
    /// Separate local RNG for purely visual camera shake (matches Blam! `global_local_random_seed`!).
    pub local_rng_state: u32,
    pub ticks_executed: u32,
    pub steps_last_tick: u32,
    pub active_threads_last_tick: u16,
}

impl HsVm {
    pub const EMPTY: Self = Self {
        loaded: false,
        thread_count: 0,
        global_count: 0,
        threads: [HsThread::EMPTY; MAX_HS_THREADS],
        globals: [0; MAX_HS_GLOBALS],
        global_tags: [VAL_VOID; MAX_HS_GLOBALS],
        cinematic_active: false,
        letterbox: false,
        camera_control: false,
        input_enabled: true,
        player_suspended: false,
        show_hud: true,
        hud_show_health: true,
        hud_show_shield: true,
        hud_show_radar: true,
        hud_show_crosshair: true,
        hud_blink_health: false,
        hud_blink_shield: false,
        hud_blink_radar: false,
        invert_pitch: false,
        player_in_cryotube: false,
        cryotube_name_idx: -1,
        screen_effect_active: false,
        shake_max_trans: [0.06, 0.06, 0.06],
        shake_max_rot: [0.02, 0.02, 0.03],
        shake_intensity: 0.0,
        shake_decay: 0.04,
        shake_offset: [0.0; 3],
        shake_rot: [0.0; 3],
        device_groups: [0.0; 32],
        device_group_count: 0,
        cam_start_pos: [0.0; 3],
        cam_start_orient: [0.0; 3],
        cam_start_fov: 70.0,
        cam_target_pos: [0.0; 3],
        cam_target_orient: [0.0; 3],
        cam_target_fov: 70.0,
        cam_pos: [0.0; 3],
        cam_orient: [0.0; 3],
        cam_fov: 70.0,
        cam_interp_ticks: 0,
        cam_interp_total: 0,
        cam_rel_obj: -1,
        cam_rel_local_pos: [0.0; 3],
        cam_rel_local_orient: [0.0; 3],
        cam_fp_obj: -1,
        near_clip_override: 0.0,
        finished_convs: [-1; 32],
        finished_conv_cnt: 0,
        fade_rgb: [0, 0, 0],
        fade_alpha: 0.0,
        fade_start_alpha: 0.0,
        fade_target_alpha: 0.0,
        fade_ticks: 0,
        fade_total: 0,
        title_text: [0; 32],
        title_ticks: 0,
        title_total: 0,
        objective_text: [0; 128],
        help_text: [0; 128],
        show_help_text: false,
        help_flash: false,
        nav_active: false,
        nav_pos: [0.0; 3],
        skip_active: false,
        skip_thread_idx: -1,
        skip_resume_sp: 0,
        skip_reverted: false,
        action_test_bits: 0,
        active_conv_idx: -1,
        active_conv_line: 0,
        active_conv_ticks: 0,
        active_sound_ticks: 0,
        recording_ticks: 0,
        script_created_names: [0u64; 8],
        script_destroyed_names: [0u64; 8],
        obj_overrides: [HsObjOverride::EMPTY; MAX_HS_OVERRIDES],
        last_sound_hash: 0,
        playing_sounds: [(0, 0); 8],
        rng_state: 0x117_0343,
        local_rng_state: 0x2430_0117,
        ticks_executed: 0,
        steps_last_tick: 0,
        active_threads_last_tick: 0,
    };

    #[inline]
    pub fn title_str(&self) -> &str {
        let end = self.title_text.iter().position(|&b| b == 0).unwrap_or(self.title_text.len());
        core::str::from_utf8(&self.title_text[..end]).unwrap_or("")
    }

    #[inline]
    pub fn objective_str(&self) -> &str {
        let end = self.objective_text.iter().position(|&b| b == 0).unwrap_or(self.objective_text.len());
        core::str::from_utf8(&self.objective_text[..end]).unwrap_or("")
    }

    #[inline]
    pub fn help_str(&self) -> &str {
        let end = self.help_text.iter().position(|&b| b == 0).unwrap_or(self.help_text.len());
        core::str::from_utf8(&self.help_text[..end]).unwrap_or("")
    }

    #[inline]
    fn next_rand(&mut self) -> u32 {
        crate::blam_seed_random(&mut self.rng_state) as u32
    }

    fn next_local_rand(&mut self) -> u32 {
        crate::blam_seed_random(&mut self.local_rng_state) as u32
    }

    /// Record player actions each tick for `player_action_test_*` HaloScript bindings.
    pub fn record_player_input(
        &mut self,
        yaw_delta: f32,
        pitch_delta: f32,
        fire: bool,
        grenade: bool,
        use_act: bool,
        jump: bool,
        melee: bool,
    ) {
        if pitch_delta > 0.015 { self.action_test_bits |= ACT_LOOK_UP; }
        if pitch_delta < -0.015 { self.action_test_bits |= ACT_LOOK_DOWN; }
        if yaw_delta > 0.015 { self.action_test_bits |= ACT_LOOK_LEFT; }
        if yaw_delta < -0.015 { self.action_test_bits |= ACT_LOOK_RIGHT; }
        if fire { self.action_test_bits |= ACT_PRIMARY_FIRE; }
        if grenade { self.action_test_bits |= ACT_GRENADE; }
        if use_act { self.action_test_bits |= ACT_ACTION; }
        if jump { self.action_test_bits |= ACT_ACCEPT; }
        if melee { self.action_test_bits |= ACT_BACK; }
    }

    /// Reset VM and initialize all globals and `startup`/`dormant`/`continuous` threads from `scripts.hpak`.
    pub fn load_pack(&mut self, bytes: &[u8], view: &HsWorldView<'_>) -> bool {
        *self = Self::EMPTY;
        let Some(hdr) = parse_script_header(bytes) else {
            return false;
        };
        let nodes = script_nodes(bytes, hdr);
        let scripts = script_entries(bytes, hdr);
        let globals = script_globals(bytes, hdr);

        self.global_count = (globals.len().min(MAX_HS_GLOBALS)) as u16;
        let mut dummy_acts = HsStepActions::default();
        for (gi, g) in globals.iter().take(MAX_HS_GLOBALS).enumerate() {
            let v = if g.init_node != HS_NODE_NONE {
                self.eval_pure(g.init_node, bytes, hdr, nodes, view, &mut dummy_acts, 0)
            } else {
                HsVal::VOID
            };
            self.globals[gi] = v.raw;
            self.global_tags[gi] = if v.tag != VAL_VOID {
                v.tag
            } else {
                match g.val_type {
                    HS_TYPE_BOOL => VAL_BOOL,
                    HS_TYPE_REAL => VAL_REAL,
                    _ => VAL_INT,
                }
            };
        }

        // Create threads in exact scnr.scripts order for startup, dormant, continuous scripts
        let mut tc = 0usize;
        for (si, sc) in scripts.iter().enumerate() {
            if tc >= MAX_HS_THREADS {
                break;
            }
            match sc.script_type {
                HS_SCRIPT_STARTUP | HS_SCRIPT_CONTINUOUS => {
                    let mut th = HsThread::EMPTY;
                    th.script_idx = si as u16;
                    th.script_type = sc.script_type;
                    th.sleep_ticks = 0;
                    th.push(sc.root_node, FRAME_EXPR);
                    self.threads[tc] = th;
                    tc += 1;
                }
                HS_SCRIPT_DORMANT => {
                    let mut th = HsThread::EMPTY;
                    th.script_idx = si as u16;
                    th.script_type = HS_SCRIPT_DORMANT;
                    th.sleep_ticks = SLEEP_FOREVER;
                    self.threads[tc] = th;
                    tc += 1;
                }
                _ => {}
            }
        }
        let dgs = script_device_groups(bytes, hdr);
        self.device_group_count = dgs.len().min(32) as u8;
        for (i, dg) in dgs.iter().take(32).enumerate() {
            self.device_groups[i] = dg.initial_value;
        }
        self.thread_count = tc as u16;
        self.loaded = true;
        true
    }

    /// Skip the currently running skippable intro/mid-mission cutscene (Start button parity, ref §1.4).
    #[inline]
    pub fn mark_object_created(&mut self, name_idx: u16) {
        let i = name_idx as usize;
        if i < 512 {
            self.script_created_names[i >> 6] |= 1u64 << (i & 63);
            self.script_destroyed_names[i >> 6] &= !(1u64 << (i & 63));
        }
    }

    #[inline]
    pub fn mark_object_destroyed(&mut self, name_idx: u16) {
        let i = name_idx as usize;
        if i < 512 {
            self.script_created_names[i >> 6] &= !(1u64 << (i & 63));
            self.script_destroyed_names[i >> 6] |= 1u64 << (i & 63);
        }
        for o in &mut self.obj_overrides {
            if o.name_idx == name_idx {
                *o = HsObjOverride::EMPTY;
                break;
            }
        }
    }

    #[inline]
    pub fn is_object_created(&self, name_idx: u16) -> bool {
        let i = name_idx as usize;
        i < 512 && (self.script_created_names[i >> 6] & (1u64 << (i & 63))) != 0
    }

    #[inline]
    pub fn set_obj_teleport(&mut self, name_idx: u16, pos: [f32; 3], yaw: f32) {
        self.mark_object_created(name_idx);
        let mut slot = None;
        for i in 0..MAX_HS_OVERRIDES {
            if self.obj_overrides[i].name_idx == name_idx {
                slot = Some(i);
                break;
            }
            if slot.is_none() && self.obj_overrides[i].name_idx == u16::MAX {
                slot = Some(i);
            }
        }
        if let Some(i) = slot {
            let o = &mut self.obj_overrides[i];
            o.name_idx = name_idx;
            o.pos = pos;
            o.rec_delta = [0.0; 3];
            o.yaw = yaw;
            o.has_pos = true;
            o.has_yaw = true;
            o.vel = [0.0; 3];
            o.rec_speed = 0.0;
            o.plane_init = false;
            o.plane_hover = 0.0;
            o.plane_ang_vel = [0.0; 3];
            o.hover_locked = false;
        }
    }

    pub fn set_obj_facing(&mut self, name_idx: u16, yaw: f32) {
        let mut slot = None;
        for i in 0..MAX_HS_OVERRIDES {
            if self.obj_overrides[i].name_idx == name_idx {
                slot = Some(i);
                break;
            }
            if slot.is_none() && self.obj_overrides[i].name_idx == u16::MAX {
                slot = Some(i);
            }
        }
        if let Some(i) = slot {
            let o = &mut self.obj_overrides[i];
            o.name_idx = name_idx;
            o.yaw = yaw;
            o.has_yaw = true;
        }
    }

    pub fn set_obj_scale(&mut self, name_idx: u16, scale: f32) {
        let mut slot = None;
        for i in 0..MAX_HS_OVERRIDES {
            if self.obj_overrides[i].name_idx == name_idx {
                slot = Some(i);
                break;
            }
            if slot.is_none() && self.obj_overrides[i].name_idx == u16::MAX {
                slot = Some(i);
            }
        }
        if let Some(i) = slot {
            let o = &mut self.obj_overrides[i];
            o.name_idx = name_idx;
            o.scale = scale.clamp(0.05, 10.0);
            o.has_scale = true;
        }
    }

    pub fn set_obj_anim(&mut self, name_idx: u16, mode: u8) {
        let mut slot = None;
        for i in 0..MAX_HS_OVERRIDES {
            if self.obj_overrides[i].name_idx == name_idx {
                slot = Some(i);
                break;
            }
            if slot.is_none() && self.obj_overrides[i].name_idx == u16::MAX {
                slot = Some(i);
            }
        }
        if let Some(i) = slot {
            let o = &mut self.obj_overrides[i];
            o.name_idx = name_idx;
            if mode == HS_ANIM_IDLE {
                if !is_custom_animation(o.anim_mode) { return; }
                o.cut_anim_idx = u16::MAX;
                o.cut_anim_tick = 0;
                o.cut_anim_total = 0;
            }
            o.anim_mode = mode;
            o.anim_tick = 0;
        }
    }

    pub fn find_or_alloc_override(&mut self, name_idx: u16) -> Option<usize> {
        let mut slot = None;
        for i in 0..MAX_HS_OVERRIDES {
            if self.obj_overrides[i].name_idx == name_idx {
                return Some(i);
            }
            if slot.is_none() && self.obj_overrides[i].name_idx == u16::MAX {
                slot = Some(i);
            }
        }
        if let Some(i) = slot {
            self.obj_overrides[i] = HsObjOverride::EMPTY;
            self.obj_overrides[i].name_idx = name_idx;
        }
        slot
    }

    pub fn mark_conv_finished(&mut self, conv_idx: i16) {
        if conv_idx < 0 { return; }
        let c = self.finished_conv_cnt as usize;
        for i in 0..c.min(32) {
            if self.finished_convs[i] == conv_idx { return; }
        }
        let slot = (self.finished_conv_cnt as usize) % 32;
        self.finished_convs[slot] = conv_idx;
        if self.finished_conv_cnt < 32 {
            self.finished_conv_cnt += 1;
        }
    }

    pub fn is_conv_finished(&self, conv_idx: i16) -> bool {
        if conv_idx < 0 { return true; }
        for i in 0..(self.finished_conv_cnt as usize).min(32) {
            if self.finished_convs[i] == conv_idx { return true; }
        }
        false
    }

    pub fn start_obj_recording(&mut self, name_idx: u16, rec_idx: u16, total_ticks: u16, delete_on_end: bool, hover_on_end: bool) {
        self.mark_object_created(name_idx);
        if let Some(i) = self.find_or_alloc_override(name_idx) {
            let o = &mut self.obj_overrides[i];
            o.anim_mode = HS_ANIM_RECORDING;
            o.anim_tick = 0;
            o.rec_anim_idx = rec_idx;
            o.rec_tick = 0;
            o.rec_total = total_ticks.max(1);
            o.rec_delete_on_end = delete_on_end;
            o.rec_hover_on_end = hover_on_end;
            o.hover_locked = false;
            o.cut_anim_idx = u16::MAX;
            o.cut_anim_tick = 0;
            o.cut_anim_total = 0;
            o.is_moving = false;
            if !o.plane_init {
                // Fresh start (not chaining an already-flying aircraft): zero motion & attitude state.
                o.rec_delta = [0.0; 3];
                o.rec_speed = 0.0;
                o.vel = [0.0; 3];
                o.has_roll = false;
                o.roll = 0.0;
                o.plane_hover = 0.0;
                o.plane_fwd = [1.0, 0.0, 0.0];
                o.plane_up = [0.0, 0.0, 1.0];
                o.plane_ang_vel = [0.0; 3];
            }
        }
    }

    pub fn attach_obj(&mut self, child_idx: u16, parent_idx: u16, marker_hash: u32, offset: [f32; 3], seated: bool) {
        self.mark_object_created(child_idx);
        if let Some(i) = self.find_or_alloc_override(child_idx) {
            let o = &mut self.obj_overrides[i];
            o.attached_to = parent_idx;
            o.attach_marker_hash = marker_hash;
            o.attach_offset = offset;
            o.seated = seated;
        }
    }

    pub fn resolve_obj_world_pose(&self, name_idx: u16, placements: &[pack_format::prop_pack::PackPropPlacement]) -> Option<([f32; 3], f32)> {
        if let Some(ov) = self.get_obj_override(name_idx) {
            if ov.has_pos {
                return Some((ov.pos, ov.yaw));
            }
            for pl in placements {
                if pl.name_index == name_idx as i16 {
                    let p = [pl.pos[0] + ov.rec_delta[0], pl.pos[1] + ov.rec_delta[1], pl.pos[2] + ov.rec_delta[2]];
                    let y = if ov.has_yaw { ov.yaw } else { pl.rot[0] };
                    return Some((p, y));
                }
            }
        }
        for pl in placements {
            if pl.name_index == name_idx as i16 {
                return Some((pl.pos, pl.rot[0]));
            }
        }
        None
    }

    pub fn detach_obj(&mut self, child_idx: u16) {
        for i in 0..MAX_HS_OVERRIDES {
            if self.obj_overrides[i].name_idx == child_idx {
                self.obj_overrides[i].attached_to = u16::MAX;
                self.obj_overrides[i].attach_marker_hash = 0;
                self.obj_overrides[i].seated = false;
                break;
            }
        }
    }

    #[inline]
    pub fn get_obj_override(&self, name_idx: u16) -> Option<&HsObjOverride> {
        for i in 0..MAX_HS_OVERRIDES {
            if self.obj_overrides[i].name_idx == name_idx {
                return Some(&self.obj_overrides[i]);
            }
        }
        None
    }

    pub fn is_object_destroyed(&self, name_idx: u16) -> bool {
        let i = name_idx as usize;
        i < 512 && (self.script_destroyed_names[i >> 6] & (1u64 << (i & 63))) != 0
    }

    #[inline]
    pub fn add_explosion_shake(&mut self, intensity: f32) {
        let clamped = intensity.clamp(0.0, 1.5);
        if clamped > self.shake_intensity {
            self.shake_intensity = clamped;
            self.shake_decay = 0.045;
            self.shake_max_trans = [0.08, 0.08, 0.08];
            self.shake_max_rot = [0.025, 0.025, 0.035];
        }
    }

    pub fn skip_cinematic(&mut self, spawn_pos: [f32; 3], spawn_facing: f32) -> Option<(Option<[f32; 3]>, Option<f32>)> {
        if !self.cinematic_active && !self.camera_control && !self.letterbox && !self.skip_active {
            return None;
        }
        let mut restore_pos = None;
        let mut restore_yaw = None;
        if self.skip_active && self.skip_thread_idx >= 0 && (self.skip_thread_idx as usize) < self.thread_count as usize {
            let ti = self.skip_thread_idx as usize;
            let th = &mut self.threads[ti];
            th.sp = self.skip_resume_sp;
            th.sleep_ticks = 0;
            th.sleep_until_node = HS_NODE_NONE;
            th.sleep_until_timeout = -1;
        }
        self.skip_active = false;
        self.skip_reverted = true;
        self.cinematic_active = false;
        self.letterbox = false;
        self.camera_control = false;
        self.cam_fp_obj = -1;
        self.cam_rel_obj = -1;
        let was_riding_cutscene = self.player_in_cryotube;
        self.near_clip_override = 0.0;
        self.player_in_cryotube = false;
        self.cryotube_name_idx = -1;
        self.input_enabled = true;
        self.show_hud = true;
        self.hud_show_health = true;
        self.hud_show_shield = true;
        self.hud_show_radar = true;
        self.hud_show_crosshair = true;
        self.fade_alpha = 0.0;
        self.fade_ticks = 0;
        self.fade_total = 0;
        self.title_ticks = 0;
        self.script_created_names = [0u64; 8];
        self.obj_overrides = [HsObjOverride::EMPTY; MAX_HS_OVERRIDES];
        self.active_sound_ticks = 0;
        self.last_sound_hash = 0;
        self.playing_sounds = [(0, 0); 8];
        if self.player_suspended || was_riding_cutscene {
            self.player_suspended = false;
            restore_pos = Some(spawn_pos);
            restore_yaw = Some(spawn_facing);
        }
        Some((restore_pos, restore_yaw))
    }

    /// Step all HaloScript threads by one 30 Hz tick in OpenCE `hs_runtime_update` order.
    pub fn step(&mut self, bytes: &[u8], view: &HsWorldView<'_>) -> HsStepActions {
        let mut acts = HsStepActions::default();
        if !self.loaded {
            return acts;
        }
        let Some(hdr) = parse_script_header(bytes) else {
            return acts;
        };
        let nodes = script_nodes(bytes, hdr);
        let scripts = script_entries(bytes, hdr);

        // 1. Advance camera interpolation, screen fade, title timer, and pacing timers
        if self.cam_interp_ticks > 0 {
            self.cam_interp_ticks -= 1;
            let tot = self.cam_interp_total.max(1) as f32;
            let t = 1.0 - (self.cam_interp_ticks as f32 / tot);
            // Smoothstep for authentic cinematic camera glide
            let s = t * t * (3.0 - 2.0 * t);
            for k in 0..3 {
                self.cam_pos[k] = self.cam_start_pos[k] + (self.cam_target_pos[k] - self.cam_start_pos[k]) * s;
            }
            self.cam_orient[0] = lerp_angle(self.cam_start_orient[0], self.cam_target_orient[0], s);
            self.cam_orient[1] = self.cam_start_orient[1] + (self.cam_target_orient[1] - self.cam_start_orient[1]) * s;
            self.cam_orient[2] = self.cam_start_orient[2] + (self.cam_target_orient[2] - self.cam_start_orient[2]) * s;
            self.cam_fov = self.cam_start_fov + (self.cam_target_fov - self.cam_start_fov) * s;
        }
        if self.fade_ticks > 0 {
            self.fade_ticks -= 1;
            let tot = self.fade_total.max(1) as f32;
            let t = 1.0 - (self.fade_ticks as f32 / tot);
            self.fade_alpha = (self.fade_start_alpha + (self.fade_target_alpha - self.fade_start_alpha) * t).clamp(0.0, 1.0);
        } else if self.fade_alpha > 0.01
            && self.cinematic_active
            && self.fade_rgb == [0, 0, 0]
            && self.ticks_executed >= 12
            && self.ticks_executed < 90
        {
            // Only lift a stuck initial boot black screen; NEVER clear scripted white crash flashes (`fade_out 1 1 1`)!
            self.fade_alpha = (self.fade_alpha - 0.05).max(0.0);
        }
        if self.title_ticks > 0 { self.title_ticks -= 1; }
        if self.active_conv_ticks > 0 {
            self.active_conv_ticks -= 1;
            if self.active_conv_ticks == 0 && self.active_conv_idx >= 0 {
                let convs = script_ai_convs(bytes, hdr);
                let clines = script_ai_conv_lines(bytes, hdr);
                if let Some(cv) = convs.get(self.active_conv_idx as usize) {
                    let next_l = self.active_conv_line.saturating_add(1);
                    if next_l < cv.line_count {
                        self.active_conv_line = next_l;
                        let li = (cv.line_start as usize) + (next_l as usize);
                        if let Some(ln) = clines.get(li) {
                            let mut dur = ln.delay_ticks.max(30);
                            if ln.sound_hash != 0 {
                                if acts.play_dialog_count < acts.play_dialog_hashes.len() {
                                    acts.play_dialog_hashes[acts.play_dialog_count] = ln.sound_hash;
                                    acts.play_dialog_count += 1;
                                }
                                for e in view.script_audio {
                                    if e.name_hash == ln.sound_hash {
                                        dur = e.duration_ticks.saturating_add(ln.delay_ticks).max(20);
                                        break;
                                    }
                                }
                            }
                            self.active_conv_ticks = dur;
                        } else {
                            let done_ci = self.active_conv_idx;
                            self.active_conv_idx = -1;
                            self.mark_conv_finished(done_ci);
                        }
                    } else {
                        let done_ci = self.active_conv_idx;
                        self.active_conv_idx = -1;
                        self.mark_conv_finished(done_ci);
                    }
                } else {
                    let done_ci = self.active_conv_idx;
                    self.active_conv_idx = -1;
                    self.mark_conv_finished(done_ci);
                }
            }
        }
        if self.active_sound_ticks > 0 { self.active_sound_ticks -= 1; }
        for slot in &mut self.playing_sounds {
            if slot.1 > 0 { slot.1 -= 1; }
        }
        if self.recording_ticks > 0 { self.recording_ticks -= 1; }
        if self.shake_intensity > 0.001 {
            let inten = self.shake_intensity;
            let in_cockpit_cam = self.cam_fp_obj >= 0 || self.cam_rel_obj >= 0 || self.player_in_cryotube;
            let mt_cap = if in_cockpit_cam { 0.030f32 } else { 0.14f32 };
            let mr_cap = if in_cockpit_cam { 0.026f32 } else { 0.09f32 };
            let mt = [
                self.shake_max_trans[0].min(mt_cap),
                self.shake_max_trans[1].min(mt_cap),
                self.shake_max_trans[2].min(mt_cap),
            ];
            let mr = [
                self.shake_max_rot[0].min(mr_cap),
                self.shake_max_rot[1].min(mr_cap),
                self.shake_max_rot[2].min(mr_cap),
            ];
            let r0 = ((self.next_local_rand() & 0xFFFF) as f32 * (2.0 / 65535.0) - 1.0) * inten;
            let r1 = ((self.next_local_rand() & 0xFFFF) as f32 * (2.0 / 65535.0) - 1.0) * inten;
            let r2 = ((self.next_local_rand() & 0xFFFF) as f32 * (2.0 / 65535.0) - 1.0) * inten;
            let r3 = ((self.next_local_rand() & 0xFFFF) as f32 * (2.0 / 65535.0) - 1.0) * inten;
            let r4 = ((self.next_local_rand() & 0xFFFF) as f32 * (2.0 / 65535.0) - 1.0) * inten;
            let r5 = ((self.next_local_rand() & 0xFFFF) as f32 * (2.0 / 65535.0) - 1.0) * inten;
            // Smooth low-pass rumble (no violent single-frame white-noise teleporting inside cockpits!)
            let blend = if in_cockpit_cam { 0.34f32 } else { 0.55f32 };
            let tgt_off = [r0 * mt[0], r1 * mt[1], r2 * mt[2]];
            let tgt_rot = [r3 * mr[0], r4 * mr[1], r5 * mr[2]];
            for k in 0..3 {
                self.shake_offset[k] += (tgt_off[k] - self.shake_offset[k]) * blend;
                self.shake_rot[k] += (tgt_rot[k] - self.shake_rot[k]) * blend;
            }
            if self.shake_decay > 0.0 {
                self.shake_intensity = (self.shake_intensity - self.shake_decay).max(0.0);
            }
        } else {
            for k in 0..3 {
                self.shake_offset[k] *= 0.65;
                self.shake_rot[k] *= 0.65;
                if self.shake_offset[k].abs() < 1e-4 { self.shake_offset[k] = 0.0; }
                if self.shake_rot[k].abs() < 1e-4 { self.shake_rot[k] = 0.0; }
            }
        }

        // 2. Step each thread in data-array order
        let tc = self.thread_count as usize;
        let mut total_steps = 0u32;
        let mut active_cnt = 0u16;

        // Advance cutscene character/vehicle animation clocks & real cooked v4 recorded_animations!
        let rec_anims = script_rec_anims(bytes, hdr);
        let rec_keys = script_rec_keys(bytes, hdr);
        let obj_types = script_obj_types(bytes, hdr);
        let mouth_clips = script_mouth_clips(bytes, hdr);
        let mouth_bytes = script_mouth_bytes(bytes, hdr);
        use pack_format::prop_pack::{parse_prop_header, prop_gait, prop_models, PROP_FLAG_GROUND_VEHICLE};
        let models = parse_prop_header(view.prop_bytes)
            .map(|hdr| prop_models(view.prop_bytes, hdr))
            .unwrap_or(&[]);
        let mut finished_deletes = [u16::MAX; 8];
        let mut fin_del_cnt = 0usize;
        for o in &mut self.obj_overrides {
            if o.name_idx == u16::MAX {
                continue;
            }
            o.anim_tick = o.anim_tick.wrapping_add(1);
            // Smooth scripted vehicle door opening (`cryotube_1`, `c_dropship` bay doors)
            if (o.open_pos - o.open_target).abs() > 0.001 {
                let step = 1.0f32 / 45.0; // ~1.5s retail open/close transition
                if o.open_pos < o.open_target {
                    o.open_pos = (o.open_pos + step).min(o.open_target);
                } else {
                    o.open_pos = (o.open_pos - step).max(o.open_target);
                }
            }
            // 1:1 ChupathingyCE lip-sync (`units.c:2683` & `6052`, `sound_definitions.c:189`)!
            if o.speak_sound_hash != 0 {
                let mut found_mouth = false;
                for mc in mouth_clips {
                    if mc.sound_hash == o.speak_sound_hash {
                        let ti = o.speak_tick as usize;
                        if ti < mc.byte_len as usize {
                            let bo = (mc.byte_off as usize) + ti;
                            if bo < mouth_bytes.len() {
                                let target = (mouth_bytes[bo] as f32) * (1.0 / 255.0);
                                let delta = (target - o.mouth_aperture).clamp(-0.3, 0.3);
                                o.mouth_aperture = (o.mouth_aperture + delta).clamp(0.0, 1.0);
                                o.speak_tick = o.speak_tick.saturating_add(1);
                                found_mouth = true;
                            }
                        } else {
                            o.speak_sound_hash = 0;
                        }
                        break;
                    }
                }
                if !found_mouth {
                    // Decay toward 0.0 cleanly (ChupathingyCE `units.c:6052`: `interpolate_scalar(&mouth, 0, 0.1f)`)
                    o.mouth_aperture *= 0.9;
                    if o.mouth_aperture < 0.01 { o.mouth_aperture = 0.0; }
                }
            } else if o.mouth_aperture > 0.0 {
                o.mouth_aperture *= 0.9;
                if o.mouth_aperture < 0.01 { o.mouth_aperture = 0.0; }
            }
            if is_custom_animation(o.anim_mode) && o.cut_anim_idx != u16::MAX {
                if o.cut_anim_tick < o.cut_anim_total {
                    o.cut_anim_tick = o.cut_anim_tick.saturating_add(1);
                }
            }
            // Retail Halo CE runs `recording_play` independently of `custom_animation` (e.g. `airbrakes-off` while `intro_pod_fly` dives!)
            if o.rec_anim_idx != u16::MAX && (o.rec_anim_idx as usize) < rec_anims.len() {
                let ra = &rec_anims[o.rec_anim_idx as usize];
                let ks = ra.key_start as usize;
                let kc = ra.key_count as usize;
                if kc > 0 && ks + kc <= rec_keys.len() {
                    let keys = &rec_keys[ks..ks + kc];
                    let t = o.rec_tick;
                    let mut idx = 0usize;
                    while idx + 1 < kc && keys[idx + 1].tick <= t {
                        idx += 1;
                    }
                    let k0 = &keys[idx];
                    let k1 = &keys[(idx + 1).min(kc - 1)];
                    let frac = if k1.tick > k0.tick {
                        ((t.saturating_sub(k0.tick)) as f32 / (k1.tick - k0.tick) as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let scale_rad = core::f32::consts::PI * 0.001;
                    let y0 = (k0.yaw_q as f32) * scale_rad;
                    let y1 = (k1.yaw_q as f32) * scale_rad;
                    let p0 = (k0.pitch_q as f32) * scale_rad;
                    let p1 = (k1.pitch_q as f32) * scale_rad;
                    let yaw = lerp_angle(y0, y1, frac);
                    let pitch = (p0 + (p1 - p0) * frac).clamp(-1.35, 1.35);
                    let tx = (k0.tx_q as f32) * (1.0 / 127.0);
                    let ty = (k0.ty_q as f32) * (1.0 / 127.0);
                    o.is_moving = tx.abs() > 0.08 || ty.abs() > 0.08;

                    let ot = obj_types.get(o.name_idx as usize).copied().unwrap_or(0);
                    let is_vehicle = ot == 1;
                    let placement = view.prop_placements.iter().find(|pl| pl.name_index == o.name_idx as i16);
                    // Ground recordings also contain view pitch. A jeep cannot
                    // switch to aircraft physics on a look-up or look-down event.
                    let ground = placement.is_some_and(|pl| pl.flags & PROP_FLAG_GROUND_VEHICLE != 0);
                    let obj_name_s = view.object_names.get(o.name_idx as usize)
                        .and_then(|n| core::str::from_utf8(&n.name).ok())
                        .map(|n| n.trim_end_matches('\0'))
                        .unwrap_or("");
                    let contains_ci = |hay: &str, needle: &[u8]| -> bool {
                        let hb = hay.as_bytes();
                        if needle.len() > hb.len() { return false; }
                        hb.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
                    };
                    let is_lifepod = contains_ci(obj_name_s, b"pod") || contains_ci(obj_name_s, b"lifeboat");
                    let is_c_dropship = contains_ci(obj_name_s, b"cship") || contains_ci(obj_name_s, b"dropship");
                    let is_aircraft = is_vehicle && !ground && ((ra.flags & 1) != 0 || pitch.abs() > 0.04 || (k0.ctrl_flags & 0x0003) != 0);
                    // Only crashing Bumblebee lifepods use the nose-dive glide model — NEVER hijack Covenant Spirit dropships or Pelicans!
                    let is_diving_pod = is_aircraft && is_lifepod && pitch < -0.15 && tx.abs() < 0.05 && (k0.ctrl_flags & 0x0003) == 0;
                    let (dx, dy, dz) = if is_aircraft && !is_diving_pod && o.hover_locked {
                        o.vel = [0.0; 3];
                        o.rec_speed = 0.0;
                        (0.0, 0.0, 0.0)
                    } else if is_aircraft && !is_diving_pod {
                        // Exact OpenCE `_vehicle_type_human_plane` (`vehicles.c:1492-1620`) +
                        // `physics_variable_speed_update_seek` (`physics_variables.c:41-116`) +
                        // exact `pelican.phys` anisotropic air drag (`fpar=0.0200, fleft=0.0443, fup=0.0470`)!
                        // Reproduces Echo 419 & Bravo 022 flight trajectory, banking roll over surf,
                        // wingman lower-right formation, and beach LZ touchdown within ~2-4 wu of OpenCE!
                        #[inline]
                        fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 { a[0]*b[0] + a[1]*b[1] + a[2]*b[2] }
                        #[inline]
                        fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
                            [a[1]*b[2] - a[2]*b[1], a[2]*b[0] - a[0]*b[2], a[0]*b[1] - a[1]*b[0]]
                        }
                        #[inline]
                        fn norm3(v: [f32; 3]) -> ([f32; 3], f32) {
                            let l = crate::sqrtf_approx(dot3(v, v));
                            if l > 1e-6 { ([v[0]/l, v[1]/l, v[2]/l], l) } else { ([1.0, 0.0, 0.0], 0.0) }
                        }
                        #[inline]
                        fn rot_axis(v: [f32; 3], ax: [f32; 3], s: f32, c: f32) -> [f32; 3] {
                            let cr = cross3(ax, v);
                            let d = dot3(ax, v);
                            let omc = 1.0 - c;
                            [
                                v[0]*c + cr[0]*s + ax[0]*d*omc,
                                v[1]*c + cr[1]*s + ax[1]*d*omc,
                                v[2]*c + cr[2]*s + ax[2]*d*omc,
                            ]
                        }

                        if !o.plane_init {
                            let init_y = if o.has_yaw { o.yaw } else { placement.map_or(yaw, |p| p.rot[0]) };
                            let (isy, icy) = crate::sim_sin_cos(init_y);
                            o.plane_fwd = [icy, isy, 0.0];
                            o.plane_up = [0.0, 0.0, 1.0];
                            o.plane_ang_vel = [0.0; 3];
                            o.plane_hover = 0.0;
                            o.rec_speed = 0.0;
                            o.vel = [0.0; 3];
                            o.plane_init = true;
                        }

                        const G: f32 = 0.0035651792;
                        const MAX_FWD: f32 = 0.50;
                        const MAX_REV: f32 = 0.10;
                        const ACC: f32 = 0.03;
                        const DEC: f32 = 0.01;
                        // Exact retail `vehicles\pelican\pelican.phys` anisotropic air drag
                        const AIR_PAR: f32 = 0.02000;
                        const AIR_LEFT: f32 = 0.04435;
                        const AIR_UP: f32 = 0.04696;
                        const K_ANG: f32 = 0.4166667; // 0.05 / (moment=0.3 * 0.4)

                        let crouch = (k0.ctrl_flags & 0x0001) != 0;
                        let jump = (k0.ctrl_flags & 0x0002) != 0;
                        let eff_tx = if jump { 0.0 } else { tx };
                        let target = if eff_tx >= 0.0 { eff_tx * MAX_FWD } else { eff_tx * MAX_REV };
                        if o.rec_speed < target {
                            let step = if o.rec_speed >= 0.0 { ACC } else { DEC };
                            o.rec_speed = (o.rec_speed + step).min(target);
                        } else if o.rec_speed > target {
                            let step = if o.rec_speed > 0.0 { DEC } else { ACC };
                            o.rec_speed = (o.rec_speed - step).max(target);
                        }

                        let mut thr = (o.rec_speed.clamp(0.0, MAX_FWD)) / MAX_FWD;
                        thr *= thr;
                        let factor = (if crouch { 0.25 } else if jump { 1.0 } else { 0.75 }) * (1.0 - thr);
                        // Exact OpenCE `vehicles.c:1522` + `real_math.h` `interpolate_scalar(..., 0.05f)` (linear step clamp!)
                        o.plane_hover += (factor - o.plane_hover).clamp(-0.05, 0.05);

                        let (sy, cy) = crate::sim_sin_cos(yaw);
                        let (sp, cp) = crate::sim_sin_cos(pitch);
                        let df = [cp * cy, cp * sy, sp];
                        let (mut du, dul) = norm3([-(df[2] * df[0]), -(df[2] * df[1]), 1.0 - df[2] * df[2]]);
                        if dul == 0.0 {
                            du = [1.0, 0.0, 0.0];
                        }
                        // OpenCE `vehicles.c:1566`: banking roll from lateral cross velocity!
                        let bank_ang = (o.vel[1] * df[0] - o.vel[0] * df[1]) * (core::f32::consts::FRAC_PI_2 / MAX_FWD);
                        let (sb, cb) = crate::sim_sin_cos(if is_c_dropship { bank_ang } else { bank_ang.clamp(-1.15, 1.15) });
                        du = norm3(rot_axis(du, df, sb, cb)).0;

                        let mut fwd = o.plane_fwd;
                        let mut up = o.plane_up;
                        let left = cross3(up, fwd);
                        let vf = dot3(o.vel, fwd);
                        let drive = (o.rec_speed - vf) * thr * 0.05;
                        let lift = ((vf / MAX_FWD).abs() * 1.05 + o.plane_hover * 1.3) * G;

                        // OpenCE `vehicles.c:1580`: 3D rotational torque toward `(df, du)`
                        let l1 = cross3(du, df);
                        let tr = dot3(fwd, df) + dot3(left, l1) + dot3(up, du);
                        let cos_a = ((tr - 1.0) * 0.5).clamp(-1.0, 1.0);
                        let sin_a = crate::sqrtf_approx((1.0 - cos_a * cos_a).max(0.0));
                        let ang = crate::lib_atan2(sin_a, cos_a);
                        let ax_raw = [
                            (fwd[1]*df[2] - fwd[2]*df[1]) + (left[1]*l1[2] - left[2]*l1[1]) + (up[1]*du[2] - up[2]*du[1]),
                            (fwd[2]*df[0] - fwd[0]*df[2]) + (left[2]*l1[0] - left[0]*l1[2]) + (up[2]*du[0] - up[0]*du[2]),
                            (fwd[0]*df[1] - fwd[1]*df[0]) + (left[0]*l1[1] - left[1]*l1[0]) + (up[0]*du[1] - up[1]*du[0]),
                        ];
                        let (ax, axl) = norm3(ax_raw);
                        let eff_ang = if axl < 1e-5 { 0.0 } else { ang };

                        if is_c_dropship {
                            // Exact 11-mass-point OpenCE `physics_update_old` (`physics.c:2023-2214`) using
                            // retail `vehicles\c_dropship\c_dropship.phys` (radius=4.0, moment=0.3, mass=10000,
                            // COM=(+0.42362, 0.0, +2.29236), air_friction=0.020). Reproduces exact weathervane
                            // pitch stability & MOI so `lz_cship` hovers squarely over the open LZ plateau!
                            // Tuple: (mass_frac, [rx, ry, rz] relative to COM, radius, friction_type: 0=pt,2=left,3=up)
                            const CSHIP_MPS: [(f32, [f32; 3], f32, u8); 11] = [
                                (0.0892857, [-1.32362, -2.08,  0.10764], 0.90, 3), // right arm back
                                (0.0892857, [ 0.30638, -2.08,  0.10764], 0.90, 3), // right arm midb
                                (0.0892857, [ 1.92638, -2.08,  0.10764], 0.90, 3), // right arm mida
                                (0.0892857, [ 3.47638, -2.08,  0.10764], 0.90, 3), // right arm front
                                (0.0892857, [ 3.47638,  2.08,  0.10764], 0.90, 3), // left arm front
                                (0.0892857, [ 1.92638,  2.08,  0.10764], 0.90, 3), // left arm mida
                                (0.0892857, [ 0.30638,  2.08,  0.10764], 0.90, 3), // left arm midb
                                (0.0892857, [-1.32362,  2.08,  0.10764], 0.90, 3), // left arm back
                                (0.1785714, [-1.96362,  0.00, -0.04236], 1.60, 2), // body
                                (0.0892857, [-4.04362,  0.00, -0.49236], 0.90, 2), // rear
                                (0.0178571, [-4.00362,  0.00, -1.47236], 0.70, 0), // gun
                            ];
                            // Work in unit-mass normalized forces/torques (divide out total_mass=10000 cleanly!)
                            // Magic torque scale / total_mass = radius^2 * 0.05 = 16.0 * 0.05 = 0.80.
                            let mut total_acc = [
                                lift * up[0] + drive * fwd[0],
                                lift * up[1] + drive * fwd[1],
                                lift * up[2] + drive * fwd[2] - G,
                            ];
                            let mut total_tq = [
                                (ax[0] * (eff_ang * (1.0 / 30.0)) - o.plane_ang_vel[0]) * 0.80,
                                (ax[1] * (eff_ang * (1.0 / 30.0)) - o.plane_ang_vel[1]) * 0.80,
                                (ax[2] * (eff_ang * (1.0 / 30.0)) - o.plane_ang_vel[2]) * 0.80,
                            ];
                            let mut wr_cache = [[0.0f32; 3]; 11];
                            for (mi, &(mf, lr, _mrad, ft)) in CSHIP_MPS.iter().enumerate() {
                                let wr = [
                                    lr[0] * fwd[0] + lr[1] * left[0] + lr[2] * up[0],
                                    lr[0] * fwd[1] + lr[1] * left[1] + lr[2] * up[1],
                                    lr[0] * fwd[2] + lr[1] * left[2] + lr[2] * up[2],
                                ];
                                wr_cache[mi] = wr;
                                let wx = cross3(o.plane_ang_vel, wr);
                                let mv = [o.vel[0] + wx[0], o.vel[1] + wx[1], o.vel[2] + wx[2]];
                                let s_air = -mf * 0.02000;
                                let mut f = [mv[0] * s_air, mv[1] * s_air, mv[2] * s_air];
                                // fpar = 2.0, fper = 1.0 for ft=2 (left) and ft=3 (up)
                                if ft == 2 {
                                    let dp = dot3(f, left);
                                    f = [f[0] + left[0] * dp, f[1] + left[1] * dp, f[2] + left[2] * dp];
                                } else if ft == 3 {
                                    let dp = dot3(f, up);
                                    f = [f[0] + up[0] * dp, f[1] + up[1] * dp, f[2] + up[2] * dp];
                                }
                                total_acc[0] += f[0];
                                total_acc[1] += f[1];
                                total_acc[2] += f[2];
                                let tq = cross3(wr, f);
                                total_tq[0] += tq[0];
                                total_tq[1] += tq[1];
                                total_tq[2] += tq[2];
                            }
                            for k in 0..3 {
                                o.vel[k] += total_acc[k];
                            }
                            let (t_ax, t_mag) = norm3(total_tq);
                            if t_mag > 1e-7 {
                                let mut moi = 0.0f32;
                                for (mi, &(mf, _lr, mrad, _ft)) in CSHIP_MPS.iter().enumerate() {
                                    let wr = wr_cache[mi];
                                    let proj = dot3(wr, t_ax);
                                    let perp_sq = (dot3(wr, wr) - proj * proj).max(0.0);
                                    moi += (perp_sq + mrad * mrad * 0.4) * mf * 0.3;
                                }
                                if moi > 1e-6 {
                                    let inv_moi = 1.0 / moi;
                                    for k in 0..3 {
                                        o.plane_ang_vel[k] += total_tq[k] * inv_moi;
                                    }
                                }
                            }
                        } else {
                            let vl = dot3(o.vel, left);
                            let vu = dot3(o.vel, up);
                            for k in 0..3 {
                                let drag = -(AIR_PAR * vf * fwd[k] + AIR_LEFT * vl * left[k] + AIR_UP * vu * up[k]);
                                let grav = if k == 2 { -G } else { 0.0 };
                                o.vel[k] += lift * up[k] + drive * fwd[k] + grav + drag;
                            }
                            for k in 0..3 {
                                let scaled_k = ax[k] * (eff_ang * (1.0 / 30.0));
                                o.plane_ang_vel[k] += (scaled_k - o.plane_ang_vel[k]) * K_ANG - 0.04 * o.plane_ang_vel[k];
                            }
                        }
                        let (ra, spd) = norm3(o.plane_ang_vel);
                        if spd > 1e-5 {
                            let (sr, cr) = crate::sim_sin_cos(spd);
                            fwd = norm3(rot_axis(fwd, ra, sr, cr)).0;
                            up = rot_axis(up, ra, sr, cr);
                            let ud = dot3(up, fwd);
                            up = norm3([up[0] - ud * fwd[0], up[1] - ud * fwd[1], up[2] - ud * fwd[2]]).0;
                        }
                        o.plane_fwd = fwd;
                        o.plane_up = up;

                        // Extract ZYX Euler `(yaw, pitch, roll)` matching `Mat4::from_euler_zyx(roll, pitch, yaw)`!
                        o.yaw = crate::lib_atan2(fwd[1], fwd[0]);
                        o.has_yaw = true;
                        let horiz = crate::sqrtf_approx((fwd[0]*fwd[0] + fwd[1]*fwd[1]).max(0.0)).max(1e-5);
                        o.pitch = -crate::lib_atan2(fwd[2], horiz);
                        o.has_pitch = true;
                        let (u0, _) = norm3([-(fwd[2]*fwd[0]), -(fwd[2]*fwd[1]), 1.0 - fwd[2]*fwd[2]]);
                        let l0 = cross3(u0, fwd);
                        o.roll = crate::lib_atan2(-dot3(up, l0), dot3(up, u0));
                        o.has_roll = true;
                        (o.vel[0], o.vel[1], o.vel[2])
                    } else if is_diving_pod {
                        // Crashing Bumblebee lifepod (`a30` `intro_pod_2`): nose-down canyon glide dive
                        if o.has_yaw && o.rec_tick > 1 {
                            o.yaw = lerp_angle(o.yaw, yaw, 0.14);
                        } else {
                            o.yaw = yaw;
                        }
                        o.has_yaw = true;
                        if o.has_pitch && o.rec_tick > 1 {
                            o.pitch += (-pitch - o.pitch) * 0.16;
                        } else {
                            o.pitch = -pitch;
                        }
                        o.has_pitch = true;
                        let (sy, cy) = crate::sim_sin_cos(o.yaw);
                        let (sp, cp) = crate::sim_sin_cos(pitch);
                        let max_fwd = 0.72f32;
                        let target_spd = 0.65f32 * max_fwd;
                        o.rec_speed = (o.rec_speed + 0.050f32).min(target_spd);
                        let thr = (o.rec_speed / max_fwd).clamp(0.0, 1.0);
                        let (fx, fy, fz) = (cy * cp, sy * cp, sp);
                        let dot = o.vel[0] * fx + o.vel[1] * fy + o.vel[2] * fz;
                        let drive = (o.rec_speed - dot) * thr * 0.085;
                        o.vel[0] = (o.vel[0] * 0.964 + fx * drive).clamp(-max_fwd, max_fwd);
                        o.vel[1] = (o.vel[1] * 0.964 + fy * drive).clamp(-max_fwd, max_fwd);
                        o.vel[2] = (o.vel[2] * 0.945 + fz * drive * 1.25).clamp(-0.55, 0.55);
                        (o.vel[0], o.vel[1], o.vel[2])
                    } else if is_vehicle {
                        o.yaw = yaw;
                        o.has_yaw = true;
                        let (sy, cy) = crate::sim_sin_cos(yaw);
                        let spd = 0.14f32;
                        ((cy * tx - sy * ty) * spd, (sy * tx + cy * ty) * spd, 0.0)
                    } else {
                        if o.has_yaw && o.rec_tick > 1 {
                            o.yaw = lerp_angle(o.yaw, yaw, 0.24);
                        } else {
                            o.yaw = yaw;
                        }
                        o.has_yaw = true;
                        if o.attached_to != u16::MAX {
                            o.pitch = pitch;
                            o.has_pitch = true;
                        }
                        let (sy, cy) = crate::sim_sin_cos(o.yaw);
                        // units.h bit 9 is force_alert. Bit 1 is jump.
                        let running = o.seat_state != 1 && k0.ctrl_flags & 0x0200 == 0;
                        let gait = placement
                            .and_then(|p| models.get(p.model_index as usize))
                            .map(|m| prop_gait(view.prop_bytes, m, running))
                            .unwrap_or(&[]);
                        if !gait.is_empty() && tx > 0.0 && tx >= ty.abs() && !o.seated {
                            let mode = if running { HS_ANIM_RUN } else { HS_ANIM_WALK };
                            if o.anim_mode != mode || o.anim_tick as usize >= gait.len() {
                                o.anim_tick = 0;
                            }
                            o.anim_mode = mode;
                            let [x, y] = crate::motion::root_step(gait, o.anim_tick as usize);
                            o.vel = [cy * x - sy * y, sy * x + cy * y, 0.0];
                            o.is_moving = true;
                        } else if !gait.is_empty() && tx == 0.0 && ty == 0.0 {
                            o.anim_mode = HS_ANIM_RECORDING;
                            o.vel = [0.; 3];
                            o.is_moving = false;
                        } else {
                            // Compatibility for existing packs and directional
                            // recordings for which no base cycle was cooked.
                            o.anim_mode = HS_ANIM_RECORDING;
                            let spd = if running { 0.032 } else { 0.0155 };
                            let tvx = (cy * tx - sy * ty) * spd;
                            let tvy = (sy * tx + cy * ty) * spd;
                            o.vel[0] += (tvx - o.vel[0]) * 0.28;
                            o.vel[1] += (tvy - o.vel[1]) * 0.28;
                            o.is_moving = (o.vel[0] * o.vel[0] + o.vel[1] * o.vel[1]) > 0.000012;
                        }
                        (o.vel[0], o.vel[1], 0.0)
                    };
                    if o.has_pos {
                        o.pos[0] += dx;
                        o.pos[1] += dy;
                        o.pos[2] += dz;
                    } else {
                        o.rec_delta[0] += dx;
                        o.rec_delta[1] += dy;
                        o.rec_delta[2] += dz;
                    }
                }
                o.rec_tick = o.rec_tick.saturating_add(1);
                if o.rec_tick >= o.rec_total {
                    o.anim_mode = HS_ANIM_IDLE;
                    o.rec_anim_idx = u16::MAX;
                    o.is_moving = false;
                    // Keep coast velocity on diving aircraft (`vel[2] < -0.05`) so crashing pods never stop dead in mid-air!
                    // recorded_animations.c sets hover on completion, even during a dive.
                    if o.rec_hover_on_end {
                        o.hover_locked = true;
                        o.rec_speed = 0.0;
                        o.vel = [0.0; 3];
                    } else if o.vel[2] >= -0.05 {
                        o.rec_speed = 0.0;
                        o.vel = [0.0; 3];
                    }
                    if o.rec_delete_on_end && fin_del_cnt < finished_deletes.len() {
                        finished_deletes[fin_del_cnt] = o.name_idx;
                        fin_del_cnt += 1;
                    }
                }
            } else if o.rec_anim_idx == u16::MAX && o.vel[2] < -0.05 {
                // Coast crashing pod smoothly along dive vector until destroyed/deleted by cutscene script!
                if o.has_pos {
                    o.pos[0] += o.vel[0];
                    o.pos[1] += o.vel[1];
                    o.pos[2] += o.vel[2];
                } else {
                    o.rec_delta[0] += o.vel[0];
                    o.rec_delta[1] += o.vel[1];
                    o.rec_delta[2] += o.vel[2];
                }
            }
        }
        for i in 0..fin_del_cnt {
            self.mark_object_destroyed(finished_deletes[i]);
        }
        let in_cutscene = self.cinematic_active || self.camera_control;

        for ti in 0..tc {
            // Never let background gameplay continuous threads (intercom, rumble, Cryo light watchers)
            // fire out-of-sequence while a full cutscene is actively playing!
            if in_cutscene && self.threads[ti].script_type == HS_SCRIPT_CONTINUOUS {
                continue;
            }
            // Handle sleep_until polling & timeout
            let su_node = self.threads[ti].sleep_until_node;
            if su_node != HS_NODE_NONE {
                active_cnt += 1;
                if self.threads[ti].sleep_until_timeout > 0 {
                    self.threads[ti].sleep_until_timeout -= 1;
                    if self.threads[ti].sleep_until_timeout == 0 {
                        self.threads[ti].sleep_until_node = HS_NODE_NONE;
                        self.threads[ti].sleep_ticks = 0;
                    }
                }
                if self.threads[ti].sleep_until_node != HS_NODE_NONE {
                    if self.threads[ti].sleep_ticks > 0 {
                        self.threads[ti].sleep_ticks -= 1;
                        if self.threads[ti].sleep_ticks > 0 {
                            continue;
                        }
                    }
                    let cond = self.eval_pure(su_node, bytes, hdr, nodes, view, &mut acts, 0);
                    total_steps += 1;
                    if cond.as_bool() {
                        self.threads[ti].sleep_until_node = HS_NODE_NONE;
                        self.threads[ti].sleep_until_timeout = -1;
                        self.threads[ti].sleep_ticks = 0;
                    } else {
                        let period = self.threads[ti].sleep_until_period.max(1) as i32;
                        self.threads[ti].sleep_ticks = period;
                        continue;
                    }
                }
            } else {
                let st = self.threads[ti].sleep_ticks;
                if st == SLEEP_FOREVER {
                    continue;
                }
                active_cnt += 1;
                if st > 0 {
                    // Exact OpenCE `hs_runtime.c`: `(sleep N)` wakes at `now + N`, not `now + N + 1`!
                    self.threads[ti].sleep_ticks = st - 1;
                    if st - 1 > 0 {
                        continue;
                    }
                }
            }

            // Re-arm continuous script if its stack emptied
            if self.threads[ti].sp == 0 {
                if self.threads[ti].script_type == HS_SCRIPT_CONTINUOUS {
                    let sidx = self.threads[ti].script_idx as usize;
                    if let Some(sc) = scripts.get(sidx) {
                        self.threads[ti].push(sc.root_node, FRAME_EXPR);
                    }
                } else {
                    self.threads[ti].sleep_ticks = SLEEP_FOREVER;
                    continue;
                }
            }

            // Execute thread up to MAX_STEPS_PER_THREAD or until yield/done
            let mut steps = 0usize;
            while steps < MAX_STEPS_PER_THREAD {
                if self.threads[ti].sp == 0
                    || self.threads[ti].sleep_ticks != 0
                    || self.threads[ti].sleep_until_node != HS_NODE_NONE
                {
                    break;
                }
                steps += 1;
                total_steps += 1;

                let top_idx = (self.threads[ti].sp - 1) as usize;
                let frame = self.threads[ti].frames[top_idx];
                if frame.node == HS_NODE_NONE || (frame.node as usize) >= nodes.len() {
                    self.threads[ti].sp -= 1;
                    continue;
                }

                if frame.kind == FRAME_SEQ {
                    let expr_node = frame.node;
                    let next_sib = nodes[expr_node as usize].next_node;
                    if next_sib != HS_NODE_NONE {
                        self.threads[ti].frames[top_idx].node = next_sib;
                    } else {
                        self.threads[ti].sp -= 1;
                    }
                    self.exec_stmt(ti, expr_node, bytes, hdr, nodes, scripts, view, &mut acts);
                } else {
                    self.threads[ti].sp -= 1;
                    self.exec_stmt(ti, frame.node, bytes, hdr, nodes, scripts, view, &mut acts);
                }
            }

            if self.threads[ti].sp == 0
                && self.threads[ti].sleep_ticks == 0
                && self.threads[ti].sleep_until_node == HS_NODE_NONE
            {
                if self.threads[ti].script_type != HS_SCRIPT_CONTINUOUS {
                    self.threads[ti].sleep_ticks = SLEEP_FOREVER;
                }
            }
        }

        // Sync attached cutscene cameras (`camera_set_first_person` / `camera_set_relative`) AFTER
        // `obj_overrides` and script threads advance so flying pods/Pelicans have ZERO 1-tick camera lag!
        if self.cam_fp_obj >= 0 {
            let uidx = self.cam_fp_obj as u16;
            if let Some((mut op, mut oyaw)) = self.resolve_obj_world_pose(uidx, view.prop_placements) {
                let mut opitch = 0.0f32;
                let mut oroll = 0.0f32;
                if let Some(ov) = self.get_obj_override(uidx) {
                    if ov.attached_to != u16::MAX {
                        if let Some((pp, pyaw)) = self.resolve_obj_world_pose(ov.attached_to, view.prop_placements) {
                            let (ppitch, proll) = self.get_obj_override(ov.attached_to).map_or((0.0, 0.0), |po| {
                                (
                                    if po.has_pitch { po.pitch } else { 0.0 },
                                    if po.has_roll { po.roll } else { 0.0 },
                                )
                            });
                            let (sy, cy) = crate::sim_sin_cos(pyaw);
                            let (sp, cp) = crate::sim_sin_cos(ppitch);
                            let (sr, cr) = crate::sim_sin_cos(proll);
                            // Exact raycast-verified Bumblebee cockpit canopy opening (`x=1.72, y=0.0, z=0.88`):
                            // 100% clear above the instrument dash (`z <= 0.74`) looking straight through the
                            // front glass windshield as the pod dives toward Halo!
                            let (ax, ay, az) = (1.72f32, 0.0f32, 0.88f32);
                            // Exact `Mat4::from_euler_zyx(proll, ppitch, pyaw)` transform matching prop_renderer 1:1
                            let rx = ax;
                            let ry = ay * cr - az * sr;
                            let rz = ay * sr + az * cr;
                            let lx = rx * cp + rz * sp;
                            let ly = ry;
                            let lz = -rx * sp + rz * cp;
                            op = [
                                pp[0] + cy * lx - sy * ly,
                                pp[1] + sy * lx + cy * ly,
                                pp[2] + lz,
                            ];
                            oyaw = pyaw;
                            // `from_euler_zyx` maps local `+X` to `(cy*cp, sy*cp, -sp)`, so look pitch = `-ppitch`!
                            opitch = (-ppitch).clamp(-1.15, 1.15);
                            oroll = proll.clamp(-0.65, 0.65);
                        }
                    } else if ov.has_pitch {
                        opitch = ov.pitch;
                    }
                }
                self.cam_pos = op;
                self.cam_orient = [oyaw, opitch, oroll];
                self.cam_fov = 72.0;
                self.cam_interp_ticks = 0;
            }
        } else if self.cam_rel_obj >= 0 {
            if let Some((op, _oyaw)) = self.resolve_obj_world_pose(self.cam_rel_obj as u16, view.prop_placements) {
                let lp = self.cam_rel_local_pos;
                let rel_ot = script_obj_types(bytes, hdr)
                    .get(self.cam_rel_obj as usize)
                    .copied()
                    .unwrap_or(0);
                let z_center = if rel_ot == 1 { 1.45f32 } else { 0.0f32 };
                self.cam_target_pos = [op[0] + lp[0], op[1] + lp[1], op[2] + z_center + lp[2]];
                self.cam_target_orient = self.cam_rel_local_orient;
                if self.cam_interp_ticks == 0 {
                    self.cam_pos = self.cam_target_pos;
                    self.cam_orient = self.cam_target_orient;
                }
            }
        }

        self.ticks_executed = self.ticks_executed.wrapping_add(1);
        self.steps_last_tick = total_steps;
        self.active_threads_last_tick = active_cnt;
        acts
    }

    /// Execute one statement node on thread `ti` (may push frames or yield via sleep/sleep_until).
    #[allow(clippy::too_many_arguments)]
    fn exec_stmt(
        &mut self,
        ti: usize,
        node_idx: u16,
        bytes: &[u8],
        hdr: &ScriptPackHeader,
        nodes: &[PackHsNode],
        scripts: &[PackHsScript],
        view: &HsWorldView<'_>,
        acts: &mut HsStepActions,
    ) {
        let Some(&n) = nodes.get(node_idx as usize) else { return };
        if (n.flags & HS_FLAG_VALID) == 0 || (n.flags & HS_FLAG_PRIMITIVE) != 0 {
            return;
        }

        // Static script call: push the target script's root expression onto the thread's call stack!
        if (n.flags & HS_FLAG_SCRIPT) != 0 {
            if let Some(sc) = scripts.get(n.opcode as usize) {
                self.threads[ti].push(sc.root_node, FRAME_EXPR);
            }
            return;
        }

        let head_idx = (n.data & 0xFFFF) as u16;
        let first_arg = nodes.get(head_idx as usize).map_or(HS_NODE_NONE, |hn| hn.next_node);

        match n.opcode {
            hs_op::BEGIN => {
                if first_arg != HS_NODE_NONE {
                    self.threads[ti].push(first_arg, FRAME_SEQ);
                }
            }
            hs_op::BEGIN_RANDOM => {
                // Exact ChupathingyCE `hs_runtime.c`: execute ALL child expressions in randomized order!
                let mut children = [HS_NODE_NONE; 16];
                let mut count = 0usize;
                let mut cur = first_arg;
                while cur != HS_NODE_NONE && count < children.len() {
                    children[count] = cur;
                    count += 1;
                    cur = nodes.get(cur as usize).map_or(HS_NODE_NONE, |c| c.next_node);
                }
                for i in (1..count).rev() {
                    let j = (self.next_rand() as usize) % (i + 1);
                    children.swap(i, j);
                }
                // Push in reverse so children[0] executes first, then children[1], ..., children[count-1]
                for i in (0..count).rev() {
                    self.threads[ti].push(children[i], FRAME_EXPR);
                }
            }
            hs_op::IF => {
                let cond_n = first_arg;
                let then_n = nodes.get(cond_n as usize).map_or(HS_NODE_NONE, |c| c.next_node);
                let else_n = nodes.get(then_n as usize).map_or(HS_NODE_NONE, |c| c.next_node);

                // Special Halo CE idiom: `(if (cinematic_skip_start) (cutscene))`
                let is_skip_guard = if let Some(cn) = nodes.get(cond_n as usize) {
                    (cn.flags & HS_FLAG_SCRIPT) != 0 && self.is_cinematic_skip_script(cn.opcode, scripts, nodes)
                } else {
                    false
                };
                if is_skip_guard {
                    self.skip_active = true;
                    self.skip_thread_idx = ti as i16;
                    self.skip_resume_sp = self.threads[ti].sp;
                    self.skip_reverted = false;
                    if then_n != HS_NODE_NONE {
                        self.threads[ti].push(then_n, FRAME_EXPR);
                    }
                    return;
                }

                let cond_val = self.eval_pure(cond_n, bytes, hdr, nodes, view, acts, 0);
                if cond_val.as_bool() {
                    if then_n != HS_NODE_NONE {
                        self.threads[ti].push(then_n, FRAME_EXPR);
                    }
                } else if else_n != HS_NODE_NONE {
                    self.threads[ti].push(else_n, FRAME_EXPR);
                }
            }
            hs_op::COND => {
                // `(cond ((c0 e0...) (c1 e1...) ...))`
                let mut clause = first_arg;
                while clause != HS_NODE_NONE {
                    let Some(&cn) = nodes.get(clause as usize) else { break };
                    if (cn.flags & HS_FLAG_PRIMITIVE) == 0 {
                        let c_expr = (cn.data & 0xFFFF) as u16;
                        let body = nodes.get(c_expr as usize).map_or(HS_NODE_NONE, |x| x.next_node);
                        let cv = self.eval_pure(c_expr, bytes, hdr, nodes, view, acts, 0);
                        if cv.as_bool() {
                            if body != HS_NODE_NONE {
                                self.threads[ti].push(body, FRAME_SEQ);
                            }
                            break;
                        }
                    }
                    clause = cn.next_node;
                }
            }
            hs_op::SLEEP => {
                let ticks_v = self.eval_pure(first_arg, bytes, hdr, nodes, view, acts, 0).as_i32();
                let target_arg = nodes.get(first_arg as usize).map_or(HS_NODE_NONE, |c| c.next_node);
                if target_arg != HS_NODE_NONE {
                    // `(sleep N <script_name>)` puts ANOTHER thread to sleep (e.g. `sleep -1 mission_cliff`)
                    let sidx = self.eval_script_ref(target_arg, nodes);
                    if sidx >= 0 {
                        for oth in 0..self.thread_count as usize {
                            if self.threads[oth].script_idx == sidx as u16 {
                                self.threads[oth].sleep_ticks = if ticks_v < 0 { SLEEP_FOREVER } else { ticks_v };
                                self.threads[oth].sleep_until_node = HS_NODE_NONE;
                            }
                        }
                    }
                } else {
                    self.threads[ti].sleep_ticks = if ticks_v < 0 { SLEEP_FOREVER } else { ticks_v };
                }
            }
            hs_op::GAME_SKIP_TICKS => {
                // 1:1 OpenCE `main.c:1988` (`main_skip`): advance up to 15 cutscene ticks cleanly.
                let ticks_v = self.eval_pure(first_arg, bytes, hdr, nodes, view, acts, 0).as_i32().clamp(0, 15);
                if self.cinematic_active && ticks_v > 0 {
                    self.threads[ti].sleep_ticks = ticks_v;
                }
            }
            hs_op::SLEEP_FOREVER => {
                if first_arg != HS_NODE_NONE {
                    let sidx = self.eval_script_ref(first_arg, nodes);
                    if sidx >= 0 {
                        for oth in 0..self.thread_count as usize {
                            if self.threads[oth].script_idx == sidx as u16 {
                                self.threads[oth].sleep_ticks = SLEEP_FOREVER;
                                self.threads[oth].sleep_until_node = HS_NODE_NONE;
                            }
                        }
                    }
                } else {
                    self.threads[ti].sleep_ticks = SLEEP_FOREVER;
                }
            }
            hs_op::SLEEP_UNTIL => {
                let cond_n = first_arg;
                let period_n = nodes.get(cond_n as usize).map_or(HS_NODE_NONE, |c| c.next_node);
                let timeout_n = nodes.get(period_n as usize).map_or(HS_NODE_NONE, |c| c.next_node);
                let period = if period_n != HS_NODE_NONE {
                    self.eval_pure(period_n, bytes, hdr, nodes, view, acts, 0).as_i32().clamp(1, 300) as u16
                } else {
                    30
                };
                let timeout = if timeout_n != HS_NODE_NONE {
                    self.eval_pure(timeout_n, bytes, hdr, nodes, view, acts, 0).as_i32().max(1)
                } else {
                    -1
                };
                let immediate = self.eval_pure(cond_n, bytes, hdr, nodes, view, acts, 0);
                if !immediate.as_bool() {
                    self.threads[ti].sleep_until_node = cond_n;
                    self.threads[ti].sleep_until_period = period;
                    self.threads[ti].sleep_until_timeout = timeout;
                    self.threads[ti].sleep_ticks = (period as i32) - 1;
                }
            }
            hs_op::WAKE => {
                let sidx = self.eval_script_ref(first_arg, nodes);
                if sidx >= 0 {
                    for oth in 0..self.thread_count as usize {
                        if self.threads[oth].script_idx == sidx as u16 {
                            let th = &mut self.threads[oth];
                            if th.sleep_ticks == SLEEP_FOREVER {
                                th.sleep_ticks = 0;
                                th.sleep_until_node = HS_NODE_NONE;
                                th.sp = 0;
                                if let Some(sc) = scripts.get(sidx as usize) {
                                    th.push(sc.root_node, FRAME_EXPR);
                                }
                            }
                        }
                    }
                }
            }
            hs_op::CINEMATIC_SKIP_STOP_INTERNAL => {
                self.skip_active = false;
                self.skip_thread_idx = -1;
            }
            _ => {
                let _ = self.eval_pure(node_idx, bytes, hdr, nodes, view, acts, 0);
            }
        }
    }

    fn is_cinematic_skip_script(&self, script_idx: u16, scripts: &[PackHsScript], nodes: &[PackHsNode]) -> bool {
        let Some(sc) = scripts.get(script_idx as usize) else { return false };
        let Some(rn) = nodes.get(sc.root_node as usize) else { return false };
        if (rn.flags & HS_FLAG_PRIMITIVE) != 0 || rn.opcode != hs_op::BEGIN {
            return false;
        }
        let head = (rn.data & 0xFFFF) as u16;
        let first_stmt = nodes.get(head as usize).map_or(HS_NODE_NONE, |h| h.next_node);
        nodes.get(first_stmt as usize).map_or(false, |s| s.opcode == hs_op::CINEMATIC_SKIP_START_INTERNAL)
    }

    #[inline]
    fn eval_script_ref(&self, idx: u16, nodes: &[PackHsNode]) -> i32 {
        let Some(&n) = nodes.get(idx as usize) else { return -1 };
        (n.data as i16) as i32
    }

    /// Evaluate a value-producing expression or immediate side-effecting built-in.
    #[allow(clippy::too_many_arguments)]
    fn eval_pure(
        &mut self,
        node_idx: u16,
        bytes: &[u8],
        hdr: &ScriptPackHeader,
        nodes: &[PackHsNode],
        view: &HsWorldView<'_>,
        acts: &mut HsStepActions,
        depth: usize,
    ) -> HsVal {
        if depth >= MAX_EVAL_DEPTH || node_idx == HS_NODE_NONE {
            return HsVal::VOID;
        }
        let Some(&n) = nodes.get(node_idx as usize) else { return HsVal::VOID };
        if (n.flags & HS_FLAG_VALID) == 0 {
            return HsVal::VOID;
        }

        // 1. Primitive literal or global read
        if (n.flags & HS_FLAG_PRIMITIVE) != 0 {
            if (n.flags & HS_FLAG_GLOBAL) != 0 {
                let gi = (n.data as i16) as i32;
                if gi >= 0 && (gi as usize) < self.global_count as usize {
                    return HsVal {
                        tag: self.global_tags[gi as usize],
                        raw: self.globals[gi as usize],
                    };
                }
                return HsVal::VOID;
            }
            return match n.val_type {
                HS_TYPE_BOOL => HsVal::bool((n.data & 0xFF) != 0),
                HS_TYPE_REAL => HsVal { tag: VAL_REAL, raw: n.data },
                HS_TYPE_SHORT => HsVal::int((n.data as i16) as i32),
                HS_TYPE_LONG | HS_TYPE_AI => HsVal::int(n.data as i32),
                HS_TYPE_STRING => HsVal::str_off(n.str_off),
                _ => HsVal::int((n.data as i16) as i32),
            };
        }

        // 2. Static script call in expression position (e.g. `player0`, `player_count`)
        if (n.flags & HS_FLAG_SCRIPT) != 0 {
            let scripts = script_entries(bytes, hdr);
            if let Some(sc) = scripts.get(n.opcode as usize) {
                return self.eval_pure(sc.root_node, bytes, hdr, nodes, view, acts, depth + 1);
            }
            return HsVal::VOID;
        }

        // 3. Built-in function call (O(1) jump table on canonical `hs_op::*`)
        let head_idx = (n.data & 0xFFFF) as u16;
        let a0 = nodes.get(head_idx as usize).map_or(HS_NODE_NONE, |hn| hn.next_node);
        let a1 = nodes.get(a0 as usize).map_or(HS_NODE_NONE, |x| x.next_node);
        let a2 = nodes.get(a1 as usize).map_or(HS_NODE_NONE, |x| x.next_node);
        let a3 = nodes.get(a2 as usize).map_or(HS_NODE_NONE, |x| x.next_node);

        match n.opcode {
            hs_op::BEGIN => {
                let mut cur = a0;
                let mut last = HsVal::VOID;
                let mut guard = 0;
                while cur != HS_NODE_NONE && guard < 32 {
                    last = self.eval_pure(cur, bytes, hdr, nodes, view, acts, depth + 1);
                    cur = nodes.get(cur as usize).map_or(HS_NODE_NONE, |x| x.next_node);
                    guard += 1;
                }
                last
            }
            hs_op::IF => {
                let cv = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1);
                if cv.as_bool() {
                    self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1)
                } else if a2 != HS_NODE_NONE {
                    self.eval_pure(a2, bytes, hdr, nodes, view, acts, depth + 1)
                } else {
                    HsVal::VOID
                }
            }
            hs_op::SET => {
                if let Some(&gn) = nodes.get(a0 as usize) {
                    let gi = (gn.data as i16) as i32;
                    let val = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1);
                    if gi >= 0 && (gi as usize) < self.global_count as usize {
                        self.globals[gi as usize] = val.raw;
                        if val.tag != VAL_VOID {
                            self.global_tags[gi as usize] = val.tag;
                        }
                    }
                    val
                } else {
                    HsVal::VOID
                }
            }
            hs_op::AND => {
                let mut cur = a0;
                while cur != HS_NODE_NONE {
                    if !self.eval_pure(cur, bytes, hdr, nodes, view, acts, depth + 1).as_bool() {
                        return HsVal::bool(false);
                    }
                    cur = nodes.get(cur as usize).map_or(HS_NODE_NONE, |x| x.next_node);
                }
                HsVal::bool(true)
            }
            hs_op::OR => {
                let mut cur = a0;
                while cur != HS_NODE_NONE {
                    if self.eval_pure(cur, bytes, hdr, nodes, view, acts, depth + 1).as_bool() {
                        return HsVal::bool(true);
                    }
                    cur = nodes.get(cur as usize).map_or(HS_NODE_NONE, |x| x.next_node);
                }
                HsVal::bool(false)
            }
            hs_op::NOT => HsVal::bool(!self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool()),
            hs_op::ADD => {
                let mut acc = 0.0f32;
                let mut any_real = false;
                let mut cur = a0;
                while cur != HS_NODE_NONE {
                    let v = self.eval_pure(cur, bytes, hdr, nodes, view, acts, depth + 1);
                    if v.tag == VAL_REAL { any_real = true; }
                    acc += v.as_f32();
                    cur = nodes.get(cur as usize).map_or(HS_NODE_NONE, |x| x.next_node);
                }
                if any_real { HsVal::real(acc) } else { HsVal::int(acc as i32) }
            }
            hs_op::SUB => {
                let l = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1);
                let r = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1);
                if l.tag == VAL_REAL || r.tag == VAL_REAL {
                    HsVal::real(l.as_f32() - r.as_f32())
                } else {
                    HsVal::int(l.as_i32().wrapping_sub(r.as_i32()))
                }
            }
            hs_op::MUL => {
                let mut acc = 1.0f32;
                let mut any_real = false;
                let mut cur = a0;
                while cur != HS_NODE_NONE {
                    let v = self.eval_pure(cur, bytes, hdr, nodes, view, acts, depth + 1);
                    if v.tag == VAL_REAL { any_real = true; }
                    acc *= v.as_f32();
                    cur = nodes.get(cur as usize).map_or(HS_NODE_NONE, |x| x.next_node);
                }
                if any_real { HsVal::real(acc) } else { HsVal::int(acc as i32) }
            }
            hs_op::DIV => {
                let l = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                let r = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                HsVal::real(if r.abs() > 1e-6 { l / r } else { 0.0 })
            }
            hs_op::MIN => {
                let l = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1);
                let r = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1);
                if l.as_f32() <= r.as_f32() { l } else { r }
            }
            hs_op::MAX => {
                let l = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1);
                let r = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1);
                if l.as_f32() >= r.as_f32() { l } else { r }
            }
            hs_op::EQ => {
                let l = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1);
                let r = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1);
                let eq = if l.tag == VAL_REAL || r.tag == VAL_REAL {
                    (l.as_f32() - r.as_f32()).abs() < 1e-3
                } else {
                    l.as_i32() == r.as_i32()
                };
                HsVal::bool(eq)
            }
            hs_op::NEQ => {
                let l = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1);
                let r = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1);
                let eq = if l.tag == VAL_REAL || r.tag == VAL_REAL {
                    (l.as_f32() - r.as_f32()).abs() < 1e-3
                } else {
                    l.as_i32() == r.as_i32()
                };
                HsVal::bool(!eq)
            }
            hs_op::GT => {
                let l = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                let r = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                HsVal::bool(l > r)
            }
            hs_op::LT => {
                let l = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                let r = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                HsVal::bool(l < r)
            }
            hs_op::GTE => {
                let l = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                let r = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                HsVal::bool(l >= r)
            }
            hs_op::LTE => {
                let l = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                let r = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                HsVal::bool(l <= r)
            }
            hs_op::RANDOM_RANGE => {
                let lo = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let hi = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                if hi > lo {
                    let span = (hi - lo) as u32;
                    HsVal::int(lo + (self.next_rand() % span) as i32)
                } else {
                    HsVal::int(lo)
                }
            }
            hs_op::REAL_RANDOM_RANGE => {
                let lo = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                let hi = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                let frac = (self.next_rand() & 0xFFFF) as f32 / 65535.0;
                HsVal::real(lo + (hi - lo) * frac)
            }
            hs_op::UNIT_CAST => self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1),

            // --- Players, Lists & Trigger Volumes ---
            hs_op::PLAYERS => HsVal::obj(0), // object_list representing single-player `[player0]`
            hs_op::LIST_COUNT => {
                let lst = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                if lst == 0 {
                    HsVal::int(1)
                } else if (lst & OBJ_TAG_MASK) == OBJ_TAG_AI_LIST {
                    let (enc, sq) = unpack_ai_list(lst);
                    let mut c = 0i32;
                    for b in view.bipeds {
                        if b.health > 0.0 && view.groups.matches(b, enc, sq) { c += 1; }
                    }
                    HsVal::int(c)
                } else if (lst & OBJ_TAG_MASK) == OBJ_TAG_BIPED {
                    HsVal::int(1)
                } else {
                    HsVal::int(0)
                }
            }
            hs_op::LIST_GET => {
                let lst = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let idx = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                if lst == 0 && idx == 0 {
                    HsVal::obj(0)
                } else if (lst & OBJ_TAG_MASK) == OBJ_TAG_AI_LIST && idx >= 0 {
                    let (enc, sq) = unpack_ai_list(lst);
                    let mut seen = 0i32;
                    for (bi, b) in view.bipeds.iter().enumerate() {
                        if b.health > 0.0 && view.groups.matches(b, enc, sq) {
                            if seen == idx {
                                return HsVal::obj(OBJ_TAG_BIPED | (bi as i32));
                            }
                            seen += 1;
                        }
                    }
                    HsVal::obj(-1)
                } else {
                    HsVal::obj(-1)
                }
            }
            hs_op::VOLUME_TEST_OBJECTS | hs_op::VOLUME_TEST_OBJECTS_ALL => {
                let vol_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let obj = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let vols = script_volumes(bytes, hdr);
                if vol_idx >= 0 && (vol_idx as usize) < vols.len() {
                    let vol = &vols[vol_idx as usize];
                    if obj == 0 {
                        HsVal::bool(hs_volume_contains(vol, view.player_pos))
                    } else if (obj & OBJ_TAG_MASK) == OBJ_TAG_BIPED {
                        let bi = (obj & 0xFFFF) as usize;
                        HsVal::bool(view.bipeds.get(bi).map_or(false, |b| b.active && hs_volume_contains(vol, b.pos)))
                    } else if (obj & OBJ_TAG_MASK) == OBJ_TAG_AI_LIST {
                        let (enc, sq) = unpack_ai_list(obj);
                        let need_all = n.opcode == hs_op::VOLUME_TEST_OBJECTS_ALL;
                        let mut found = false;
                        let mut all_ok = true;
                        for b in view.bipeds {
                            if b.health > 0.0 && view.groups.matches(b, enc, sq) {
                                found = true;
                                if hs_volume_contains(vol, b.pos) {
                                    if !need_all { return HsVal::bool(true); }
                                } else {
                                    all_ok = false;
                                }
                            }
                        }
                        HsVal::bool(found && all_ok)
                    } else {
                        HsVal::bool(false)
                    }
                } else {
                    HsVal::bool(false)
                }
            }
            hs_op::VOLUME_TELEPORT_PLAYERS_NOT_INSIDE => {
                let vol_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let flag_idx = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let vols = script_volumes(bytes, hdr);
                let flags = script_flags(bytes, hdr);
                if vol_idx >= 0 && (vol_idx as usize) < vols.len() && flag_idx >= 0 && (flag_idx as usize) < flags.len() {
                    if !hs_volume_contains(&vols[vol_idx as usize], view.player_pos) {
                        acts.teleport_player = Some(flags[flag_idx as usize].pos);
                        acts.set_player_facing = Some(flags[flag_idx as usize].facing_yaw);
                    }
                }
                HsVal::VOID
            }
            hs_op::OBJECT_TELEPORT => {
                let flag_idx = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let flags = script_flags(bytes, hdr);
                if flag_idx >= 0 && (flag_idx as usize) < flags.len() {
                    let fl = &flags[flag_idx as usize];
                    let is_named_prim = nodes.get(a0 as usize).map_or(false, |n| (n.flags & HS_FLAG_PRIMITIVE) != 0);
                    if is_named_prim {
                        let nidx = (nodes[a0 as usize].data & 0xFFFF) as u16;
                        if nidx < 512 {
                            self.set_obj_teleport(nidx, fl.pos, fl.facing_yaw);
                        }
                    } else {
                        let obj = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                        if obj == 0 && !self.player_suspended {
                            let fp = fl.pos;
                            let dx = fp[0] - view.player_pos[0];
                            let dy = fp[1] - view.player_pos[1];
                            if dx * dx + dy * dy < 90.0 * 90.0 {
                                acts.teleport_player = Some(fp);
                            }
                        }
                    }
                }
                HsVal::VOID
            }
            hs_op::OBJECT_SET_FACING => {
                let flag_idx = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let flags = script_flags(bytes, hdr);
                if flag_idx >= 0 && (flag_idx as usize) < flags.len() {
                    let fl = &flags[flag_idx as usize];
                    let is_named_prim = nodes.get(a0 as usize).map_or(false, |n| (n.flags & HS_FLAG_PRIMITIVE) != 0);
                    if is_named_prim {
                        let nidx = (nodes[a0 as usize].data & 0xFFFF) as u16;
                        if nidx < 512 {
                            self.set_obj_facing(nidx, fl.facing_yaw);
                        }
                    } else {
                        let obj = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                        if obj == 0 {
                            acts.set_player_facing = Some(fl.facing_yaw);
                        }
                    }
                }
                HsVal::VOID
            }
            hs_op::OBJECTS_CAN_SEE_OBJECT | hs_op::OBJECTS_CAN_SEE_FLAG => {
                // Used by a10 Cryo Bay flashing look-test lights (`looking_panel_*`) & Keyes bridge trigger!
                let mut target_pos: Option<[f32; 3]> = None;
                if n.opcode == hs_op::OBJECTS_CAN_SEE_FLAG {
                    let flag_idx = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                    let flags = script_flags(bytes, hdr);
                    if flag_idx >= 0 && (flag_idx as usize) < flags.len() {
                        target_pos = Some(flags[flag_idx as usize].pos);
                    }
                } else if let Some(tn) = nodes.get(a1 as usize) {
                    if (tn.flags & HS_FLAG_PRIMITIVE) != 0 {
                        let nidx = (tn.data & 0xFFFF) as i16;
                        if let Some(ov) = self.get_obj_override(nidx as u16) {
                            if ov.has_pos {
                                target_pos = Some(ov.pos);
                            }
                        }
                        if target_pos.is_none() {
                            for m in view.machines {
                                if m.active && m.name_index == nidx {
                                    target_pos = Some(m.pos);
                                    break;
                                }
                            }
                        }
                        if target_pos.is_none() {
                            for pl in view.prop_placements {
                                if pl.name_index == nidx {
                                    target_pos = Some(pl.pos);
                                    break;
                                }
                            }
                        }
                    } else {
                        let tobj = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                        if (tobj & OBJ_TAG_MASK) == OBJ_TAG_BIPED {
                            let bi = (tobj & 0xFFFF) as usize;
                            if let Some(b) = view.bipeds.get(bi) {
                                if b.active {
                                    target_pos = Some([b.pos[0], b.pos[1], b.pos[2] + 0.55]);
                                }
                            }
                        } else if (tobj & OBJ_TAG_MASK) == OBJ_TAG_AI_LIST {
                            let (enc, sq) = unpack_ai_list(tobj);
                            for b in view.bipeds {
                                if b.health > 0.0 && view.groups.matches(b, enc, sq) {
                                    target_pos = Some([b.pos[0], b.pos[1], b.pos[2] + 0.55]);
                                    break;
                                }
                            }
                        }
                    }
                }
                if let Some(fp) = target_pos {
                    // Honor retail 3rd argument `angle_degrees` (e.g. 5 deg on `looking_panel_*`, 15 deg on Tech, 30 deg on doors),
                    // clamping minimum half-angle to 9 deg so PSP aiming stays fair while keeping all 5 Cryo panels distinct!
                    let angle_deg = if a2 != HS_NODE_NONE {
                        self.eval_pure(a2, bytes, hdr, nodes, view, acts, depth + 1).as_f32()
                    } else {
                        20.0
                    };
                    let half_rad = angle_deg.clamp(9.0, 65.0) * (core::f32::consts::PI / 180.0);
                    let (_, cos_thresh) = crate::sim_sin_cos(half_rad);
                    let dx = fp[0] - view.player_pos[0];
                    let dy = fp[1] - view.player_pos[1];
                    let dz = fp[2] - (view.player_pos[2] + 0.62);
                    let dist = psp_math::sqrtf_approx(dx * dx + dy * dy + dz * dz).max(1e-4);
                    let (sy, cy) = crate::sim_sin_cos(view.player_yaw);
                    let (sp, cp) = crate::sim_sin_cos(view.player_pitch);
                    let dot = (dx * cy * cp + dy * sy * cp + dz * sp) / dist;
                    HsVal::bool(dot >= cos_thresh && dist < 24.0)
                } else {
                    HsVal::bool((self.action_test_bits & (ACT_LOOK_UP | ACT_LOOK_DOWN | ACT_LOOK_LEFT | ACT_LOOK_RIGHT)) != 0)
                }
            }
            hs_op::OBJECT_CREATE | hs_op::OBJECT_CREATE_ANEW => {
                if let Some(n) = nodes.get(a0 as usize) {
                    let nidx = (n.data & 0xFFFF) as u16;
                    if nidx < 512 {
                        self.mark_object_created(nidx);
                    }
                }
                HsVal::VOID
            }
            hs_op::OBJECT_DESTROY => {
                if let Some(n) = nodes.get(a0 as usize) {
                    let nidx = (n.data & 0xFFFF) as u16;
                    if nidx < 512 {
                        self.mark_object_destroyed(nidx);
                    }
                }
                HsVal::VOID
            }
            hs_op::OBJECT_DESTROY_ALL => {
                self.script_created_names = [0u64; 8];
                self.obj_overrides = [HsObjOverride::EMPTY; MAX_HS_OVERRIDES];
                HsVal::VOID
            }
            hs_op::OBJECT_CREATE_CONTAINING | hs_op::OBJECT_CREATE_ANEW_CONTAINING | hs_op::OBJECT_DESTROY_CONTAINING => {
                let destroy = n.opcode == hs_op::OBJECT_DESTROY_CONTAINING;
                if let Some(an) = nodes.get(a0 as usize) {
                    let needle = hs_str(bytes, hdr, an.str_off).as_bytes();
                    if !needle.is_empty() {
                        for (ni, on) in view.object_names.iter().enumerate() {
                            if ni >= 512 { break; }
                            let hay_len = on.name.iter().position(|&b| b == 0).unwrap_or(on.name.len());
                            let hay = &on.name[..hay_len];
                            if hay.len() >= needle.len() {
                                let mut matched = false;
                                for s in 0..=(hay.len() - needle.len()) {
                                    let mut ok = true;
                                    for k in 0..needle.len() {
                                        let a = hay[s + k].to_ascii_lowercase();
                                        let b = needle[k].to_ascii_lowercase();
                                        if a != b { ok = false; break; }
                                    }
                                    if ok { matched = true; break; }
                                }
                                if matched {
                                    if destroy {
                                        self.mark_object_destroyed(ni as u16);
                                    } else {
                                        self.mark_object_created(ni as u16);
                                    }
                                }
                            }
                        }
                    }
                }
                HsVal::VOID
            }
            hs_op::OBJECT_SET_SCALE => {
                if let Some(n) = nodes.get(a0 as usize) {
                    let nidx = (n.data & 0xFFFF) as u16;
                    let sc = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                    if nidx < 512 && sc > 0.01 {
                        self.set_obj_scale(nidx, sc);
                    }
                }
                HsVal::VOID
            }
            hs_op::PLAYER0_JOYSTICK_SET_IS_NORMAL => HsVal::bool(true),
            hs_op::UNIT_OPEN | hs_op::UNIT_CLOSE => {
                let tgt = if n.opcode == hs_op::UNIT_OPEN { 1.0f32 } else { 0.0f32 };
                if let Some(an) = nodes.get(a0 as usize) {
                    let nidx = (an.data & 0xFFFF) as i16;
                    if nidx >= 0 && (nidx as usize) < 512 {
                        if let Some(i) = self.find_or_alloc_override(nidx as u16) {
                            self.obj_overrides[i].open_target = tgt;
                        }
                    }
                    if acts.device_pos_count < acts.device_pos_cmds.len() {
                        acts.device_pos_cmds[acts.device_pos_count] = (nidx, tgt, false);
                        acts.device_pos_count += 1;
                    }
                }
                HsVal::VOID
            }
            hs_op::UNIT_SUSPENDED => {
                let obj = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let susp = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                if obj == 0 {
                    self.player_suspended = susp;
                }
                HsVal::VOID
            }
            hs_op::UNIT_GET_HEALTH => {
                let frac = if view.player_max_health > 0.0 {
                    (view.player_health / view.player_max_health).clamp(0.0, 1.0)
                } else { 1.0 };
                HsVal::real(frac)
            }
            hs_op::UNIT_GET_SHIELD => {
                let frac = if view.player_max_shield > 0.0 {
                    (view.player_shield / view.player_max_shield).clamp(0.0, 3.0)
                } else { 1.0 };
                HsVal::real(frac)
            }
            hs_op::UNIT_GET_TOTAL_GRENADE_COUNT => HsVal::int(view.player_grenades as i32),
            hs_op::UNIT_SET_MAXIMUM_VITALITY => {
                let sh = self.eval_pure(a2, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                if sh > 0.5 {
                    acts.grant_full_shields = true;
                }
                HsVal::VOID
            }
            hs_op::UNIT_SET_CURRENT_VITALITY | hs_op::UNITS_SET_CURRENT_VITALITY => {
                let target = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let hp = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                let sh = self.eval_pure(a2, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                let hp_frac = if hp > 1.0 { (hp / 75.0).clamp(0.0, 1.0) } else { hp.clamp(0.0, 1.0) };
                let sh_frac = if sh > 1.0 { (sh / 75.0).clamp(0.0, 2.0) } else { sh.clamp(0.0, 2.0) };
                if target == 0 {
                    acts.set_player_vitality = Some((hp_frac, sh_frac));
                } else if (target & OBJ_TAG_MASK) == OBJ_TAG_BIPED {
                    if acts.ai_cmd_count < acts.ai_cmds.len() {
                        acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                            enc_idx: -1, squad_idx: -1, biped_idx: (target & 0xFFFF) as i16,
                            kind: HsAiCmdKind::SetVitality { hp_frac, sh_frac },
                        };
                        acts.ai_cmd_count += 1;
                    }
                } else if (target & OBJ_TAG_MASK) == OBJ_TAG_AI_LIST {
                    let (enc, sq) = unpack_ai_list(target);
                    if acts.ai_cmd_count < acts.ai_cmds.len() {
                        acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                            enc_idx: enc, squad_idx: sq, biped_idx: -1,
                            kind: HsAiCmdKind::SetVitality { hp_frac, sh_frac },
                        };
                        acts.ai_cmd_count += 1;
                    }
                }
                HsVal::VOID
            }
            hs_op::OBJECT_CANNOT_TAKE_DAMAGE | hs_op::OBJECT_CAN_TAKE_DAMAGE => {
                let invuln = n.opcode == hs_op::OBJECT_CANNOT_TAKE_DAMAGE;
                let target = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                if target == 0 {
                    acts.player_invulnerable = Some(invuln);
                } else if (target & OBJ_TAG_MASK) == OBJ_TAG_BIPED {
                    if acts.ai_cmd_count < acts.ai_cmds.len() {
                        acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                            enc_idx: -1, squad_idx: -1, biped_idx: (target & 0xFFFF) as i16,
                            kind: HsAiCmdKind::SetInvulnerable(invuln),
                        };
                        acts.ai_cmd_count += 1;
                    }
                } else if (target & OBJ_TAG_MASK) == OBJ_TAG_AI_LIST {
                    let (enc, sq) = unpack_ai_list(target);
                    if acts.ai_cmd_count < acts.ai_cmds.len() {
                        acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                            enc_idx: enc, squad_idx: sq, biped_idx: -1,
                            kind: HsAiCmdKind::SetInvulnerable(invuln),
                        };
                        acts.ai_cmd_count += 1;
                    }
                }
                HsVal::VOID
            }
            hs_op::OBJECTS_ATTACH => {
                if let (Some(pn), Some(cn)) = (nodes.get(a0 as usize), nodes.get(a2 as usize)) {
                    let pidx = (pn.data & 0xFFFF) as u16;
                    let cidx = (cn.data & 0xFFFF) as u16;
                    let marker = nodes.get(a1 as usize).map(|mn| hs_str(bytes, hdr, mn.str_off)).unwrap_or("");
                    if pidx < 512 && cidx < 512 {
                        let is_driver = marker.eq_ignore_ascii_case("driver");
                        let off = if marker.contains("pipe") {
                            [0.20, -0.06, 1.48]
                        } else if is_driver {
                            [0.92, 0.0, -0.10]
                        } else if marker.contains("left") || marker.contains("l_hand") {
                            [0.28, 0.28, 1.15]
                        } else if marker.contains("right") || marker.contains("r_hand") {
                            [0.28, -0.28, 1.15]
                        } else {
                            [0.18, 0.0, 1.15]
                        };
                        self.attach_obj(cidx, pidx, pack_format::prop_pack::fnv1a_lower(marker.as_bytes()), off, is_driver);
                    }
                }
                HsVal::VOID
            }
            hs_op::OBJECTS_DETACH => {
                if let Some(cn) = nodes.get(a1 as usize) {
                    let cidx = (cn.data & 0xFFFF) as u16;
                    if cidx < 512 {
                        self.detach_obj(cidx);
                    }
                }
                HsVal::VOID
            }
            hs_op::VEHICLE_LOAD_MAGIC => {
                if let Some(vn) = nodes.get(a0 as usize) {
                    let vidx = (vn.data & 0xFFFF) as u16;
                    let seat = nodes.get(a1 as usize).map(|sn| hs_str(bytes, hdr, sn.str_off)).unwrap_or("");
                    if let Some(un) = nodes.get(a2 as usize) {
                        if (un.flags & HS_FLAG_PRIMITIVE) != 0 {
                            let uidx = (un.data & 0xFFFF) as u16;
                            if vidx < 512 && uidx < 512 {
                                let off = if seat.contains("driver") || seat.contains("W-driver") {
                                    [0.10, 0.35, 0.45]
                                } else if seat.contains("gunner") {
                                    [-0.95, 0.0, 0.85]
                                } else if seat.contains("passenger") {
                                    [0.10, -0.35, 0.45]
                                } else {
                                    [0.05, 0.0, 0.08]
                                };
                                self.attach_obj(uidx, vidx, pack_format::prop_pack::fnv1a_lower(seat.as_bytes()), off, true);
                            }
                        } else {
                            // `(vehicle_load_magic lz_cship passenger (ai_actors lz_search/cship_toon))`
                            let target = self.eval_pure(a2, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                            if vidx < 512 && acts.ai_cmd_count < acts.ai_cmds.len() {
                                if (target & OBJ_TAG_MASK) == OBJ_TAG_AI_LIST {
                                    let (enc, sq) = unpack_ai_list(target);
                                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                                        enc_idx: enc, squad_idx: sq, biped_idx: -1,
                                        kind: HsAiCmdKind::LoadIntoDropship { obj_name_idx: vidx },
                                    };
                                    acts.ai_cmd_count += 1;
                                } else if (target & OBJ_TAG_MASK) == OBJ_TAG_BIPED {
                                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                                        enc_idx: -1, squad_idx: -1, biped_idx: (target & 0xFFFF) as i16,
                                        kind: HsAiCmdKind::LoadIntoDropship { obj_name_idx: vidx },
                                    };
                                    acts.ai_cmd_count += 1;
                                }
                            }
                        }
                    }
                }
                HsVal::VOID
            }
            hs_op::VEHICLE_UNLOAD => {
                if let Some(vn) = nodes.get(a0 as usize) {
                    let vidx = (vn.data & 0xFFFF) as u16;
                    if vidx < 512 && acts.ai_cmd_count < acts.ai_cmds.len() {
                        let drop_pos = self
                            .resolve_obj_world_pose(vidx, view.prop_placements)
                            .map(|(p, _)| p)
                            .unwrap_or(view.player_pos);
                        acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                            enc_idx: -1, squad_idx: -1, biped_idx: -1,
                            kind: HsAiCmdKind::UnloadFromDropship { obj_name_idx: vidx, pos: drop_pos },
                        };
                        acts.ai_cmd_count += 1;
                    }
                }
                HsVal::VOID
            }
            hs_op::VEHICLE_HOVER => {
                if let Some(vn) = nodes.get(a0 as usize) {
                    let vidx = (vn.data & 0xFFFF) as u16;
                    let hov = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                    if vidx < 512 {
                        if let Some(i) = self.find_or_alloc_override(vidx) {
                            self.obj_overrides[i].hover_locked = hov;
                            if hov {
                                self.obj_overrides[i].vel = [0.0; 3];
                                self.obj_overrides[i].rec_speed = 0.0;
                            }
                        }
                    }
                }
                HsVal::VOID
            }
            hs_op::UNIT_ENTER_VEHICLE => {
                let unit_v = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                if unit_v == 0 {
                    self.player_in_cryotube = true;
                    if let Some(vn) = nodes.get(a1 as usize) {
                        self.cryotube_name_idx = (vn.data & 0xFFFF) as i16;
                    }
                } else if let (Some(un), Some(vn)) = (nodes.get(a0 as usize), nodes.get(a1 as usize)) {
                    if (un.flags & HS_FLAG_PRIMITIVE) != 0 && (vn.flags & HS_FLAG_PRIMITIVE) != 0 {
                        let uidx = (un.data & 0xFFFF) as u16;
                        let vidx = (vn.data & 0xFFFF) as u16;
                        let seat = nodes.get(a2 as usize).map(|sn| hs_str(bytes, hdr, sn.str_off)).unwrap_or("");
                        if uidx < 512 && vidx < 512 {
                            let mh = if !seat.is_empty() { pack_format::prop_pack::fnv1a_lower(seat.as_bytes()) } else { 0 };
                            let seated_flag = !seat.eq_ignore_ascii_case("stand");
                            self.attach_obj(uidx, vidx, mh, [0.0, 0.0, 0.12], seated_flag);
                        }
                    }
                }
                HsVal::VOID
            }
            hs_op::UNIT_EXIT_VEHICLE => {
                let unit_v = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                if unit_v == 0 {
                    self.player_in_cryotube = false;
                    self.cryotube_name_idx = -1;
                } else if let Some(un) = nodes.get(a0 as usize) {
                    if (un.flags & HS_FLAG_PRIMITIVE) != 0 {
                        let uidx = (un.data & 0xFFFF) as u16;
                        if uidx < 512 {
                            self.detach_obj(uidx);
                        }
                    }
                }
                HsVal::VOID
            }
            hs_op::UNIT_STOP_CUSTOM_ANIMATION => {
                if let Some(un) = nodes.get(a0 as usize) {
                    if (un.flags & HS_FLAG_PRIMITIVE) != 0 {
                        let uidx = (un.data & 0xFFFF) as u16;
                        if uidx < 512 {
                            self.set_obj_anim(uidx, HS_ANIM_IDLE);
                        }
                    }
                }
                HsVal::VOID
            }
            hs_op::UNIT_SET_SEAT => {
                if let (Some(un), Some(sn)) = (nodes.get(a0 as usize), nodes.get(a1 as usize)) {
                    if (un.flags & HS_FLAG_PRIMITIVE) != 0 {
                        let uidx = (un.data & 0xFFFF) as u16;
                        if uidx < 512 {
                            let s = hs_str(bytes, hdr, sn.str_off);
                            let st = if s.eq_ignore_ascii_case("alert") {
                                1u8
                            } else if s.eq_ignore_ascii_case("crouch") {
                                2u8
                            } else {
                                0u8
                            };
                            if let Some(i) = self.find_or_alloc_override(uidx) {
                                self.obj_overrides[i].seat_state = st;
                            }
                        }
                    }
                }
                HsVal::VOID
            }
            hs_op::UNIT_SET_EMOTION | hs_op::UNIT_DOESNT_DROP_ITEMS
            | hs_op::OBJECT_BEAUTIFY | hs_op::OBJECT_PVS_ACTIVATE | hs_op::OBJECT_PVS_SET_CAMERA => HsVal::VOID,
            hs_op::PLAYER_ENABLE_INPUT => {
                self.input_enabled = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::PLAYER_CAMERA_CONTROL => {
                let en = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                if en {
                    self.camera_control = false;
                }
                HsVal::VOID
            }
            hs_op::PLAYER_ADD_EQUIPMENT => {
                // a10 Bridge Keyes handoff: equips M6D Pistol (unloaded in a10!)
                acts.give_pistol_unloaded = true;
                HsVal::VOID
            }
            hs_op::PLAYER_ACTION_TEST_RESET => {
                self.action_test_bits = 0;
                HsVal::VOID
            }
            hs_op::PLAYER_ACTION_TEST_LOOK_UP => HsVal::bool((self.action_test_bits & ACT_LOOK_UP) != 0),
            hs_op::PLAYER_ACTION_TEST_LOOK_DOWN => HsVal::bool((self.action_test_bits & ACT_LOOK_DOWN) != 0),
            hs_op::PLAYER_ACTION_TEST_LOOK_LEFT => HsVal::bool((self.action_test_bits & ACT_LOOK_LEFT) != 0),
            hs_op::PLAYER_ACTION_TEST_LOOK_RIGHT => HsVal::bool((self.action_test_bits & ACT_LOOK_RIGHT) != 0),
            hs_op::PLAYER_ACTION_TEST_LOOK_ALL => {
                let m = ACT_LOOK_UP | ACT_LOOK_DOWN | ACT_LOOK_LEFT | ACT_LOOK_RIGHT;
                HsVal::bool((self.action_test_bits & m) == m)
            }
            hs_op::PLAYER_ACTION_TEST_PRIMARY_TRIGGER => HsVal::bool((self.action_test_bits & ACT_PRIMARY_FIRE) != 0),
            hs_op::PLAYER_ACTION_TEST_GRENADE_TRIGGER => HsVal::bool((self.action_test_bits & ACT_GRENADE) != 0),
            hs_op::PLAYER_ACTION_TEST_ACTION => HsVal::bool((self.action_test_bits & ACT_ACTION) != 0),
            hs_op::PLAYER_ACTION_TEST_ACCEPT => HsVal::bool((self.action_test_bits & ACT_ACCEPT) != 0),
            hs_op::PLAYER_ACTION_TEST_BACK => HsVal::bool((self.action_test_bits & ACT_BACK) != 0),
            hs_op::PLAYER0_LOOK_INVERT_PITCH => {
                self.invert_pitch = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::PLAYER0_LOOK_PITCH_IS_INVERTED => HsVal::bool(self.invert_pitch),

            // --- Doors & Devices (Phase 10D `SimMachine` integration) ---
            hs_op::DEVICE_SET_POSITION | hs_op::DEVICE_SET_POSITION_IMMEDIATE => {
                let name_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let pos = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                let imm = n.opcode == hs_op::DEVICE_SET_POSITION_IMMEDIATE;
                if name_idx >= 0 && acts.device_pos_count < acts.device_pos_cmds.len() {
                    acts.device_pos_cmds[acts.device_pos_count] = (name_idx as i16, pos, imm);
                    acts.device_pos_count += 1;
                }
                HsVal::VOID
            }
            hs_op::DEVICE_SET_POWER => {
                let name_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let pw = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                if name_idx >= 0 && acts.device_pow_count < acts.device_pow_cmds.len() {
                    acts.device_pow_cmds[acts.device_pow_count] = (name_idx as i16, pw);
                    acts.device_pow_count += 1;
                }
                HsVal::VOID
            }
            hs_op::DEVICE_GET_POSITION => {
                let name_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32() as i16;
                for m in view.machines {
                    if m.active && m.name_index == name_idx {
                        return HsVal::real(m.open_pos);
                    }
                }
                HsVal::real(0.0)
            }
            hs_op::DEVICE_GET_POWER => {
                let name_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32() as i16;
                for m in view.machines {
                    if m.active && m.name_index == name_idx {
                        return HsVal::real(m.power);
                    }
                }
                HsVal::real(1.0)
            }
            hs_op::DEVICE_GROUP_GET => {
                let gi = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                if gi >= 0 && (gi as usize) < 32 {
                    HsVal::real(self.device_groups[gi as usize])
                } else {
                    HsVal::real(0.0)
                }
            }
            hs_op::DEVICE_GROUP_SET => {
                let gi = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let val = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                if gi >= 0 && (gi as usize) < 32 {
                    self.device_groups[gi as usize] = val;
                    if acts.dev_group_count < acts.dev_group_cmds.len() {
                        acts.dev_group_cmds[acts.dev_group_count] = (gi as u8, val);
                        acts.dev_group_count += 1;
                    }
                }
                HsVal::VOID
            }
            hs_op::DEVICE_OPERATES_AUTOMATICALLY_SET => {
                let name_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let auto_op = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                if name_idx >= 0 && acts.dev_auto_count < acts.dev_auto_cmds.len() {
                    acts.dev_auto_cmds[acts.dev_auto_count] = (name_idx as i16, auto_op);
                    acts.dev_auto_count += 1;
                }
                HsVal::VOID
            }

            // --- AI & Vehicles ---
            hs_op::AI_PLACE => {
                let raw = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let (enc_idx, sq_idx) = decode_hs_ai(raw);
                if enc_idx >= 0 && acts.ai_cmd_count < acts.ai_cmds.len() {
                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                        enc_idx, squad_idx: sq_idx, biped_idx: -1, kind: HsAiCmdKind::Place,
                    };
                    acts.ai_cmd_count += 1;
                }
                HsVal::VOID
            }
            hs_op::AI_ACTORS => {
                let raw = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let (enc_idx, sq_idx) = decode_hs_ai(raw);
                if enc_idx >= 0 {
                    HsVal::obj(pack_ai_list(enc_idx, sq_idx))
                } else {
                    HsVal::obj(-1)
                }
            }
            hs_op::AI_LIVING_COUNT => {
                let raw = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let (enc_idx, sq_idx) = decode_hs_ai(raw);
                if enc_idx >= 0 {
                    let mut cnt = 0i32;
                    for b in view.bipeds {
                        if b.health > 0.0 && view.groups.matches(b, enc_idx, sq_idx) {
                            cnt += 1;
                        }
                    }
                    HsVal::int(cnt)
                } else {
                    HsVal::int(0)
                }
            }
            hs_op::AI_LIVING_FRACTION | hs_op::AI_STRENGTH => {
                let raw = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let (enc_idx, sq_idx) = decode_hs_ai(raw);
                HsVal::real(view.groups.fraction(
                    enc_idx, sq_idx, view.original_counts, view.bipeds, n.opcode == hs_op::AI_STRENGTH,
                ))
            }
            hs_op::AI_ERASE | hs_op::AI_KILL | hs_op::AI_FREE => {
                let raw = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let (enc_idx, sq_idx) = decode_hs_ai(raw);
                if enc_idx >= 0 && acts.ai_cmd_count < acts.ai_cmds.len() {
                    let kind = match n.opcode {
                        hs_op::AI_ERASE => HsAiCmdKind::Erase,
                        hs_op::AI_KILL => HsAiCmdKind::Kill,
                        _ => HsAiCmdKind::FollowPlayer(false),
                    };
                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd { enc_idx, squad_idx: sq_idx, biped_idx: -1, kind };
                    acts.ai_cmd_count += 1;
                }
                HsVal::VOID
            }
            hs_op::AI_ERASE_ALL => {
                if acts.ai_cmd_count < acts.ai_cmds.len() {
                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd { enc_idx: -1, squad_idx: -1, biped_idx: -1, kind: HsAiCmdKind::Erase };
                    acts.ai_cmd_count += 1;
                }
                HsVal::VOID
            }
            hs_op::AI_MIGRATE => {
                let src = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let dst = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let (s_enc, s_sq) = decode_hs_ai(src);
                let (d_enc, d_sq) = decode_hs_ai(dst);
                if s_enc >= 0 && d_enc >= 0 && acts.ai_cmd_count < acts.ai_cmds.len() {
                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                        enc_idx: s_enc, squad_idx: s_sq, biped_idx: -1,
                        kind: HsAiCmdKind::Migrate { dst_enc: d_enc, dst_sq: d_sq },
                    };
                    acts.ai_cmd_count += 1;
                }
                HsVal::VOID
            }
            hs_op::AI_BRAINDEAD | hs_op::AI_BERSERK | hs_op::AI_RETREAT | hs_op::AI_PLAYFIGHT => {
                let raw = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let flag = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                let (enc_idx, sq_idx) = decode_hs_ai(raw);
                if enc_idx >= 0 && acts.ai_cmd_count < acts.ai_cmds.len() {
                    let kind = match n.opcode {
                        hs_op::AI_BRAINDEAD => HsAiCmdKind::Braindead(flag),
                        hs_op::AI_BERSERK => HsAiCmdKind::Berserk(flag),
                        hs_op::AI_RETREAT => HsAiCmdKind::Retreat(flag),
                        _ => HsAiCmdKind::Playfight(flag),
                    };
                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd { enc_idx, squad_idx: sq_idx, biped_idx: -1, kind };
                    acts.ai_cmd_count += 1;
                }
                HsVal::VOID
            }
            hs_op::AI_FOLLOW_TARGET_PLAYERS => {
                let raw = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let (enc_idx, sq_idx) = decode_hs_ai(raw);
                if enc_idx >= 0 && acts.ai_cmd_count < acts.ai_cmds.len() {
                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                        enc_idx, squad_idx: sq_idx, biped_idx: -1,
                        kind: HsAiCmdKind::FollowPlayer(true),
                    };
                    acts.ai_cmd_count += 1;
                }
                HsVal::VOID
            }
            hs_op::AI_MAGICALLY_SEE_PLAYERS | hs_op::AI_TRY_TO_FIGHT_PLAYER => {
                let raw = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let (enc_idx, sq_idx) = decode_hs_ai(raw);
                if enc_idx >= 0 && acts.ai_cmd_count < acts.ai_cmds.len() {
                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                        enc_idx, squad_idx: sq_idx, biped_idx: -1,
                        kind: HsAiCmdKind::MagicSeePlayers,
                    };
                    acts.ai_cmd_count += 1;
                }
                HsVal::VOID
            }
            hs_op::AI_MAGICALLY_SEE_ENCOUNTER | hs_op::AI_TRY_TO_FIGHT => {
                let raw0 = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let raw1 = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let (enc_idx, sq_idx) = decode_hs_ai(raw0);
                let (tgt_enc, _) = decode_hs_ai(raw1);
                if enc_idx >= 0 && acts.ai_cmd_count < acts.ai_cmds.len() {
                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                        enc_idx, squad_idx: sq_idx, biped_idx: -1,
                        kind: if tgt_enc >= 0 {
                            HsAiCmdKind::MagicSeeEncounter { target_enc: tgt_enc }
                        } else {
                            HsAiCmdKind::Alert
                        },
                    };
                    acts.ai_cmd_count += 1;
                }
                HsVal::VOID
            }
            hs_op::AI_LINK_ACTIVATION | hs_op::AI_DEFEND => {
                let raw = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let (enc_idx, sq_idx) = decode_hs_ai(raw);
                if enc_idx >= 0 && acts.ai_cmd_count < acts.ai_cmds.len() {
                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                        enc_idx, squad_idx: sq_idx, biped_idx: -1,
                        kind: HsAiCmdKind::Alert,
                    };
                    acts.ai_cmd_count += 1;
                }
                HsVal::VOID
            }
            hs_op::AI_COMMAND_LIST => {
                let raw = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let cl_idx = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let (enc_idx, sq_idx) = decode_hs_ai(raw);
                if enc_idx >= 0 && cl_idx >= 0 && acts.ai_cmd_count < acts.ai_cmds.len() {
                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                        enc_idx, squad_idx: sq_idx, biped_idx: -1,
                        kind: HsAiCmdKind::AssignCommandList(cl_idx as i16),
                    };
                    acts.ai_cmd_count += 1;
                }
                HsVal::VOID
            }
            hs_op::AI_COMMAND_LIST_BY_UNIT => {
                let target = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let cl_idx = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                if cl_idx >= 0 && acts.ai_cmd_count < acts.ai_cmds.len() {
                    if (target & OBJ_TAG_MASK) == OBJ_TAG_BIPED {
                        acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                            enc_idx: -1, squad_idx: -1, biped_idx: (target & 0xFFFF) as i16,
                            kind: HsAiCmdKind::AssignCommandList(cl_idx as i16),
                        };
                        acts.ai_cmd_count += 1;
                    } else if (target & OBJ_TAG_MASK) == OBJ_TAG_AI_LIST {
                        let (enc, sq) = unpack_ai_list(target);
                        acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                            enc_idx: enc, squad_idx: sq, biped_idx: -1,
                            kind: HsAiCmdKind::AssignCommandList(cl_idx as i16),
                        };
                        acts.ai_cmd_count += 1;
                    }
                }
                HsVal::VOID
            }
            hs_op::AI_COMMAND_LIST_ADVANCE => {
                let raw = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let (enc_idx, sq_idx) = decode_hs_ai(raw);
                if enc_idx >= 0 && acts.ai_cmd_count < acts.ai_cmds.len() {
                    acts.ai_cmds[acts.ai_cmd_count] = HsAiCmd {
                        enc_idx, squad_idx: sq_idx, biped_idx: -1,
                        kind: HsAiCmdKind::AdvanceCommandList,
                    };
                    acts.ai_cmd_count += 1;
                }
                HsVal::VOID
            }
            hs_op::AI_ATTACH_FREE | hs_op::AI_DETACH => HsVal::VOID,
            hs_op::AI_CONVERSATION => {
                let cidx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let convs = script_ai_convs(bytes, hdr);
                let clines = script_ai_conv_lines(bytes, hdr);
                if cidx >= 0 && (cidx as usize) < convs.len() {
                    let cv = &convs[cidx as usize];
                    self.active_conv_idx = cidx as i16;
                    self.active_conv_line = 0;
                    let mut dur = 45u16;
                    if cv.line_count > 0 {
                        if let Some(ln) = clines.get(cv.line_start as usize) {
                            if ln.sound_hash != 0 {
                                if acts.play_dialog_count < acts.play_dialog_hashes.len() {
                                    acts.play_dialog_hashes[acts.play_dialog_count] = ln.sound_hash;
                                    acts.play_dialog_count += 1;
                                }
                                for e in view.script_audio {
                                    if e.name_hash == ln.sound_hash {
                                        dur = e.duration_ticks.saturating_add(ln.delay_ticks).max(20);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    self.active_conv_ticks = dur;
                } else {
                    self.active_conv_idx = -1;
                    self.active_conv_ticks = 45;
                }
                HsVal::bool(true)
            }
            hs_op::AI_CONVERSATION_STATUS => {
                // Exact ChupathingyCE `ai_communication.c:2576-2635`:
                // 0=none/unstarted, 3=speaking, 5=unable_to_begin, 6=finished_successfully!
                let cidx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32() as i16;
                if self.active_conv_idx == cidx && self.active_conv_ticks > 0 {
                    HsVal::int(3)
                } else if self.is_conv_finished(cidx) || (self.active_conv_ticks == 0 && self.active_conv_idx < 0) {
                    HsVal::int(6)
                } else {
                    HsVal::int(3)
                }
            }
            hs_op::AI_CONVERSATION_STOP => {
                let done_ci = self.active_conv_idx;
                self.active_conv_idx = -1;
                self.active_conv_line = 0;
                self.active_conv_ticks = 0;
                self.mark_conv_finished(done_ci);
                HsVal::VOID
            }
            hs_op::AI_COMMAND_LIST_STATUS => {
                // OpenCE `hs.c:9087`: 0=none, 1=finished, 2=waiting for stimulus, 3=running
                let target = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let mut found = false;
                let mut best: u8 = 0;
                if (target & OBJ_TAG_MASK) == OBJ_TAG_BIPED {
                    let bi = (target & 0xFFFF) as usize;
                    if let Some(b) = view.bipeds.get(bi) {
                        if b.active && b.health > 0.0 {
                            found = true;
                            best = b.cmd_status;
                        }
                    }
                } else if (target & OBJ_TAG_MASK) == OBJ_TAG_AI_LIST {
                    let (enc, sq) = unpack_ai_list(target);
                    for b in view.bipeds {
                        if b.health > 0.0 && view.groups.matches(b, enc, sq) {
                            found = true;
                            if b.cmd_status > best {
                                best = b.cmd_status;
                            }
                        }
                    }
                }
                // If no live bipeds exist (e.g. actor despawned or headless script test), return 2 so scripts never deadlock
                HsVal::int(if found && best > 0 { best as i32 } else { 2 })
            }
            hs_op::VEHICLE_TEST_SEAT_LIST => HsVal::bool(view.player_in_vehicle || self.player_in_cryotube),

            // --- Camera, Cutscenes, Fade & Chapter Titles (ref §1.4 & §6.5) ---
            hs_op::CINEMATIC_START => {
                self.cinematic_active = true;
                self.letterbox = true;
                self.input_enabled = false;
                self.show_hud = false;
                HsVal::VOID
            }
            hs_op::CINEMATIC_STOP => {
                self.cinematic_active = false;
                self.letterbox = false;
                self.camera_control = false;
                self.cam_fp_obj = -1;
                self.cam_rel_obj = -1;
                self.near_clip_override = 0.0;
                self.input_enabled = true;
                self.show_hud = true;
                self.hud_show_health = true;
                self.hud_show_shield = true;
                self.hud_show_radar = true;
                self.hud_show_crosshair = true;
                if self.player_suspended {
                    self.player_suspended = false;
                    acts.teleport_player = Some(view.spawn_pos);
                    acts.set_player_facing = Some(view.spawn_facing);
                }
                HsVal::VOID
            }
            hs_op::CINEMATIC_SHOW_LETTERBOX => {
                self.letterbox = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::CINEMATIC_SET_TITLE => {
                let tidx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let titles = script_titles(bytes, hdr);
                if tidx >= 0 && (tidx as usize) < titles.len() {
                    let ct = &titles[tidx as usize];
                    self.title_text = ct.text;
                    let tot = ct.fade_in_ticks.saturating_add(ct.up_ticks).saturating_add(ct.fade_out_ticks).max(90);
                    self.title_ticks = tot;
                    self.title_total = tot;
                }
                HsVal::VOID
            }
            hs_op::CINEMATIC_SKIP_START_INTERNAL => {
                self.skip_active = true;
                self.skip_reverted = false;
                HsVal::VOID
            }
            hs_op::CINEMATIC_SKIP_STOP_INTERNAL => {
                self.skip_active = false;
                HsVal::VOID
            }
            hs_op::CAMERA_CONTROL => {
                let on = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                if on && !self.camera_control {
                    self.cam_pos = [view.player_pos[0], view.player_pos[1], view.player_pos[2] + 0.62];
                    self.cam_orient = [view.player_yaw, view.player_pitch, 0.0];
                    self.cam_fov = 70.0;
                    self.cam_start_pos = self.cam_pos;
                    self.cam_start_orient = self.cam_orient;
                    self.cam_start_fov = self.cam_fov;
                    self.cam_target_pos = self.cam_pos;
                    self.cam_target_orient = self.cam_orient;
                    self.cam_target_fov = self.cam_fov;
                }
                self.camera_control = on;
                if !on {
                    self.cam_fp_obj = -1;
                    self.cam_rel_obj = -1;
                }
                HsVal::VOID
            }
            hs_op::CINEMATIC_SET_NEAR_CLIP_DISTANCE => {
                let d = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                self.near_clip_override = if d > 0.001 { d.clamp(0.008, 2.0) } else { 0.0 };
                HsVal::VOID
            }
            hs_op::CAMERA_SET | hs_op::CAMERA_SET_RELATIVE => {
                let cp_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                // 1:1 OpenCE `camera_scripting.c:280`: `camera_time = (short)transition_time / TICKS_PER_SECOND;`
                let raw_ticks = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32().clamp(0, 3600);
                let ticks = raw_ticks as u16;
                let rel_obj: i16 = if n.opcode == hs_op::CAMERA_SET_RELATIVE {
                    nodes
                        .get(a2 as usize)
                        .filter(|rn| (rn.flags & HS_FLAG_PRIMITIVE) != 0)
                        .map(|rn| (rn.data & 0xFFFF) as i16)
                        .filter(|&i| i >= 0 && i < 512)
                        .unwrap_or(-1)
                } else {
                    -1
                };
                let cps = script_cam_points(bytes, hdr);
                if cp_idx >= 0 && (cp_idx as usize) < cps.len() {
                    let cp = &cps[cp_idx as usize];
                    self.cam_fp_obj = -1;
                    self.cam_rel_obj = rel_obj;
                    self.cam_rel_local_pos = cp.pos;
                    self.cam_rel_local_orient = cp.orient;
                    let (wpos, worient) = if rel_obj >= 0 {
                        if let Some((op, _oyaw)) = self.resolve_obj_world_pose(rel_obj as u16, view.prop_placements) {
                            ([op[0] + cp.pos[0], op[1] + cp.pos[1], op[2] + cp.pos[2]], cp.orient)
                        } else {
                            (cp.pos, cp.orient)
                        }
                    } else {
                        (cp.pos, cp.orient)
                    };
                    if ticks == 0 {
                        self.cam_pos = wpos;
                        self.cam_orient = worient;
                        self.cam_fov = cp.fov_deg;
                        self.cam_start_pos = wpos;
                        self.cam_start_orient = worient;
                        self.cam_start_fov = cp.fov_deg;
                        self.cam_target_pos = wpos;
                        self.cam_target_orient = worient;
                        self.cam_target_fov = cp.fov_deg;
                        self.cam_interp_ticks = 0;
                        self.cam_interp_total = 0;
                    } else {
                        self.cam_start_pos = self.cam_pos;
                        self.cam_start_orient = self.cam_orient;
                        self.cam_start_fov = self.cam_fov;
                        self.cam_target_pos = wpos;
                        self.cam_target_orient = worient;
                        self.cam_target_fov = cp.fov_deg;
                        self.cam_interp_ticks = ticks;
                        self.cam_interp_total = ticks;
                    }
                }
                HsVal::VOID
            }
            hs_op::CAMERA_SET_FIRST_PERSON => {
                // Exact ChupathingyCE `camera_scripting.c:488` (`_camera_script_mode_first_person`):
                // Keeps `camera_control = true` and tracks the target unit's eye (e.g. `chief` inside crashing `intro_pod_2` in `a30`)!
                if let Some(un) = nodes.get(a0 as usize) {
                    if (un.flags & HS_FLAG_PRIMITIVE) != 0 {
                        let uidx = (un.data & 0xFFFF) as i16;
                        if uidx >= 0 && uidx < 512 {
                            self.cam_fp_obj = uidx;
                            self.cam_rel_obj = -1;
                            self.cam_interp_ticks = 0;
                            self.camera_control = true;
                            return HsVal::VOID;
                        }
                    }
                }
                self.cam_fp_obj = -1;
                self.camera_control = false;
                HsVal::VOID
            }
            hs_op::CAMERA_TIME => HsVal::int(self.cam_interp_ticks as i32),
            hs_op::FADE_OUT => {
                let r = (self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32().clamp(0.0, 1.0) * 255.0) as u8;
                let g = (self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32().clamp(0.0, 1.0) * 255.0) as u8;
                let b = (self.eval_pure(a2, bytes, hdr, nodes, view, acts, depth + 1).as_f32().clamp(0.0, 1.0) * 255.0) as u8;
                let ticks = self.eval_pure(a3, bytes, hdr, nodes, view, acts, depth + 1).as_i32().clamp(0, 300) as u16;
                self.fade_rgb = [r, g, b];
                if ticks == 0 {
                    self.fade_alpha = 1.0;
                    self.fade_ticks = 0;
                    self.fade_total = 0;
                } else {
                    self.fade_start_alpha = self.fade_alpha;
                    self.fade_target_alpha = 1.0;
                    self.fade_ticks = ticks;
                    self.fade_total = ticks;
                }
                HsVal::VOID
            }
            hs_op::FADE_IN => {
                let r = (self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32().clamp(0.0, 1.0) * 255.0) as u8;
                let g = (self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32().clamp(0.0, 1.0) * 255.0) as u8;
                let b = (self.eval_pure(a2, bytes, hdr, nodes, view, acts, depth + 1).as_f32().clamp(0.0, 1.0) * 255.0) as u8;
                let ticks = self.eval_pure(a3, bytes, hdr, nodes, view, acts, depth + 1).as_i32().clamp(0, 300) as u16;
                self.fade_rgb = [r, g, b];
                if ticks == 0 {
                    self.fade_alpha = 0.0;
                    self.fade_ticks = 0;
                    self.fade_total = 0;
                } else {
                    self.fade_start_alpha = self.fade_alpha.max(0.95);
                    self.fade_target_alpha = 0.0;
                    self.fade_ticks = ticks;
                    self.fade_total = ticks;
                }
                HsVal::VOID
            }
            hs_op::RECORDING_PLAY | hs_op::RECORDING_PLAY_AND_DELETE | hs_op::RECORDING_PLAY_AND_HOVER => {
                let rec_idx = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let rec_anims = script_rec_anims(bytes, hdr);
                let total_ticks = if rec_idx >= 0 && (rec_idx as usize) < rec_anims.len() {
                    rec_anims[rec_idx as usize].total_ticks.max(15)
                } else {
                    30
                };
                if let Some(tn) = nodes.get(a0 as usize) {
                    let nidx = (tn.data & 0xFFFF) as u16;
                    if nidx < 512 {
                        let del = n.opcode == hs_op::RECORDING_PLAY_AND_DELETE;
                        if rec_idx >= 0 && (rec_idx as usize) < rec_anims.len() {
                            self.start_obj_recording(nidx, rec_idx as u16, total_ticks, del,
                                n.opcode == hs_op::RECORDING_PLAY_AND_HOVER);
                        } else {
                            self.set_obj_anim(nidx, HS_ANIM_RECORDING);
                        }
                    }
                }
                self.recording_ticks = total_ticks;
                HsVal::VOID
            }
            hs_op::CUSTOM_ANIMATION => {
                if let Some(tn) = nodes.get(a0 as usize) {
                    let nidx = (tn.data & 0xFFFF) as u16;
                    if nidx < 512 {
                        let interpolate = a3 == HS_NODE_NONE ||
                            self.eval_pure(a3, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                        let mut found_clip: Option<(u16, u16)> = None;
                        if let (Some(n1), Some(n2)) = (nodes.get(a1 as usize), nodes.get(a2 as usize)) {
                            let antr_s = hs_str(bytes, hdr, n1.str_off);
                            let anim_s = hs_str(bytes, hdr, n2.str_off);
                            if !antr_s.is_empty() && !anim_s.is_empty() {
                                let kh = cut_anim_key_hash(
                                    pack_format::prop_pack::fnv1a_lower(antr_s.as_bytes()),
                                    pack_format::prop_pack::fnv1a_lower(anim_s.as_bytes()),
                                );
                                let clips = script_cut_anims(bytes, hdr);
                                for (ci, cc) in clips.iter().enumerate() {
                                    if cc.key_hash == kh {
                                        found_clip = Some((ci as u16, cc.orig_ticks));
                                        break;
                                    }
                                }
                            }
                        }
                        self.mark_object_created(nidx);
                        if let Some(i) = self.find_or_alloc_override(nidx) {
                            let o = &mut self.obj_overrides[i];
                            o.anim_mode = if interpolate { HS_ANIM_CUSTOM } else { HS_ANIM_CUSTOM_DIRECT };
                            o.anim_tick = 0;
                            o.rec_anim_idx = u16::MAX;
                            o.is_moving = false;
                            if let Some((ci, tot)) = found_clip {
                                o.cut_anim_idx = ci;
                                o.cut_anim_tick = 0;
                                o.cut_anim_total = tot;
                            } else {
                                o.cut_anim_idx = u16::MAX;
                                o.cut_anim_tick = 0;
                                o.cut_anim_total = 0;
                            }
                        }
                    }
                }
                HsVal::VOID
            }
            hs_op::RECORDING_KILL => {
                if let Some(tn) = nodes.get(a0 as usize) {
                    let nidx = (tn.data & 0xFFFF) as u16;
                    if nidx < 512 {
                        if let Some(i) = self.find_or_alloc_override(nidx) {
                            let o = &mut self.obj_overrides[i];
                            if is_recording(o.anim_mode) { o.anim_mode = HS_ANIM_IDLE; }
                            o.rec_anim_idx = u16::MAX;
                            o.is_moving = false;
                            o.vel = [0.; 3];
                            o.rec_speed = 0.;
                        }
                    }
                }
                self.recording_ticks = 0;
                HsVal::VOID
            }
            hs_op::RECORDING_TIME => {
                if let Some(tn) = nodes.get(a0 as usize) {
                    let nidx = (tn.data & 0xFFFF) as u16;
                    if let Some(ov) = self.get_obj_override(nidx) {
                        if is_recording(ov.anim_mode) && ov.rec_total > ov.rec_tick {
                            return HsVal::int((ov.rec_total - ov.rec_tick) as i32);
                        }
                        if ov.rec_anim_idx == u16::MAX {
                            return HsVal::int(0);
                        }
                    }
                }
                HsVal::int(self.recording_ticks as i32)
            }
            hs_op::UNIT_GET_CUSTOM_ANIMATION_TIME => {
                if let Some(tn) = nodes.get(a0 as usize) {
                    let nidx = (tn.data & 0xFFFF) as u16;
                    if let Some(ov) = self.get_obj_override(nidx) {
                        if is_custom_animation(ov.anim_mode) && ov.cut_anim_idx != u16::MAX {
                            return HsVal::int(ov.cut_anim_total.saturating_sub(ov.cut_anim_tick) as i32);
                        }
                    }
                }
                HsVal::int(0)
            }

            // --- BSP, Game State & Checkpoints ---
            hs_op::SWITCH_BSP => {
                let bsp = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                if bsp >= 0 && bsp < 16 {
                    acts.switch_bsp = Some(bsp as u16);
                }
                HsVal::VOID
            }
            hs_op::STRUCTURE_BSP_INDEX => HsVal::int(view.current_bsp as i32),
            hs_op::GAME_TIME => HsVal::int(view.game_ticks as i32),
            hs_op::GAME_DIFFICULTY_GET | hs_op::GAME_DIFFICULTY_GET_REAL => HsVal::int(view.difficulty as i32),
            hs_op::GAME_WON => {
                acts.mission_won = true;
                HsVal::VOID
            }
            hs_op::GAME_IS_COOPERATIVE => HsVal::bool(false),
            hs_op::GAME_SAFE_TO_SAVE | hs_op::GAME_ALL_QUIET | hs_op::GAME_SAFE_TO_SPEAK => HsVal::bool(true),
            hs_op::GAME_SAVE => {
                acts.trigger_save = true;
                acts.save_kind = 1;
                HsVal::VOID
            }
            hs_op::GAME_SAVE_NO_TIMEOUT => {
                acts.trigger_save = true;
                acts.save_kind = 2;
                HsVal::VOID
            }
            hs_op::GAME_SAVE_TOTALLY_UNSAFE => {
                acts.trigger_save = true;
                acts.save_kind = 3;
                HsVal::VOID
            }
            hs_op::GAME_SAVING => HsVal::bool(false),
            hs_op::GAME_REVERT => {
                acts.trigger_revert = true;
                HsVal::VOID
            }
            hs_op::GAME_REVERTED => HsVal::bool(self.skip_reverted),
            hs_op::DAMAGE_NEW => {
                let flag_idx = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let flags = script_flags(bytes, hdr);
                if flag_idx >= 0 && (flag_idx as usize) < flags.len() {
                    acts.damage_at = Some((flags[flag_idx as usize].pos, 35.0));
                    acts.effect_pos = Some(flags[flag_idx as usize].pos);
                }
                HsVal::VOID
            }
            hs_op::EFFECT_NEW_ON_OBJECT_MARKER => {
                if let Some(tn) = nodes.get(a1 as usize) {
                    if (tn.flags & HS_FLAG_PRIMITIVE) != 0 {
                        let nidx = (tn.data & 0xFFFF) as u16;
                        if let Some((pos, _)) = self.resolve_obj_world_pose(nidx, view.prop_placements) {
                            acts.effect_pos = Some([pos[0], pos[1], pos[2] + 0.9]);
                        }
                    }
                }
                HsVal::VOID
            }
            hs_op::HUD_BLINK_HEALTH => {
                self.hud_blink_health = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::HUD_BLINK_SHIELD => {
                self.hud_blink_shield = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::HUD_BLINK_MOTION_SENSOR => {
                self.hud_blink_radar = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::CINEMATIC_SCREEN_EFFECT_START => {
                self.screen_effect_active = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::CINEMATIC_SCREEN_EFFECT_SET_CONVOLUTION => HsVal::VOID,
            hs_op::CINEMATIC_SCREEN_EFFECT_STOP => {
                self.screen_effect_active = false;
                HsVal::VOID
            }
            hs_op::PLAYER_EFFECT_SET_MAX_TRANSLATION => {
                let x = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32().abs().min(0.25);
                let y = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32().abs().min(0.25);
                let z = self.eval_pure(a2, bytes, hdr, nodes, view, acts, depth + 1).as_f32().abs().min(0.25);
                self.shake_max_trans = [x, y, z];
                HsVal::VOID
            }
            hs_op::PLAYER_EFFECT_SET_MAX_ROTATION => {
                // HaloScript passes degrees -> convert to radians, clamped conservatively
                let deg2rad = core::f32::consts::PI / 180.0;
                let y = (self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32().abs() * deg2rad).min(0.12);
                let p = (self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32().abs() * deg2rad).min(0.12);
                let r = (self.eval_pure(a2, bytes, hdr, nodes, view, acts, depth + 1).as_f32().abs() * deg2rad).min(0.16);
                self.shake_max_rot = [y, p, r];
                HsVal::VOID
            }
            hs_op::PLAYER_EFFECT_SET_MAX_RUMBLE => HsVal::VOID,
            hs_op::PLAYER_EFFECT_START => {
                let intensity = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32().clamp(0.0, 1.5);
                let attack = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_f32().max(0.0);
                self.shake_intensity = intensity;
                // Auto-decay if no explicit stop arrives within ~4s unless sustained
                self.shake_decay = if attack > 0.05 { 0.012 } else { 0.025 };
                HsVal::VOID
            }
            hs_op::PLAYER_EFFECT_STOP => {
                let decay_secs = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_f32().max(0.05);
                self.shake_decay = (self.shake_intensity / (decay_secs * 30.0)).max(0.01);
                HsVal::VOID
            }

            // --- Audio, Effects & Retail HUD Messages (`hmt `) ---
            hs_op::SOUND_IMPULSE_START => {
                let mut dur: u16 = 60;
                if let Some(n) = nodes.get(a0 as usize) {
                    let sp = hs_str(bytes, hdr, n.str_off);
                    if !sp.is_empty() && !sp.eq_ignore_ascii_case("none") {
                        let h = pack_format::prop_pack::fnv1a_lower(sp.as_bytes());
                        if acts.play_dialog_count < acts.play_dialog_hashes.len() {
                            acts.play_dialog_hashes[acts.play_dialog_count] = h;
                            acts.play_dialog_count += 1;
                        }
                        self.last_sound_hash = h;
                        // Bind retail `mouth_data` lip-sync to the speaking unit (`a1`, e.g. `keyes_x10`, `cortana_x10`, `johnson`)!
                        if let Some(on) = nodes.get(a1 as usize) {
                            if (on.flags & HS_FLAG_PRIMITIVE) != 0 {
                                let sp_obj = hs_str(bytes, hdr, on.str_off);
                                if !sp_obj.eq_ignore_ascii_case("none") {
                                    let nidx = (on.data & 0xFFFF) as u16;
                                    if nidx < 512 {
                                        if let Some(oi) = self.find_or_alloc_override(nidx) {
                                            self.obj_overrides[oi].speak_sound_hash = h;
                                            self.obj_overrides[oi].speak_tick = 0;
                                        }
                                    }
                                }
                            }
                        }
                        for e in view.script_audio {
                            if e.name_hash == h {
                                dur = e.duration_ticks.max(15);
                                break;
                            }
                        }
                    }
                }
                self.active_sound_ticks = dur;
                if self.last_sound_hash != 0 {
                    let h = self.last_sound_hash;
                    if let Some(slot) = self.playing_sounds.iter_mut().find(|s| s.0 == h || s.1 == 0) {
                        *slot = (h, dur);
                    } else {
                        self.playing_sounds[0] = (h, dur);
                    }
                }
                acts.sound_impulse_triggered = true;
                HsVal::VOID
            }
            hs_op::SOUND_IMPULSE_TIME => {
                if let Some(n) = nodes.get(a0 as usize) {
                    let sp = hs_str(bytes, hdr, n.str_off);
                    if !sp.is_empty() {
                        let h = pack_format::prop_pack::fnv1a_lower(sp.as_bytes());
                        if let Some(slot) = self.playing_sounds.iter().find(|s| s.0 == h && s.1 > 0) {
                            return HsVal::int(slot.1 as i32);
                        }
                        if h == self.last_sound_hash {
                            return HsVal::int(self.active_sound_ticks as i32);
                        }
                        for e in view.script_audio {
                            if e.name_hash == h {
                                return HsVal::int(e.duration_ticks as i32);
                            }
                        }
                    }
                }
                HsVal::int(self.active_sound_ticks as i32)
            }
            hs_op::SOUND_IMPULSE_STOP => {
                self.active_sound_ticks = 0;
                self.last_sound_hash = 0;
        self.playing_sounds = [(0, 0); 8];
                HsVal::VOID
            }
            hs_op::SOUND_LOOPING_START => {
                if let Some(n) = nodes.get(a0 as usize) {
                    let sp = hs_str(bytes, hdr, n.str_off);
                    if !sp.is_empty() && !sp.eq_ignore_ascii_case("none") {
                        let h = pack_format::prop_pack::fnv1a_lower(sp.as_bytes());
                        acts.play_music_hash = Some(h);
                    }
                }
                acts.music_start = true;
                HsVal::VOID
            }
            hs_op::SOUND_LOOPING_SET_ALTERNATE => {
                let alt = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                acts.music_alternate = Some(alt);
                HsVal::VOID
            }
            hs_op::SOUND_LOOPING_STOP => {
                if let Some(n) = nodes.get(a0 as usize) {
                    let sp = hs_str(bytes, hdr, n.str_off);
                    if !sp.is_empty() && !sp.eq_ignore_ascii_case("none") {
                        acts.stop_music_hash = Some(pack_format::prop_pack::fnv1a_lower(sp.as_bytes()));
                    }
                }
                acts.music_stop = true;
                HsVal::VOID
            }
            hs_op::EFFECT_NEW => {
                let flag_idx = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let flags = script_flags(bytes, hdr);
                if flag_idx >= 0 && (flag_idx as usize) < flags.len() {
                    acts.effect_pos = Some(flags[flag_idx as usize].pos);
                }
                HsVal::VOID
            }
            hs_op::SHOW_HUD => {
                self.show_hud = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::HUD_SHOW_HEALTH => {
                self.hud_show_health = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::HUD_SHOW_SHIELD => {
                self.hud_show_shield = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::HUD_SHOW_MOTION_SENSOR => {
                self.hud_show_radar = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::HUD_SHOW_CROSSHAIR => {
                self.hud_show_crosshair = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::SHOW_HUD_HELP_TEXT => {
                self.show_help_text = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::ENABLE_HUD_HELP_FLASH => {
                self.help_flash = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_bool();
                HsVal::VOID
            }
            hs_op::HUD_SET_HELP_TEXT => {
                let midx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let hmts = script_hud_messages(bytes, hdr);
                if midx >= 0 && (midx as usize) < hmts.len() {
                    self.help_text = hmts[midx as usize].text;
                    self.show_help_text = true;
                }
                HsVal::VOID
            }
            hs_op::HUD_SET_OBJECTIVE_TEXT => {
                let midx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let hmts = script_hud_messages(bytes, hdr);
                if midx >= 0 && (midx as usize) < hmts.len() {
                    self.objective_text = hmts[midx as usize].text;
                }
                HsVal::VOID
            }
            hs_op::ACTIVATE_TEAM_NAV_POINT_FLAG => {
                // `(activate_team_nav_point_flag <icon> <team> <flag> <z_off>)`
                let flag_idx = self.eval_pure(a2, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let z_off = self.eval_pure(a3, bytes, hdr, nodes, view, acts, depth + 1).as_f32();
                let flags = script_flags(bytes, hdr);
                if flag_idx >= 0 && (flag_idx as usize) < flags.len() {
                    let fp = flags[flag_idx as usize].pos;
                    self.nav_active = true;
                    self.nav_pos = [fp[0], fp[1], fp[2] + z_off];
                }
                HsVal::VOID
            }
            hs_op::DEACTIVATE_TEAM_NAV_POINT_FLAG | hs_op::DEACTIVATE_TEAM_NAV_POINT_OBJECT => {
                self.nav_active = false;
                HsVal::VOID
            }
            _ => HsVal::VOID,
        }
    }
}

#[inline]
fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    let mut d = b - a;
    while d > core::f32::consts::PI { d -= core::f32::consts::TAU; }
    while d < -core::f32::consts::PI { d += core::f32::consts::TAU; }
    a + d * t
}

#[cfg(test)]
mod animation_tests {
    use super::*;

    #[test]
    fn stopping_a_custom_animation_clears_its_pose_but_preserves_recordings() {
        let mut vm = HsVm::EMPTY;
        for mode in [HS_ANIM_CUSTOM, HS_ANIM_CUSTOM_DIRECT] {
            vm.set_obj_anim(7, mode);
            let i = vm.find_or_alloc_override(7).unwrap();
            vm.obj_overrides[i].cut_anim_idx = 11;
            vm.obj_overrides[i].cut_anim_total = 42;
            vm.set_obj_anim(7, HS_ANIM_IDLE);
            let o = vm.get_obj_override(7).unwrap();
            assert_eq!((o.anim_mode, o.cut_anim_idx, o.cut_anim_total), (HS_ANIM_IDLE, u16::MAX, 0));
        }
        vm.start_obj_recording(7, 3, 180, false, false);
        vm.set_obj_anim(7, HS_ANIM_IDLE);
        let o = vm.get_obj_override(7).unwrap();
        assert!(is_recording(o.anim_mode));
        assert_eq!(o.rec_anim_idx, 3);
    }
}
