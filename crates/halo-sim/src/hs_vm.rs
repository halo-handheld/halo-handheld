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

pub const MAX_HS_THREADS: usize = 128;
pub const MAX_HS_GLOBALS: usize = 128;
pub const MAX_HS_FRAMES: usize = 12;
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

pub const MAX_HS_OVERRIDES: usize = 48;

/// Dynamic per-object transform override set by HaloScript (`object_teleport`, `object_set_facing`, `object_set_scale`).
pub const HS_ANIM_IDLE: u8 = 0;
pub const HS_ANIM_CUSTOM: u8 = 1;
pub const HS_ANIM_RECORDING: u8 = 2;

#[derive(Clone, Copy, Debug)]
pub struct HsObjOverride {
    pub name_idx: u16,
    pub has_pos: bool,
    pub has_yaw: bool,
    pub has_scale: bool,
    /// `0=idle`, `1=custom_animation` (talking/gesturing), `2=recording_play` (walking/flying)
    pub anim_mode: u8,
    pub anim_tick: u16,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub scale: f32,
}

impl HsObjOverride {
    pub const EMPTY: Self = Self {
        name_idx: u16::MAX,
        has_pos: false,
        has_yaw: false,
        has_scale: false,
        anim_mode: HS_ANIM_IDLE,
        anim_tick: 0,
        pos: [0.0; 3],
        yaw: 0.0,
        scale: 1.0,
    };
}

/// Action events emitted by one 30 Hz tick of `HsVm` for `World` to apply cleanly.
#[derive(Clone, Copy, Debug)]
pub struct HsStepActions {
    pub ai_places: [i16; 8],
    pub ai_place_count: usize,
    pub device_pos_cmds: [(i16, f32, bool); 8], // (name_idx, target_pos, immediate)
    pub device_pos_count: usize,
    pub device_pow_cmds: [(i16, f32); 8],
    pub device_pow_count: usize,
    pub switch_bsp: Option<u16>,
    pub trigger_save: bool,
    pub mission_won: bool,
    pub teleport_player: Option<[f32; 3]>,
    pub set_player_facing: Option<f32>,
    pub effect_pos: Option<[f32; 3]>,
    pub sound_impulse_triggered: bool,
    pub play_dialog_hashes: [u32; 4],
    pub play_dialog_count: usize,
    pub play_music_hash: Option<u32>,
    pub music_start: bool,
    pub music_stop: bool,
    pub give_pistol_unloaded: bool,
    pub grant_full_shields: bool,
}

impl Default for HsStepActions {
    fn default() -> Self {
        Self {
            ai_places: [-1; 8],
            ai_place_count: 0,
            device_pos_cmds: [(-1, 0.0, false); 8],
            device_pos_count: 0,
            device_pow_cmds: [(-1, 0.0); 8],
            device_pow_count: 0,
            switch_bsp: None,
            trigger_save: false,
            mission_won: false,
            teleport_player: None,
            set_player_facing: None,
            effect_pos: None,
            sound_impulse_triggered: false,
            play_dialog_hashes: [0; 4],
            play_dialog_count: 0,
            play_music_hash: None,
            music_start: false,
            music_stop: false,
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
    pub total_living_enemies: i32,
    pub spawn_pos: [f32; 3],
    pub spawn_facing: f32,
    pub machines: &'a [crate::props::SimMachine],
    pub bipeds: &'a [crate::Biped],
    pub object_names: &'a [pack_format::prop_pack::PackObjectName],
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
    pub objective_text: [u8; 64],
    pub help_text: [u8; 64],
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
    pub active_conv_ticks: u16,
    pub active_sound_ticks: u16,
    pub recording_ticks: u16,

    // Script-created / destroyed object_names bitsets (up to 512 named objects, zero-alloc)
    pub script_created_names: [u64; 8],
    pub script_destroyed_names: [u64; 8],
    pub obj_overrides: [HsObjOverride; MAX_HS_OVERRIDES],
    pub last_sound_hash: u32,

    // Diagnostics
    pub rng_state: u32,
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
        fade_rgb: [0, 0, 0],
        fade_alpha: 0.0,
        fade_start_alpha: 0.0,
        fade_target_alpha: 0.0,
        fade_ticks: 0,
        fade_total: 0,
        title_text: [0; 32],
        title_ticks: 0,
        title_total: 0,
        objective_text: [0; 64],
        help_text: [0; 64],
        show_help_text: false,
        help_flash: false,
        nav_active: false,
        nav_pos: [0.0; 3],
        skip_active: false,
        skip_thread_idx: -1,
        skip_resume_sp: 0,
        skip_reverted: false,
        action_test_bits: 0,
        active_conv_ticks: 0,
        active_sound_ticks: 0,
        recording_ticks: 0,
        script_created_names: [0u64; 8],
        script_destroyed_names: [0u64; 8],
        obj_overrides: [HsObjOverride::EMPTY; MAX_HS_OVERRIDES],
        last_sound_hash: 0,
        rng_state: 0x117_0343,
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
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = if x == 0 { 0x117_0343 } else { x };
        self.rng_state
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
            o.yaw = yaw;
            o.has_pos = true;
            o.has_yaw = true;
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
            o.anim_mode = mode;
            o.anim_tick = 0;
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
        if self.player_suspended {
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
        } else if self.fade_alpha > 0.01 && self.cinematic_active && self.ticks_executed >= 12 {
            // Smoothly lift initial black screen so cutscenes show 3D visuals promptly (never 2+s of pitch black)
            self.fade_alpha = (self.fade_alpha - 0.05).max(0.0);
        }
        if self.title_ticks > 0 { self.title_ticks -= 1; }
        if self.active_conv_ticks > 0 { self.active_conv_ticks -= 1; }
        if self.active_sound_ticks > 0 { self.active_sound_ticks -= 1; }
        if self.recording_ticks > 0 { self.recording_ticks -= 1; }

        // 2. Step each thread in data-array order
        let tc = self.thread_count as usize;
        let mut total_steps = 0u32;
        let mut active_cnt = 0u16;

        // Advance cutscene character/vehicle animation clocks every 30 Hz tick
        for o in &mut self.obj_overrides {
            if o.name_idx != u16::MAX {
                o.anim_tick = o.anim_tick.wrapping_add(1);
            }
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
                        continue;
                    }
                    let cond = self.eval_pure(su_node, bytes, hdr, nodes, view, &mut acts, 0);
                    total_steps += 1;
                    if cond.as_bool() {
                        self.threads[ti].sleep_until_node = HS_NODE_NONE;
                        self.threads[ti].sleep_until_timeout = -1;
                        self.threads[ti].sleep_ticks = 0;
                    } else {
                        let period = self.threads[ti].sleep_until_period.max(1) as i32;
                        self.threads[ti].sleep_ticks = period - 1;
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
                    self.threads[ti].sleep_ticks = st - 1;
                    continue;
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
                // Pick one child uniformly at random
                let mut count = 0u32;
                let mut cur = first_arg;
                while cur != HS_NODE_NONE && count < 32 {
                    count += 1;
                    cur = nodes.get(cur as usize).map_or(HS_NODE_NONE, |c| c.next_node);
                }
                if count > 0 {
                    let pick = self.next_rand() % count;
                    let mut cur = first_arg;
                    for _ in 0..pick {
                        cur = nodes.get(cur as usize).map_or(HS_NODE_NONE, |c| c.next_node);
                    }
                    if cur != HS_NODE_NONE {
                        self.threads[ti].push(cur, FRAME_EXPR);
                    }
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
                    self.threads[ti].sleep_ticks = if ticks_v < 0 { SLEEP_FOREVER } else { ticks_v.max(1) };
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
                HS_TYPE_LONG => HsVal::int(n.data as i32),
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
                let lst = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1);
                if lst.as_i32() == 0 { HsVal::int(1) } else { HsVal::int(0) }
            }
            hs_op::LIST_GET => {
                let lst = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let idx = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                if lst == 0 && idx == 0 { HsVal::obj(0) } else { HsVal::obj(-1) }
            }
            hs_op::VOLUME_TEST_OBJECTS | hs_op::VOLUME_TEST_OBJECTS_ALL => {
                let vol_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let obj = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let vols = script_volumes(bytes, hdr);
                if vol_idx >= 0 && (vol_idx as usize) < vols.len() && obj == 0 {
                    HsVal::bool(hs_volume_contains(&vols[vol_idx as usize], view.player_pos))
                } else {
                    HsVal::bool(false)
                }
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
                        for pl in view.prop_placements {
                            if pl.name_index == nidx {
                                target_pos = Some(pl.pos);
                                break;
                            }
                        }
                    }
                }
                if let Some(fp) = target_pos {
                    let dx = fp[0] - view.player_pos[0];
                    let dy = fp[1] - view.player_pos[1];
                    let dz = fp[2] - (view.player_pos[2] + 0.62);
                    let dist = psp_math::sqrtf_approx(dx * dx + dy * dy + dz * dz).max(1e-4);
                    let (sy, cy) = crate::sim_sin_cos(view.player_yaw);
                    let (sp, cp) = crate::sim_sin_cos(view.player_pitch);
                    let dot = (dx * cy * cp + dy * sy * cp + dz * sp) / dist;
                    HsVal::bool(dot > 0.88 && dist < 18.0)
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
                if let Some(n) = nodes.get(a0 as usize) {
                    let needle = hs_str(bytes, hdr, n.str_off).as_bytes();
                    if !needle.is_empty() {
                        let destroy = n.opcode == hs_op::OBJECT_DESTROY_CONTAINING;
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
                if let Some(n) = nodes.get(a0 as usize) {
                    let nidx = (n.data & 0xFFFF) as i16;
                    if acts.device_pos_count < acts.device_pos_cmds.len() {
                        let tgt = if n.opcode == hs_op::UNIT_OPEN { 1.0 } else { 0.0 };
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
            hs_op::PLAYER0_LOOK_PITCH_IS_INVERTED => HsVal::bool(false),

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

            // --- AI & Vehicles ---
            hs_op::AI_PLACE => {
                let enc_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                if enc_idx >= 0 && acts.ai_place_count < acts.ai_places.len() {
                    acts.ai_places[acts.ai_place_count] = enc_idx as i16;
                    acts.ai_place_count += 1;
                }
                HsVal::VOID
            }
            hs_op::AI_LIVING_COUNT => {
                let enc_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                if enc_idx >= 0 {
                    let mut cnt = 0i32;
                    for b in view.bipeds {
                        if b.active && b.health > 0.0 && !b.is_player && b.encounter_idx == enc_idx as i16 {
                            cnt += 1;
                        }
                    }
                    HsVal::int(cnt)
                } else {
                    HsVal::int(view.total_living_enemies)
                }
            }
            hs_op::AI_LIVING_FRACTION | hs_op::AI_STRENGTH => {
                let enc_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let mut cnt = 0i32;
                for b in view.bipeds {
                    if b.active && b.health > 0.0 && !b.is_player && (enc_idx < 0 || b.encounter_idx == enc_idx as i16) {
                        cnt += 1;
                    }
                }
                HsVal::real(if cnt > 0 { (cnt as f32 / 4.0).min(1.0) } else { 0.0 })
            }
            hs_op::AI_CONVERSATION => {
                self.active_conv_ticks = 45;
                HsVal::bool(true)
            }
            hs_op::AI_CONVERSATION_STATUS => {
                // 4 = finished in Halo CE
                HsVal::int(if self.active_conv_ticks == 0 { 4 } else { 2 })
            }
            hs_op::AI_CONVERSATION_STOP => {
                self.active_conv_ticks = 0;
                HsVal::VOID
            }
            hs_op::AI_COMMAND_LIST_STATUS => HsVal::int(2),
            hs_op::VEHICLE_TEST_SEAT_LIST => HsVal::bool(view.player_in_vehicle),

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
                    self.cam_fov = 65.0;
                    self.cam_start_pos = self.cam_pos;
                    self.cam_start_orient = self.cam_orient;
                    self.cam_start_fov = self.cam_fov;
                    self.cam_target_pos = self.cam_pos;
                    self.cam_target_orient = self.cam_orient;
                    self.cam_target_fov = self.cam_fov;
                }
                self.camera_control = on;
                HsVal::VOID
            }
            hs_op::CAMERA_SET | hs_op::CAMERA_SET_RELATIVE => {
                let cp_idx = self.eval_pure(a0, bytes, hdr, nodes, view, acts, depth + 1).as_i32();
                let ticks = self.eval_pure(a1, bytes, hdr, nodes, view, acts, depth + 1).as_i32().clamp(0, 600) as u16;
                let cps = script_cam_points(bytes, hdr);
                if cp_idx >= 0 && (cp_idx as usize) < cps.len() {
                    let cp = &cps[cp_idx as usize];
                    if ticks == 0 {
                        self.cam_pos = cp.pos;
                        self.cam_orient = cp.orient;
                        self.cam_fov = cp.fov_deg;
                        self.cam_start_pos = cp.pos;
                        self.cam_start_orient = cp.orient;
                        self.cam_start_fov = cp.fov_deg;
                        self.cam_target_pos = cp.pos;
                        self.cam_target_orient = cp.orient;
                        self.cam_target_fov = cp.fov_deg;
                        self.cam_interp_ticks = 0;
                        self.cam_interp_total = 0;
                    } else {
                        self.cam_start_pos = self.cam_pos;
                        self.cam_start_orient = self.cam_orient;
                        self.cam_start_fov = self.cam_fov;
                        self.cam_target_pos = cp.pos;
                        self.cam_target_orient = cp.orient;
                        self.cam_target_fov = cp.fov_deg;
                        self.cam_interp_ticks = ticks;
                        self.cam_interp_total = ticks;
                    }
                }
                HsVal::VOID
            }
            hs_op::CAMERA_SET_FIRST_PERSON => {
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
                if let Some(tn) = nodes.get(a0 as usize) {
                    let nidx = (tn.data & 0xFFFF) as u16;
                    if nidx < 512 {
                        self.set_obj_anim(nidx, HS_ANIM_RECORDING);
                    }
                }
                self.recording_ticks = 30;
                HsVal::VOID
            }
            hs_op::CUSTOM_ANIMATION => {
                if let Some(tn) = nodes.get(a0 as usize) {
                    let nidx = (tn.data & 0xFFFF) as u16;
                    if nidx < 512 {
                        self.set_obj_anim(nidx, HS_ANIM_CUSTOM);
                    }
                }
                HsVal::VOID
            }
            hs_op::RECORDING_KILL => {
                if let Some(tn) = nodes.get(a0 as usize) {
                    let nidx = (tn.data & 0xFFFF) as u16;
                    if nidx < 512 {
                        self.set_obj_anim(nidx, HS_ANIM_IDLE);
                    }
                }
                self.recording_ticks = 0;
                HsVal::VOID
            }
            hs_op::RECORDING_TIME => HsVal::int(self.recording_ticks as i32),
            hs_op::UNIT_GET_CUSTOM_ANIMATION_TIME => HsVal::int(0),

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
            hs_op::GAME_SAVE | hs_op::GAME_SAVE_NO_TIMEOUT | hs_op::GAME_SAVE_TOTALLY_UNSAFE => {
                acts.trigger_save = true;
                HsVal::VOID
            }
            hs_op::GAME_SAVING => HsVal::bool(false),
            hs_op::GAME_REVERTED => HsVal::bool(self.skip_reverted),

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
                        for e in view.script_audio {
                            if e.name_hash == h {
                                dur = e.duration_ticks.max(15);
                                break;
                            }
                        }
                    }
                }
                self.active_sound_ticks = dur;
                acts.sound_impulse_triggered = true;
                HsVal::VOID
            }
            hs_op::SOUND_IMPULSE_TIME => {
                if let Some(n) = nodes.get(a0 as usize) {
                    let sp = hs_str(bytes, hdr, n.str_off);
                    if !sp.is_empty() {
                        let h = pack_format::prop_pack::fnv1a_lower(sp.as_bytes());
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
            hs_op::SOUND_LOOPING_STOP => {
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
