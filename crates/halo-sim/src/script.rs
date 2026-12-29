//! Phase 5 Zero-Alloc HaloScript Runtime, Trigger Volumes, Cutscenes & BSP Switch Controller.
//! `#![no_std]`, zero `alloc` — runs inside `World` and is timed by `cpu_script_ms` (<= 3 ms).

use crate::{World, MAX_BIPEDS};
use pack_format::{
    PackBspSwitch, PackCameraPoint, PackEncounter, PackFiringPos, PackScriptEntry, PackSpawnPoint,
    PackSquad, PackTriggerVolume, SCRIPT_ACT_AI_PLACE, SCRIPT_ACT_CINEMATIC, SCRIPT_ACT_GAME_WON,
    SCRIPT_ACT_SWITCH_BSP,
};

pub const MAX_SCRIPT_THREADS: usize = 32;

pub const BANNER_NONE: u8 = 0;
pub const BANNER_CHAPTER: u8 = 1;
pub const BANNER_OBJECTIVE: u8 = 2;
pub const BANNER_CHECKPOINT: u8 = 3;
pub const BANNER_MISSION_COMPLETE: u8 = 4;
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
    pub trigger_checkpoint: bool,
    pub advance_next_mission: bool,
}

/// Deterministic zero-alloc HaloScript VM state stored inside `World`.
#[derive(Clone, Copy, Debug)]
pub struct ScriptVm {
    pub current_bsp: u16,
    pub globals: [i32; MAX_SCRIPT_GLOBALS],
    pub threads: [ScriptThread; MAX_SCRIPT_THREADS],
    /// Bitmask of already-spawned encounters (up to 64 encounters per mission).
    pub spawned_encounters_mask: u64,
    pub original_counts: [u16; crate::groups::MAX_SQUADS],
    /// Bitmask of BSP indices whose startup encounter rules have run.
    pub visited_bsps_mask: u32,
    pub cutscene: CutsceneState,
    pub mission_won: bool,
    pub switches_triggered: u32,
    /// Logged count of stubbed calls (`sound_`, `hud_`, `game_save` — Step 5.5).
    pub stub_calls_logged: u32,
    pub initialized: bool,
    pub mission_id: u8,
    pub mission_ticks: u32,
    pub stage: u8,
    pub stage_sleep_ticks: u16,
    pub objective_index: u8,
    pub banner_kind: u8,
    pub banner_ticks: u16,
    pub pending_checkpoint: bool,
    /// OpenCE C1-C5 safe-checkpoint evaluator (`main/main.c:main_save_map_private`).
    pub save_pending: bool,
    pub save_no_timeout: bool,
    pub save_timeout_ticks: u16,
    pub safe_check_ticks: u8,
    pub safe_streak: u8,
    pub saw_enemies: bool,
    pub mission_complete_countdown: u16,
    pub ready_for_next_mission: bool,
}

impl ScriptVm {
    pub const EMPTY: Self = Self {
        current_bsp: 0,
        globals: [0; MAX_SCRIPT_GLOBALS],
        threads: [ScriptThread::EMPTY; MAX_SCRIPT_THREADS],
        spawned_encounters_mask: 0,
        original_counts: [0; crate::groups::MAX_SQUADS],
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
        mission_id: 0,
        mission_ticks: 0,
        stage: 0,
        stage_sleep_ticks: 0,
        objective_index: 0,
        banner_kind: BANNER_NONE,
        banner_ticks: 0,
        pending_checkpoint: false,
        save_pending: false,
        save_no_timeout: false,
        save_timeout_ticks: 0,
        safe_check_ticks: 0,
        safe_streak: 0,
        saw_enemies: false,
        mission_complete_countdown: 0,
        ready_for_next_mission: false,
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
        let m = pack_format::campaign::mission_by_id(self.mission_id);
        let obj = if m.bsp_count <= 2 {
            (new_bsp as u8).min(3)
        } else {
            (((new_bsp as u32) * 3) / (m.bsp_count.saturating_sub(1).max(1) as u32)).min(3) as u8
        };
        if obj > self.objective_index {
            self.objective_index = obj;
        }
        self.trigger_game_save();
    }

    /// Ported HaloScript `game_save` / `game_save_no_timeout` (Step 9.3).
    /// OpenCE C1-C5: request a safe checkpoint (240-tick timeout unless `no_timeout` is set).
    pub fn request_game_save(&mut self, no_timeout: bool, unsafe_immediate: bool) {
        if unsafe_immediate {
            self.trigger_game_save();
            return;
        }
        self.save_pending = true;
        self.save_no_timeout = no_timeout;
        self.save_timeout_ticks = 240; // 8.0s OpenCE default timeout
        self.safe_check_ticks = 10;
        self.safe_streak = 0;
    }

    /// Step OpenCE C1-C5 10-tick safe-interval checkpoint check (`>= 3` consecutive safe checks).
    /// Returns `true` on the tick a safe checkpoint commits.
    pub fn step_safe_checkpoint(&mut self, is_safe_now: bool) -> bool {
        if !self.save_pending {
            return false;
        }
        if !self.save_no_timeout {
            if self.save_timeout_ticks > 0 {
                self.save_timeout_ticks -= 1;
            } else {
                self.save_pending = false;
                self.safe_streak = 0;
                return false;
            }
        }
        if self.safe_check_ticks > 0 {
            self.safe_check_ticks -= 1;
            return false;
        }
        self.safe_check_ticks = 10; // OpenCE 10-tick check cadence
        if is_safe_now {
            self.safe_streak = self.safe_streak.saturating_add(1);
            if self.safe_streak >= 3 {
                self.save_pending = false;
                self.safe_streak = 0;
                self.trigger_game_save();
                return true;
            }
        } else {
            self.safe_streak = 0;
        }
        false
    }

    pub fn trigger_game_save(&mut self) {
        self.pending_checkpoint = true;
        self.banner_kind = BANNER_CHECKPOINT;
        self.banner_ticks = 75; // 2.5 seconds at 30 Hz
    }

    /// Ported HaloScript `hud_set_objective_text` (Step 9.2).
    pub fn set_objective(&mut self, obj_idx: u8) {
        self.objective_index = obj_idx.min(3);
        self.banner_kind = BANNER_OBJECTIVE;
        self.banner_ticks = 105; // 3.5 seconds at 30 Hz
    }

    /// Current mission objective string from the extensible `CAMPAIGN_MISSIONS` registry.
    pub fn current_objective_text(&self) -> &'static str {
        let m = pack_format::campaign::mission_by_id(self.mission_id);
        m.objectives[(self.objective_index as usize).min(3)]
    }

    /// Advance deterministic 30 Hz campaign script timings, wave sleeps, objectives, checkpoints,
    /// and mission completion -> next-mission handoff (works identically for all 10 campaign maps!).
    pub fn step_campaign_timings(
        &mut self,
        living_hostiles: u32,
        allow_legacy_autosave: bool,
        audio_queue: &mut crate::audio::AudioQueue,
    ) -> (bool, bool) {
        self.mission_ticks = self.mission_ticks.wrapping_add(1);
        if self.banner_ticks > 0 {
            self.banner_ticks -= 1;
            if self.banner_ticks == 0 {
                self.banner_kind = BANNER_NONE;
            }
        }
        // Multiplayer maps use `mp_winner` / `mp_objective` — never run campaign wave logic,
        // autosave checkpoints, campaign music/dialog, or `MISSION COMPLETE` -> MainMenu handoffs!
        if pack_format::campaign::MpMatchConfig::is_mp_mission(self.mission_id) {
            return (false, false);
        }
        let m = pack_format::campaign::mission_by_id(self.mission_id);
        if living_hostiles > 0 {
            self.saw_enemies = true;
        }

        // Opening scripted campaign timeline (exact 30 Hz beats)
        if self.mission_ticks == 1 {
            self.banner_kind = BANNER_CHAPTER;
            self.banner_ticks = 120; // 4.0s chapter title card
            if !audio_queue.music_playing {
                audio_queue.script_sound_looping_start(pack_format::SoundId::MusicLoop, 0.55);
            }
        } else if self.mission_ticks == 30 {
            if !audio_queue.dialog_intro_played {
                audio_queue.dialog_intro_played = true;
                audio_queue.script_sound_impulse_start(pack_format::SoundId::DialogIntro, None, 0.95);
            }
        } else if self.mission_ticks == 125 {
            self.set_objective(0);
        } else if self.mission_ticks == 180 && allow_legacy_autosave {
            // Legacy fallback initial checkpoint (only when retail HaloScript VM isn't driving mission saves!)
            self.trigger_game_save();
        }

        // HaloScript `sleep(ticks)` timer between combat waves / mission stages
        if self.stage_sleep_ticks > 0 {
            self.stage_sleep_ticks -= 1;
        } else if !self.mission_won && self.saw_enemies && living_hostiles == 0 {
            let on_final_bsp = self.current_bsp + 1 >= (m.bsp_count as u16);
            if on_final_bsp && self.stage >= 1 {
                self.mission_won = true;
                self.banner_kind = BANNER_MISSION_COMPLETE;
                self.banner_ticks = 120;
                self.mission_complete_countdown = 105; // 3.5s victory beat before next mission
            } else if self.stage < 3 {
                self.stage += 1;
                self.stage_sleep_ticks = 60; // 2.0s HaloScript sleep between waves
                self.saw_enemies = false;
                if !audio_queue.dialog_combat_played {
                    audio_queue.dialog_combat_played = true;
                    audio_queue.script_sound_impulse_start(pack_format::SoundId::DialogCombat, None, 0.9);
                }
                let next_obj = (self.objective_index + 1).min(3);
                self.set_objective(next_obj);
                self.pending_checkpoint = true;
            }
        }

        let mut advance_next = false;
        if self.mission_won {
            if self.mission_complete_countdown > 0 {
                self.mission_complete_countdown -= 1;
                if self.mission_complete_countdown == 0 {
                    self.ready_for_next_mission = true;
                    advance_next = true;
                }
            }
        }

        let do_chk = self.pending_checkpoint;
        self.pending_checkpoint = false;
        (do_chk, advance_next)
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
        if pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id) {
            let _ = self.script_vm.step_campaign_timings(0, false, &mut self.audio_queue);
            return ScriptStepResult::default();
        }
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
        let hostiles = self.ai_living_count(crate::ai::TEAM_COVENANT);
        let allow_legacy_autosave = !self.hs_vm.loaded && self.bipeds[self.player_index].health > 20.0;
        let (do_chk, adv_next) = self.script_vm.step_campaign_timings(hostiles, allow_legacy_autosave, &mut self.audio_queue);
        let mut out = res;
        if !pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id) {
            out.trigger_checkpoint = do_chk;
            out.advance_next_mission = adv_next;
            out.mission_won = out.mission_won || self.script_vm.mission_won;
        }
        out
    }
}

#[cfg(test)]
mod phase9_campaign_timing_tests {
    use super::*;
    use crate::World;

    #[test]
    fn campaign_script_timings_drive_chapter_checkpoint_and_mission_handoff() {
        let mut w = World::new([0.0, 0.0, 0.1], 0.0);
        w.script_vm.mission_id = 0; // a10 The Pillar of Autumn (7 BSPs)
        let mut saw_chapter = false;
        let mut saw_initial_chk = false;
        for _ in 0..200 {
            let r = w.step_scripts(false, &[], &[], &[], &[], &[], &[], &[], &[]);
            if w.script_vm.banner_kind == BANNER_CHAPTER {
                saw_chapter = true;
            }
            if r.trigger_checkpoint {
                saw_initial_chk = true;
            }
        }
        assert!(saw_chapter, "tick 1 must show chapter title banner");
        assert!(saw_initial_chk, "tick 180 must trigger initial game_save checkpoint");
        assert!(w.audio_queue.music_playing);
        assert!(w.audio_queue.dialog_intro_played);

        // Advance to final BSP (bsp 6), clear final encounter, verify mission_won & next mission handoff!
        w.script_vm.complete_bsp_switch(6);
        w.script_vm.stage = 1;
        w.script_vm.saw_enemies = true;
        w.script_vm.stage_sleep_ticks = 0;
        let mut handed_off = false;
        for _ in 0..120 {
            let r = w.step_scripts(false, &[], &[], &[], &[], &[], &[], &[], &[]);
            if r.advance_next_mission {
                handed_off = true;
                break;
            }
        }
        assert!(w.script_vm.mission_won);
        assert!(handed_off, "victory countdown must hand off to next campaign mission (a10 -> a30)");
        assert_eq!(pack_format::campaign::mission_by_id(0).next_mission_id, Some(1));
    }

    #[test]
    fn mp_bot_wipeout_never_triggers_mission_complete_or_checkpoint() {
        for mid in [
            pack_format::campaign::BLOOD_GULCH_MISSION_ID,
            pack_format::campaign::BATTLE_CREEK_MISSION_ID,
            pack_format::campaign::HANG_EM_HIGH_MISSION_ID,
            pack_format::campaign::CHILL_OUT_MISSION_ID,
            pack_format::campaign::WIZARD_MISSION_ID,
            pack_format::campaign::DAMNATION_MISSION_ID,
            pack_format::campaign::SIDEWINDER_MISSION_ID,
        ] {
            let mut w = World::new([0.0, 0.0, 0.1], 0.0);
            w.script_vm.mission_id = mid;
            // Wave 1: Team 1 bot alive -> then killed (all team 1 dead)
            w.bipeds[1].active = true;
            w.bipeds[1].team = crate::ai::TEAM_COVENANT;
            w.bipeds[1].health = 75.0;
            for _ in 0..10 {
                let r = w.step_scripts(false, &[], &[], &[], &[], &[], &[], &[], &[]);
                assert!(!r.mission_won && !r.advance_next_mission && !r.trigger_checkpoint);
            }
            w.bipeds[1].health = 0.0;
            for _ in 0..120 {
                let r = w.step_scripts(false, &[], &[], &[], &[], &[], &[], &[], &[]);
                assert!(!r.mission_won && !r.advance_next_mission && !r.trigger_checkpoint);
            }
            // Wave 2: Team 1 bot respawns -> killed again (previously triggered MISSION COMPLETE -> MainMenu!)
            w.bipeds[1].health = 75.0;
            let _ = w.step_scripts(false, &[], &[], &[], &[], &[], &[], &[], &[]);
            w.bipeds[1].health = 0.0;
            for _ in 0..160 {
                let r = w.step_scripts(false, &[], &[], &[], &[], &[], &[], &[], &[]);
                assert!(!r.mission_won && !r.advance_next_mission && !r.trigger_checkpoint);
                assert_ne!(w.script_vm.banner_kind, BANNER_MISSION_COMPLETE);
                assert_ne!(w.script_vm.banner_kind, BANNER_CHECKPOINT);
                assert_ne!(w.script_vm.banner_kind, BANNER_CHAPTER);
            }
            assert!(w.script_vm.mission_ticks >= 290, "MP pause timer ticks must keep advancing");
        }
    }

    #[test]
    fn mp_blocks_campaign_script_rules_audio_and_bot_drops() {
        let mid = pack_format::campaign::WIZARD_MISSION_ID;
        let mut w = World::new([0.0, 0.0, 0.1], 0.0);
        w.script_vm.mission_id = mid;

        // Even if a malformed MP shared.hpak carried a startup GAME_WON rule, step_scripts ignores it.
        let fake_rule = PackScriptEntry {
            name_hash: 0xDEAD_BEEF,
            script_type: 0,
            bsp_index: -1,
            trigger_index: -1,
            action_kind: SCRIPT_ACT_GAME_WON,
            arg0: 0,
            arg1: 0,
            arg2: 0,
            _pad: [0; 2],
        };
        let r = w.step_scripts(false, &[], &[], &[], &[fake_rule], &[], &[], &[], &[]);
        assert!(!r.mission_won && !r.advance_next_mission && !r.trigger_checkpoint);
        assert_eq!(r.spawn_encounter_count, 0);
        assert_eq!(r.switch_to_bsp, None);
        assert!(!w.script_vm.mission_won);
        assert_eq!(w.script_vm.banner_kind, BANNER_NONE);

        // Legacy tick_controls_world fallback must not queue campaign MusicLoop or DialogIntro on MP maps.
        w.tick_count = 1;
        w.tick_controls_world(crate::ControlValues::default(), crate::collision::CollisionWorld::EMPTY);
        assert!(!w.audio_queue.music_playing);
        assert!(!w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::MusicLoop));
        w.tick_count = 30;
        w.tick_controls_world(crate::ControlValues::default(), crate::collision::CollisionWorld::EMPTY);
        assert!(!w.audio_queue.dialog_intro_played);
        assert!(!w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::DialogIntro));

        // Killing a team-1 (Blue / TEAM_COVENANT value) Spartan bot on MP must never drop Covenant plasma
        // weapons or queue campaign DialogCombat.
        w.bipeds[1].active = true;
        w.bipeds[1].is_player = false;
        w.bipeds[1].team = crate::ai::TEAM_COVENANT;
        w.bipeds[1].health = 0.0;
        w.ai[1].actor_kind = crate::ai::ACTOR_SPARTAN_BOT;
        w.ai[1].weapon_kind = 2;
        w.audio_queue.clear_tick();
        let drops_before = w.pickups.iter().filter(|p| p.active && p.is_dynamic_drop).count();
        w.emit_damage_audio(1, 0.0, 50.0);
        let drops_after = w.pickups.iter().filter(|p| p.active && p.is_dynamic_drop).count();
        assert_eq!(drops_before, drops_after);
        assert!(!w.audio_queue.dialog_combat_played);
        assert!(!w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::DialogCombat));
    }
}


