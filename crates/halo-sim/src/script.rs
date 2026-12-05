//! Phase 5 Zero-Alloc HaloScript Runtime, Trigger Volumes, Cutscenes & BSP Switch Controller.
//! `#![no_std]`, zero `alloc` — runs inside `World` and is timed by `cpu_script_ms` (<= 3 ms).

use crate::{World, MAX_BIPEDS};
use pack_format::{
    PackBspSwitch, PackCameraPoint, PackEncounter, PackFiringPos, PackScriptEntry, PackSpawnPoint,
    PackSquad, PackTriggerVolume, SCRIPT_ACT_AI_PLACE, SCRIPT_ACT_CINEMATIC, SCRIPT_ACT_GAME_WON,
    SCRIPT_ACT_SWITCH_BSP,
};

pub const MAX_SCRIPT_THREADS: usize = 32;
pub const MAX_SCRIPT_GLOBALS: usize = 64;

/// Exact Halo CE oriented 3D trigger volume test (`volume_test_object` / `volume_test_objects`).
/// Halo CE trigger volumes store `pos` as the box origin corner, with axes `forward`, `left = up x forward`, `up`,
/// and lengths `extents = [len_fwd, len_left, len_up]`.
pub fn volume_test_point(vol: &PackTriggerVolume, p: [f32; 3]) -> bool {
    let dx = p[0] - vol.pos[0];
    let dy = p[1] - vol.pos[1];
    let dz = p[2] - vol.pos[2];

    let f = vol.forward;
    let u = vol.up;
    // left = up x forward (right-handed Halo Z-up: Z x X = Y)
    let l = [
        u[1] * f[2] - u[2] * f[1],
        u[2] * f[0] - u[0] * f[2],
        u[0] * f[1] - u[1] * f[0],
    ];

    let pf = dx * f[0] + dy * f[1] + dz * f[2];
    if pf < 0.0 || pf > vol.extents[0] {
        return false;
    }
    let pl = dx * l[0] + dy * l[1] + dz * l[2];
    if pl < 0.0 || pl > vol.extents[1] {
        return false;
    }
    let pu = dx * u[0] + dy * u[1] + dz * u[2];
    pu >= -0.25 && pu <= vol.extents[2] + 0.25
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadState {
    Inactive = 0,
    Running = 1,
    Sleeping = 2,
    Done = 3,
}

#[derive(Clone, Copy, Debug)]
pub struct ScriptThread {
    pub state: ThreadState,
    pub rule_index: u16,
    pub sleep_ticks: u16,
    pub triggered: bool,
}

impl ScriptThread {
    pub const EMPTY: Self = Self {
        state: ThreadState::Inactive,
        rule_index: 0,
        sleep_ticks: 0,
        triggered: false,
    };
}

/// Active cutscene camera override (Step 5.9).
#[derive(Clone, Copy, Debug, Default)]
pub struct CutsceneState {
    pub active: bool,
    pub ticks_remaining: u16,
    pub camera_pos: [f32; 3],
    pub camera_orient: [f32; 3],
    pub end_player_pos: [f32; 3],
    pub has_end_pos: bool,
}

/// Output actions produced by one 30 Hz tick of `ScriptVm`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScriptStepResult {
    /// Request background loader thread to prefetch this BSP into the free 9 MB slot.
    pub prefetch_bsp: Option<u16>,
    /// Request immediate atomic slot switch to this BSP (`switch_bsp`).
    pub switch_to_bsp: Option<u16>,
    /// Encounter indices activated by `ai_place` this tick (up to 4).
    pub spawn_encounters: [i16; 4],
    pub spawn_encounter_count: usize,
    pub mission_won: bool,
    pub cutscene_skipped: bool,
}

/// Deterministic zero-alloc HaloScript VM state stored inside `World`.
#[derive(Clone, Copy, Debug)]
pub struct ScriptVm {
    pub current_bsp: u16,
    pub globals: [i32; MAX_SCRIPT_GLOBALS],
    pub threads: [ScriptThread; MAX_SCRIPT_THREADS],
    /// Bitmask of already-spawned encounters (up to 64 encounters per mission).
    pub spawned_encounters_mask: u64,
    /// Bitmask of BSP indices whose startup encounter rules have run.
    pub visited_bsps_mask: u32,
    pub cutscene: CutsceneState,
    pub mission_won: bool,
    pub switches_triggered: u32,
    /// Logged count of stubbed calls (`sound_`, `hud_`, `game_save` — Step 5.5).
    pub stub_calls_logged: u32,
    pub initialized: bool,
}

impl ScriptVm {
    pub const EMPTY: Self = Self {
        current_bsp: 0,
        globals: [0; MAX_SCRIPT_GLOBALS],
        threads: [ScriptThread::EMPTY; MAX_SCRIPT_THREADS],
        spawned_encounters_mask: 0,
        visited_bsps_mask: 0,
        cutscene: CutsceneState {
            active: false,
            ticks_remaining: 0,
            camera_pos: [0.0; 3],
            camera_orient: [0.0; 3],
            end_player_pos: [0.0; 3],
            has_end_pos: false,
        },
        mission_won: false,
        switches_triggered: 0,
        stub_calls_logged: 0,
        initialized: false,
    };

    pub fn reset(&mut self) {
        *self = Self::EMPTY;
    }

    /// Log a stubbed family call (`sound_`, `hud_`, `game_save` — Step 5.5) and return default `0`.
    pub fn call_stub(&mut self) -> i32 {
        self.stub_calls_logged = self.stub_calls_logged.wrapping_add(1);
        0
    }

    /// Start a scripted cutscene shot using a cooked `PackCameraPoint` (Step 5.9).
    pub fn start_cutscene(&mut self, cam: &PackCameraPoint, duration_ticks: u16, end_player_pos: Option<[f32; 3]>) {
        self.cutscene.active = true;
        self.cutscene.ticks_remaining = duration_ticks;
        self.cutscene.camera_pos = cam.pos;
        self.cutscene.camera_orient = cam.orient;
        if let Some(ep) = end_player_pos {
            self.cutscene.end_player_pos = ep;
            self.cutscene.has_end_pos = true;
        } else {
            self.cutscene.has_end_pos = false;
        }
    }

    /// Notify VM that `halo-psp` completed a `switch_bsp(new_bsp)` slot swap.
    pub fn complete_bsp_switch(&mut self, new_bsp: u16) {
        self.current_bsp = new_bsp;
        self.switches_triggered = self.switches_triggered.wrapping_add(1);
    }

    /// Step all active script threads, trigger volumes, cutscenes, and BSP switch/prefetch checks.
    pub fn step(
        &mut self,
        player_pos: &mut [f32; 3],
        start_pressed: bool,
        triggers: &[PackTriggerVolume],
        cameras: &[PackCameraPoint],
        switches: &[PackBspSwitch],
        rules: &[PackScriptEntry],
    ) -> ScriptStepResult {
        let mut res = ScriptStepResult {
            spawn_encounters: [-1; 4],
            ..ScriptStepResult::default()
        };

        // 1. Step active cutscene (Step 5.9: Start button skips cleanly to exact end state!)
        if self.cutscene.active {
            if start_pressed || self.cutscene.ticks_remaining <= 1 {
                if self.cutscene.has_end_pos {
                    *player_pos = self.cutscene.end_player_pos;
                }
                self.cutscene.active = false;
                self.cutscene.ticks_remaining = 0;
                res.cutscene_skipped = start_pressed;
            } else {
                self.cutscene.ticks_remaining -= 1;
            }
        }

        // 2. Initialize startup threads on first tick
        if !self.initialized {
            self.initialized = true;
            let mut slot = 0usize;
            for (ri, r) in rules.iter().enumerate() {
                if slot >= MAX_SCRIPT_THREADS {
                    break;
                }
                if r.script_type == 0 || r.script_type == 2 {
                    self.threads[slot] = ScriptThread {
                        state: ThreadState::Running,
                        rule_index: ri as u16,
                        sleep_ticks: 0,
                        triggered: false,
                    };
                    slot += 1;
                }
            }
        }

        let cur_bsp = self.current_bsp;
        let p = *player_pos;

        // 3. Check BSP switch prefetch (load-start points) & active trigger volumes (Steps 5.6, 5.7, 5.8)
        for sw in switches {
            if sw.from_bsp != cur_bsp {
                continue;
            }
            // Check exact trigger volume containment for immediate `switch_bsp`
            if let Some(vol) = triggers.get(sw.trigger_index as usize) {
                if volume_test_point(vol, p) {
                    res.switch_to_bsp = Some(sw.to_bsp);
                    break;
                }
            }
            // Check load-start proximity for background streaming into inactive 9 MB slot
            let dx = p[0] - sw.load_start_pos[0];
            let dy = p[1] - sw.load_start_pos[1];
            let dz = p[2] - sw.load_start_pos[2];
            let r = (sw.load_radius_wu_x10 as f32) * 0.1;
            if dx * dx + dy * dy + dz * dz <= r * r {
                res.prefetch_bsp = Some(sw.to_bsp);
            }
        }

        // 4. Advance script threads (sleep / sleep_until / ai_place / cinematic / game_won)
        for ti in 0..MAX_SCRIPT_THREADS {
            let th = &mut self.threads[ti];
            match th.state {
                ThreadState::Inactive | ThreadState::Done => continue,
                ThreadState::Sleeping => {
                    if th.sleep_ticks > 0 {
                        th.sleep_ticks -= 1;
                    }
                    if th.sleep_ticks == 0 {
                        th.state = ThreadState::Running;
                    }
                    continue;
                }
                ThreadState::Running => {}
            }

            let Some(rule) = rules.get(th.rule_index as usize) else {
                th.state = ThreadState::Done;
                continue;
            };
            if rule.bsp_index >= 0 && rule.bsp_index as u16 != cur_bsp {
                continue;
            }
            // Optional trigger volume gate (`sleep_until (volume_test_objects ...)`)
            if rule.trigger_index >= 0 {
                let inside = triggers
                    .get(rule.trigger_index as usize)
                    .map_or(false, |v| volume_test_point(v, p));
                if !inside {
                    continue;
                }
            }

            match rule.action_kind {
                SCRIPT_ACT_AI_PLACE => {
                    let enc_idx = rule.arg0 as usize;
                    if enc_idx < 64 && (self.spawned_encounters_mask & (1u64 << enc_idx)) == 0 {
                        if res.spawn_encounter_count < 4 {
                            self.spawned_encounters_mask |= 1u64 << enc_idx;
                            res.spawn_encounters[res.spawn_encounter_count] = enc_idx as i16;
                            res.spawn_encounter_count += 1;
                            th.state = ThreadState::Done;
                        }
                    } else {
                        th.state = ThreadState::Done;
                    }
                }
                SCRIPT_ACT_SWITCH_BSP => {
                    res.switch_to_bsp = Some(rule.arg0 as u16);
                    th.sleep_ticks = 30;
                    th.state = ThreadState::Sleeping;
                }
                SCRIPT_ACT_CINEMATIC => {
                    th.state = ThreadState::Done;
                    if let Some(cam) = cameras.get(rule.arg0 as usize) {
                        let dur = (rule.arg1 as u16).max(30);
                        self.start_cutscene(cam, dur, None);
                    }
                }
                SCRIPT_ACT_GAME_WON => {
                    self.mission_won = true;
                    res.mission_won = true;
                    th.state = ThreadState::Done;
                }
                _ => {
                    th.state = ThreadState::Done;
                }
            }
        }

        self.visited_bsps_mask |= 1u32 << (cur_bsp.min(31));
        res
    }
}

impl World {
    /// Count living AI actors on a given team (`ai_living_count`, Step 5.4).
    pub fn ai_living_count(&self, team: u8) -> u32 {
        let mut cnt = 0u32;
        for i in 0..MAX_BIPEDS {
            if i != self.player_index && self.bipeds[i].active && self.bipeds[i].health > 0.0 && self.bipeds[i].team == team {
                cnt += 1;
            }
        }
        cnt
    }

    /// Step HaloScript VM and execute any `ai_place` encounter spawns (Steps 5.2–5.9).
    /// Timed separately from `step_ai` and `tick_pad` so `cpu_script_ms` measures script cost directly.
    pub fn step_scripts(
        &mut self,
        start_pressed: bool,
        triggers: &[PackTriggerVolume],
        cameras: &[PackCameraPoint],
        switches: &[PackBspSwitch],
        rules: &[PackScriptEntry],
        encounters: &[PackEncounter],
        squads: &[PackSquad],
        spawns: &[PackSpawnPoint],
        fps: &[PackFiringPos],
    ) -> ScriptStepResult {
        let mut ppos = self.bipeds[self.player_index].pos;
        let res = self.script_vm.step(&mut ppos, start_pressed, triggers, cameras, switches, rules);
        self.bipeds[self.player_index].pos = ppos;

        // Execute `ai_place` encounters (capped so active bipeds stay cleanly inside pool budget)
        for k in 0..res.spawn_encounter_count {
            let ei = res.spawn_encounters[k];
            if ei >= 0 && (ei as usize) < encounters.len() {
                let cur_live = self.bipeds.iter().filter(|b| b.active && b.health > 0.0).count();
                if cur_live < 22 {
                    let _ = self.spawn_encounter(&encounters[ei as usize], squads, spawns, fps);
                }
            }
        }
        res
    }
}
