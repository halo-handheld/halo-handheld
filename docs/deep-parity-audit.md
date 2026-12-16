# Deep Halo CE vs. PSP Parity Audit & Harness Overhaul

> **Audit Date:** 2026-12-12  
> **Audited Baseline:** `0e858ad` (source) + `f809190` (`EBOOT.PBP`, cooked packs)  
> **Scope:** Full code, retail `.map` tag, HaloScript bytecode, ADPCM stream, LOD/foliage math, and live 480×272 PPSSPP visual frame comparison against retail Halo CE (`a10`, `a30`, `b30`, `bloodgulch`).

---

## 1. Why the Previous Test Harness Gave False Passes

The previous 5-pillar harness (`tools/harness.py`) reported **86.5% – 93.0% Halo CE parity** on builds that were visibly and functionally broken for four concrete reasons:

1. **Wrong Reference Mode (`gameplay` vs `cutscene`):** `a10_full` and `a30_full` (gameplay captures!) were paired in `parity_vs_ce.png` against `ref_cutscene` frames (comparing Cryo Bay corridors against pitch-black outer space, and Halo valley gameplay against Bumblebee pod cutscenes) and STILL scored **86.5%–90.5%** because `compute_ce_parity` used only a 12-bin global color histogram + mean luma!
2. **Zero Mission / Tutorial Progression Checks:** No harness or host test actually walked through `a10`'s Cryo Bay tutorial (`tutorial_introduction` → `tutorial_looking` → `tutorial_hud_health` → `tutorial_action` → `tutorial_moving_1` → 5 `looking_panel_*` beacons → `tutorial_looking_choose` → `tutorial_moving_2` → `tutorial_hud_shield` → `tutorial_asst_kill` → `mission_cryo_explosion` → `mission_bridge` → `mission_shoot`).
3. **Zero Audio Integrity Telemetry:** `debug_metrics.csv` did not log `audio_underruns`, `audio_max_gap_ms`, or `music_restarts`, and no test verified whether `lsnd` music tags resolved to their actual `loops` track vs their 3.6-second `out` fade-out sting.
4. **Blind LOD Flicker & Aggressiveness Check:** `persist.rs` only incremented `lod_flickers` when an object changed LOD **`> 2` times in 30 frames**, so a prop/tree oscillating LOD0 ↔ LOD1 every 30 frames (when `BUDGET_HOLD = 30` expired!) logged **`0 lod_flickers`** while visibly pulsing nonstop, and nothing flagged indoor props crushed to 25% blobs at 3–13 wu or bushes turned into flat 2D billboards at 12 wu.

---

## 2. Confirmed P0 Root Causes Found

### A. The Pillar of Autumn (`a10`) Tutorial & Mission Progression
| # | Confirmed Defect | Exact Location | Root Cause | Fix |
|---|---|---|---|---|
| **A1** | Pressing `SQUARE` (Look Left!) during `tutorial_looking` ejects player out of `cryotube_1` while `input_enabled == false`, deadlocking the tutorial | `crates/halo-psp/src/main.rs:1596` | Hardcoded `exit_pressed = btn::RIGHT \| btn::SQUARE` ejected player manually instead of letting retail `tutorial_action` run `(unit_exit_vehicle)` + `(object_teleport)` | Remove manual cryotube ejection; let retail `tutorial_action` execute `unit_exit_vehicle` + `object_teleport` cleanly via `ACT_ACTION` (`[D-Right]`) |
| **A2** | Pressing `CROSS` (Look Down) or `CIRCLE` (Look Right) hijacks `ACT_ACCEPT` / `ACT_BACK` during invert-look & shield prompts | `crates/halo-psp/src/main.rs:1579-1586` | Hardcoded face buttons (`CROSS`/`CIRCLE`) onto `ACT_ACCEPT`/`ACT_BACK`, colliding with Default PSP look buttons | Map `ACT_ACCEPT` strictly to `cv.jump` (`[D-Up]` Default / `[Cross]` Classic) and `ACT_BACK` strictly to `cv.crouch \| cv.melee` (`[D-Down]`/`[D-Left]`) |
| **A3** | Every on-screen tutorial HMT button prompt showed backwards controls (`[Face Btns]` move, `[Stick]` look, `[D-Left]` exit cryo) | `crates/halo-tags/src/script.rs:461-470, 733-748` | Stale pre-swap Stick-Aims button table | Update `sanitize_hud_text` & `icon_label` 1:1 to PSP Default controls (`[Stick]` move, `[Face Btns]` look, `[D-Right]` action/cryo-exit, `[D-Up]` accept/jump, `[D-Left]` melee/back) |
| **A4** | `a10_cryoexit_foley` plays via `sound_looping_start` and loops infinitely forever | `crates/halo-cook/src/audio.rs:640-692` | `tutorial_action` never calls `sound_looping_stop` because `a10_cryoexit_foley` is a one-shot cinematic cue; cooker marked all `sound_looping_start` entries `is_loop = 1` | Mark `sinomatixx`, `foley`, and `cryoexit` cues as `is_loop = 0` one-shots |
| **A5** | `OBJECTS_CAN_SEE_OBJECT` ignores the 3rd arg (`5°` cone on `looking_panel_*`) and misses `SimMachine` doors | `crates/halo-sim/src/hs_vm.rs:2109-2160` | Hardcoded `dot > 0.88` (`28.4°` cone!) triggered all 5 Cryo Bay panels at once; never checked `view.machines` | Honor `a2` cone angle (`angle_deg.clamp(9.0, 60.0)`) and search `view.machines` |
| **A6** | Unarmed Chief in Cryo Bay can swap weapons and open 2× Pistol scope (`PI:0`) | `crates/halo-sim/src/lib.rs:1410-1431` | `cv.change_weapon` and `cv.scope_zoom` were not gated on `!self.fp_weapon.unarmed` | Block weapon swap & zoom while `unarmed` and clear `scoped`/`zoom_level` |
| **A7** | Legacy Phase-9 `ScriptVm` draws fake banners (`"REPORT TO THE BRIDGE"`) & fake BSP-switch waypoints (`"77.5m"`) over retail `hs_vm` | `crates/halo-psp/src/hud.rs:607-635`, `main.rs:2888` | Legacy `ScriptVm` fallback ran alongside loaded retail `hs_vm` | Silence legacy `BANNER_CHAPTER`/`BANNER_OBJECTIVE` and fallback `nav_target` whenever `hs_vm.loaded` is true |
| **A8** | `auto_skip_perf` in `main.rs` fired `skip_cinematic()` on every tick of `tutorial_action`'s letterbox camera, wiping `obj_overrides` | `crates/halo-psp/src/main.rs:1406` | `auto_skip_perf` continuously skipped every `letterbox` state instead of only the opening cutscene | Restrict `auto_skip_perf` skip strictly to the opening cutscene (`ticks_executed <= 120` or first skip), and reset `cam_fp_obj`/`cam_rel_obj`/`player_in_cryotube` inside `skip_cinematic()` |

### B. Halo (`a30`) Music Glitching Out
| # | Confirmed Defect | Exact Location | Root Cause | Fix |
|---|---|---|---|---|
| **B1** | **`a30` music cooked the 3.6s/5.1s `out` fade-out sting instead of the real `loops` music track!** | `crates/halo-cook/src/audio.rs:640` | `resolve_lsnd_snd` scanned `[0x5C, 0x4C, 0x3C, ...]`, thinking `+0x5C` was `loop` — in Halo CE Xbox `sound_looping_track` (`160 B`), `+0x3C = in`, **`+0x4C = loops`**, **`+0x5C = out` (3.6s outro sting!)**, `+0x8C = alt_loops`! | Scan **`[0x4C, 0x3C, 0x8C, 0x5C, 0x9C]`** (`loops` FIRST!), restoring authentic 40–90 s Halo soundtracks |
| **B2** | **Audio mixer thread double-blocked on `VBLANK_SEMA_RAW`, starving hardware DMA (`40–55 ms` sleep per `34.83 ms` buffer)** | `crates/halo-psp/src/audio.rs:1304-1316` | `audio_mixer_thread` waited on `VBLANK_SEMA_RAW` (+ a 20 ms second wait whenever `now - vb_start > 20 ms`) ON TOP of `sceAudioSRCOutputBlocking`, causing guaranteed periodic audio stuttering/glitches on heavy outdoor frames (`a30`) | Remove `VBLANK_SEMA_RAW` double-wait; let `sceAudioSRCOutputBlocking` pace the high-priority mixer cleanly at 22,050 Hz DMA cadence |
| **B3** | Legacy Phase-7 `music.hstr` + `dialog_intro.hstr` fired at ticks 1 & 30 directly over retail `hs_vm` music/dialog | `crates/halo-sim/src/lib.rs:1327-1333` | Unconditional `script_sound_looping_start(MusicLoop)` collided with `script_audio.hpak` on `streams[0]` | Guard with `if !self.hs_vm.loaded` |
| **B4** | Stream channel mutation race & duplicate music restarts + unaligned short reads | `crates/halo-psp/src/audio.rs:915-947, 1190` | `play_script_sound` overwrote `st.channels`/`st.looping` while `st.active == true` and restarted identical active music hashes; short reads could shift 36/72 B ADPCM block framing | Deduplicate active music hash, clear `st.active = false` before updating `pending_*`, and enforce whole-block ADPCM reads in `audio_stream_thread` |

### C. Unstable / Overkill LOD Adjuster (Pillar of Autumn) & Aggressive Foliage LOD
| # | Confirmed Defect | Exact Location | Root Cause | Fix |
|---|---|---|---|---|
| **C1** | Pillar of Autumn indoor doors, consoles & props crushed to 25% melted vertex-clustered blobs at `2.7–13.7 wu` (across the same room!) | `crates/halo-cook/src/prop_pack.rs:1241`, `crates/halo-psp/src/main.rs:2820` | Synthetic 25% LOD generated for every ≥24-tri prop with `min_px = 32.0`, PLUS tight indoor `prop_budget = 6,500` forced continuous downgrading | Keep compact indoor props (`tris < 900`) crisp LOD0 in cooker; keep indoor (`!is_outdoor`) props at LOD0 at runtime with `prop_budget = 24_000` (indoor PVS already bounds room tris) |
| **C2** | Characters dropped to low-poly LODs at **`0.7–1.8 wu`** (arm's length!) | `crates/halo-cook/src/prop_pack.rs:1217` | Naive `480 -> 272` scaling produced `min_px = 113–226 px` for `r = 0.39–0.47` torso radius | Cap biped LOD thresholds to PSP-accurate silhouettes (`<= 26 / 14 / 7 px` -> full LOD0 to `~10–14 wu`) |
| **C3** | Foliage bushes (`63–120 tris`) turned into spinning flat 2D billboards at **`12–16 wu`** and medium trees at `27–62 wu` | `crates/halo-cook/src/prop_pack.rs:1285-1340` | Every foliage model regardless of size/tri-count got a 2D billboard at `min_px = 22–24 px` | Keep small bushes/ferns (`tris <= 220` or `radius < 1.8`) permanently 3D; only billboard large trees (`> 220 tris && r >= 1.8`) at far horizon (`min_px = 9.0 px`, `~130–180 wu`), with 3D simplified LOD1 at `min_px = 18.0 px` (`~65–95 wu`) |
| **C4** | Constant 1-second LOD oscillation / pulsing across props & trees | `crates/halo-psp/src/persist.rs:125-175`, `prop_renderer.rs:1518-1549` | Narrow `1.10×` hysteresis + 30-frame `BUDGET_HOLD` expiration caused props/trees to pop LOD0 → LOD1/billboard → LOD0 every ~1 second | Widen hysteresis to **`1.35×`**, add **90-tick (`3.0 s`) dwell hold** on every LOD transition, raise outdoor `prop_budget` to `14,000`, and forbid budget downgrades `< 35 wu` or budget-billboarding `< 85 wu` |

### D. Additional Visual & Gameplay Parity Defects Found
| # | Confirmed Defect | Exact Location | Root Cause | Fix |
|---|---|---|---|---|
| **D1** | `a30` `setup_dead` Marines stood bolt-upright inside Bumblebee crash pod | `crates/halo-tags/src/anim.rs:111` | `decode_antr_clip` rejected 1-frame pose clips (`death_pose_1`, `death_pose_2`, `death_pose`) because `fsize == 0` when all bone poses live in `default_data` (`def_sz > 0`) | Support `fsize == 0 && def_sz > 0` in `decode_antr_clip` so all 1-frame retail death/talk poses cook cleanly |
| **D2** | `"Checkpoint... Done"` overlapped `"Picked up Frag Grenade"` at `(14, 56)` | `crates/halo-psp/src/hud.rs:624, 654` | Both strings drew at `y = 56` | Move pickup flash text to `y = 70` (or `y = 84` when help text is visible) |
| **D3** | Cryo Bay look beacons left GE `BlendFunc` in `BlendFactor::Fix` | `crates/halo-psp/src/prop_renderer.rs:2174` | Missing neutral `sceGuBlendFunc` restore after beacon draw | Restore neutral `sceGuBlendFunc(Add, SrcAlpha, OneMinusSrcAlpha, 0, 0)` |
| **D4** | Cinematic chapter title (`"The Silent Cartographer"`) clipped descenders at screen bottom | `crates/halo-psp/src/hud.rs:818` | `ty = 248` left too little margin above `y = 272` | Lift letterbox title to `ty = 244` |

---

## 3. Upgraded 8-Pillar Deep Parity Testing Framework

`tools/harness.py` + `crates/halo-sim/tests/deep_mission_parity.rs` now enforce **8 strict, non-gameable pillars**:
1. **Visual Brokenness:** 0 blank frames, 0 floor holes, ≤0.8 seam dots/frame, 0 checkerboard skyboxes.
2. **Stuttering & Pacing:** ≥26 avg FPS, ≤3% low frames, ≤1 consecutive drop, p95 CPU ≤28 ms.
3. **Glitches & Persistence:** 0 NaNs, 0 HUD mismatches, 0 object pops, 0 skipped visible objects, 0 1-frame flickers.
4. **Audio Integrity (NEW):** `audio_underruns == 0`, `audio_max_gap_ms <= 45 ms` (proving zero mixer starvation), `music_restarts <= 3`, and cooked `lsnd` regression verifying `a30_01`..`a30_07` use real `loops` (≥10 s) and `a10_cryoexit_foley` is one-shot (`is_loop == 0`).
5. **LOD & Foliage Stability (NEW):** `near_lod_downgrades == 0` (no prop within `20 wu` crushed below LOD0), `near_billboards == 0` (no foliage turned into flat billboard `< 75 wu`), `lod_oscillations == 0` (0 objects changing LOD more than once in 90 frames), `lod_flickers == 0`.
6. **Character & Player Behavior:** Real movement, aiming, jumping, weapons, combat AI, zero stuck-dead.
7. **Deep Structural Halo CE Visual Parity (UPGRADED):** Fixed `gameplay` vs `cutscene` reference matching + **8×6 spatial grid luma/chroma NCC** + **Sobel edge-density similarity** alongside palette cosine & temporal letterbox/exposure sync.
8. **End-to-End Mission Progression (NEW):** Host + PPSSPP verification of `a10` Cryo Bay Tutorial (all 10 stages) → Bridge (`x20`) → Pistol → Covenant combat, plus `a30` intro → pod → LZ → music → bridge unload!

---

## 4. Final Verified 8-Pillar Results (Post-Fix, Live PPSSPP + Host Regression Suite)

All **105 host unit & integration tests** pass (`cargo test --workspace --exclude halo-psp`), including the new end-to-end suite in `crates/halo-sim/tests/deep_mission_parity.rs`:
- `deep_a10_full_tutorial_and_bridge_progression`: Boots `a10` unarmed, blocks premature 2× scope/swap, verifies `StickAims` HMT prompts + one-shot `a10_cryoexit_foley`, and advances through **all 14 retail stages** (`intro -> look -> health -> cryo_exit -> move1 -> 5panels -> invert -> move2 [Cryo Tech navmesh walk + ChupathingyCE _ai_atom_loop cmd_index=5] -> shield -> sam_kill -> tut_done -> door3_open -> Bridge x20 -> Keyes Pistol handoff [fp_weapon.set_unarmed(false)] + 6 Covenant enemies`).
- `deep_a30_music_tracks_and_death_poses_parity`: Verifies `a30_01` (46.9 s), `a30_03`, `a30_05` (90.0 s) real looping tracks (`+0x4C` `loops` block, never `+0x5C` `out` fade-out) and all 3 cooked 1-frame `pod_of_death` poses (`death_pose_1`, `death_pose_2`, `pilot:death_pose`).
- `deep_prop_lod_and_foliage_thresholds_parity`: Verifies indoor `a10` has zero billboards and crisp LOD0 room props, character `min_px <= 26 px`, small outdoor bushes stay permanently 3D, and large tree billboards never activate closer than `82 wu`.

### Live PPSSPP 8-Pillar Parity Matrix (`EBOOT.PBP` 1417 KB, `MEMSIZE=1`, `status=NOMINAL`)

| Mission / Replay | Overall | Avg FPS (Drops) | p95 CPU | MaxTris | Pops / Osc / Flickers / NearLOD / NearBB | Audio (Underruns / MaxGap / Restarts) | Retail CE Parity (Cos / NCC8×6 / Edge) |
|---|---|---|---|---|---|---|---|
| **`a10` (`a10_tutorial.inp`, 48 s)** | **8/8 PASS** | **30.0** (0.0%) | **10.01 ms** | 42,616 | **0 / 0 / 0 / 0 / 0** (`changes=0`) | **0 / 35 ms / 0** | **80.6%** (0.951 / 0.498 / 0.722) |
| **`a30` (`a30_full.inp`, 8 s)** | **8/8 PASS** | **30.0** (0.0%) | **16.12 ms** | 47,841 | **0 / 0 / 0 / 0 / 0** | **0 / 35 ms / 0** | **88.2%** (0.990 / 0.616 / 0.905) |
| **`a30` (`a30_cutscene.inp`, 42 s)** | **8/8 PASS** | **30.0** (0.0%) | **15.09 ms** | 45,848 | **0 / 0 / 0 / 0 / 0** | **0 / 35 ms / 0** | **87.6%** (0.966 / 0.328 / 0.980) |
| **`b30` (`b30_cutscene.inp`, 60 s)** | **8/8 PASS** | **30.0** (0.0%) | **18.64 ms** | 56,559 | **0 / 0 / 0 / 0 / 0** | **0 / 36 ms / 1** | **83.6%** (0.923 / 0.347 / 0.877) |
| **`bloodgulch` (`user_bloodgulch.inp`, 74 s)** | **8/8 PASS** | **30.0** (0.0%) | **11.14 ms** | 27,196 | **0 / 0 / 0 / 0 / 0** | **0 / 35 ms / 0** | N/A (MP) |

### Additional Deep Bugs Caught & Fixed During Verification
- **ChupathingyCE `_ai_atom_loop` / `_ai_atom_wait` Command-List Parity (`pack-format`, `halo-tags`, `halo-cook`, `halo-sim`):** Extracted `ai_command_definition.command_index` (`+0x16`) and `object_name_index` (`+0x18`) into `PackCmdAtom`'s 4 reserved bytes (zero ABI size change), preserved `cmd_status == 2` (`_obey_metadata_waiting_for_advance_notification_bit`) across loop body atoms until `ai_command_list_advance`, and implemented `cmd_told_to_advance` latching 1:1 from `action_obey.c:1380-1424`. Fixes `a10` `tutorial_moving_2` (`CL[20]` looping step 5 instead of restarting step 1 forever).
- **Navmesh Vertical Ledge Guard (`halo-sim/src/ai.rs`):** Blocked A* nav edges with `step_dz > 0.65 wu` (e.g., Cryo Bay `node[86] -> node[275]` climbing the `0.70 wu` cryo-tube pedestal), so the Cryo Tech walks cleanly around the Cryo Bay floor walkway (`90 -> 32 -> 61 -> 30 -> 58 -> 53`).
- **Keyes Bridge Pistol Handoff Unarmed Reset (`halo-sim/src/lib.rs`):** `PLAYER_ADD_EQUIPMENT` (`acts.give_pistol_unloaded`) now calls `self.fp_weapon.set_unarmed(false, WeaponKind::Pistol)` so Master Chief actually equips the M6D Pistol on the Bridge instead of staying permanently unarmed.
- **Zero-Oscillation LOD Dwell (`halo-psp/src/persist.rs`, `prop_renderer.rs`):** Removed the `2.20×` `LOD_HOLD` bypass and outdoor `22 wu` `force_lod0` boundary override that ping-ponged against the budget downgrader, dropping `lod_oscillations` from `312 -> 0` on `a30` and `303 -> 0` on `b30` while cutting `b30` peak triangles `109,745 -> 56,559`.


---

## 5. OpenCE Host Oracle, Zero-Wall-Clipping & Structural Visual Parity

To move beyond coarse video histograms and catch every subtle script, timing, collision, and framing divergence with **zero PSP runtime overhead**, we implemented the full 3-option Mac Reference Oracle architecture and generalized it into the reusable `game-port-parity-oracle` skill (`.agents/skills/game-port-parity-oracle/SKILL.md` and `~/.gemini/config/skills/game-port-parity-oracle/SKILL.md`):

### A. Option 1 — Tick-by-Tick Lockstep Oracle Diff (`tools/oracle_diff.py` + `crates/halo-trace`)
- Built native macOS ARM64 **OpenCE (`ChupathingyCE`)** cleanly out-of-tree in `.oracle/opence/` (gitignored; zero changes to `sierra-tools`/`sierra-iii` and zero PSP binary bloat), instrumented with env-gated per-tick JSONL state export (`HALO_ORACLE_TRACE`, `HALO_ORACLE_MAP`, `HALO_ORACLE_SEED`, `HALO_ORACLE_REPLAY`, `HALO_ORACLE_FAST=1` fixed-step headless mode running ~1,000 ticks/sec).
- Added matching host-only Rust CLI **`crates/halo-trace`** (`target/release/halo-trace`) executing real `halo-sim` with identical `.inp` replays, Blam! PRNG (`1664525 * s + 1013904223`, separate `local_rng_state` for camera shake), and dynamic `bsp0..N` switching.
- Built **`tools/oracle_diff.py`** reporting the exact first diverging tick per subsystem (`bsp`, `cin`, `lb`, `inp`, `rng`, `player`, `camera`, `globals`, `bipeds`, `wall_crossings`) with automatic Option 2 C source function hints.

### B. Option 2 — Source-First Fixes Surfaced Immediately by the Oracle
1. **Exact OpenCE `hs_evaluate_sleep` wake-on-zero semantics (`crates/halo-sim/src/hs_vm.rs`):** Fixed `+1 tick per (sleep N)` off-by-one and `(sleep 0)` spurious yield directly from `source/hs/hs_runtime.c:2678`. Brought **`a10` `x10` opening cutscene (Space -> Bridge) into exact 0-tick lockstep across 1,801 ticks** (`t=60`, `t=690`, `t=1305` BSP 7->1, `t=1310` Bridge: **100.0% BSP lockstep, 100.0% cinematic sync, 0/84 HS global divergences**).
2. **Default Camera FOV & Long Camera Sweeps (`crates/halo-sim/src/hs_vm.rs`):** Fixed `CAMERA_CONTROL` initial FOV `65.0° -> 70.0°` (`camera_scripting.c:292` `1.22173047 rad`, cutting `a10` FOV error `5.0° -> 0.0°`) and raised camera transition clamp from `600` ticks to `3600` ticks.
3. **Concurrent `sound_impulse_time` Ring (`crates/halo-sim/src/hs_vm.rs`):** Replaced single `last_sound_hash` with an 8-slot `playing_sounds` tracker matching `source/sound/game_sound.c:585` so overlapping foley never clobbers speaking voice timers.

### C. Zero-Wall-Clipping Collision Overhaul (`crates/halo-sim/src/{collision.rs,lib.rs,ai.rs}`)
Eliminated all 4 root causes of player/NPC/cutscene wall-walking:
1. **`sweep_and_resolve_biped_world`** casts waist + shin horizontal swept wall rays (`|nz| < 0.55`) with tangential corner re-sweep and `>= 2` capsule resolution passes for **BOTH player AND all NPCs/AI**, plus post-step anti-tunneling revert + `world.wall_crossings` counter.
2. **`resolve_door_collisions`** verifies closing-door pushouts cannot shove bipeds through adjacent bulkhead walls.
3. **`snap_hs_bipeds_and_riders`** checks solid BSP walls on walking cutscene actors (`ot == 0`).
4. **`compute_nav_waypoint_with_doors_col`** verifies `check_wall_segment` LOS before taking the `< 1.5 wu` straight-line shortcut.
- Enforced **`wall_crossings == 0`** as a hard gate in `crates/halo-sim/tests/deep_mission_parity.rs` (`deep_zero_wall_clipping_for_player_and_npcs`), `tools/oracle_diff.py`, and `tools/harness.py` (`debug_metrics.csv` column `wall_crossings`).

### D. Option 3 — Structural Same-Camera-Pose Visual Comparator (`tools/visual_pose_compare.py`)
- Built zero-dependency (stdlib + `ffmpeg`) 5-metric structural comparator (`Multi-scale SSIM`, `8×6 Spatial NCC`, `Sobel Edge Overlap`, `3×2 Regional Chroma`, `Vertical Horizon Profile`) auto-cropping letterbox bars and generating 3-panel `[Reference | PSP Port | 3× Amplified Diff]` sheets.
- Verified headlessly against OpenCE Metal 4.1 GPU captures (`HALO_SCREENSHOT_DIR`) on `a30` opening canyon bridge (`Composite 64.6%`, `8×6 NCC 0.840`, `Sobel Edge 0.573`, `3×2 Chroma 0.968`, `Horizon 0.781`), immediately pinpointing the green quad artifact under the `a30` Forerunner bridge and letterbox-vs-HUD crop offset for next visual polish.

---

## 6. Weapon Range, Red Reticle Range (RRR), Spread & Explosive Blast Parity

To guarantee firearms never behave like infinite-range lasers or trigger cross-map red reticles, ALL 7 weapons and 3 explosive blasts are calibrated directly to retail Xbox `bloodgulch.map` `.weap` / `.proj` / `.jpt!` tags and OpenCE (`source/game/aim_assist.c:142-193`, `source/interface/hud_weapon.c:779`, `source/items/weapons.c`, `source/objects/damage.c`) and enforced by deterministic host unit tests in `crates/halo-sim/src/lib.rs`:

### A. Mandatory Weapon Range & Ballistics Table (`crates/halo-sim/src/lib.rs`)

| Weapon | Max Range (`range_wu`) | Auto-Aim Cutoff (`autoaim_range_wu`) | Red Reticle Range (`RRR = 0.5 * autoaim * zoom`) | Damage Falloff | Spread / Bloom (min → max) | Retail / OpenCE Source |
|---|---:|---:|---:|---|---|---|
| **Assault Rifle (MA5B)** | **`22.0 wu`** | `15.0 wu` | **`7.5 wu`** | **`7.5 → 22.0 wu` (`100% → 25%`)** | **`2.4° → 7.5°`** (rapid bloom) | Close-to-mid CQC envelope (cannot snipe across canyons; always retains minimum spray) |
| **M6D Pistol** | **`40.0 wu`** | `30.0 wu` (`40 wu` @ 2×) | **`15.0 wu`** (`30.0 wu` @ 2×) | **None (`100%` to `40 wu`)** | **`0.20° → 2.00°`** (pinpoint tap, auto blooms) | `pistol.weap` (`+0x3e8 = 30 wu`) + `bullet.proj` (`+0x1c8 = 40 wu`, `v0 == v1 == 10 wu/tick`) |
| **Plasma Rifle** | **`50.0 wu`** | `25.0 wu` | **`12.5 wu`** | **`20.0 → 50.0 wu` (`100% → 45%`)** | **`0.50° → 5.00°`** | `plasma rifle.weap` + `bolt.proj` |
| **Plasma Pistol** | **`50.0 wu`** | `20.0 wu` | **`10.0 wu`** | **`20.0 → 50.0 wu` (`100% → 45%`)** | **`0.50° → 2.00°`** | `plasma pistol.weap` + `bolt.proj` |
| **Sniper Rifle (S2 AM)** | **`220.0 wu`** | `35.0 wu` (`70/220` @ 2×/10×) | **`17.5 wu`** (`35/175 wu` @ 2×/10×) | None (`100%`) | **`0.31°`** hip / **`0.0°`** scoped; **ballistic `1000 wu/s` (`33.33 wu/tick`)** true air travel (lead moving targets!), **0 bullet bending**, tight `0.15/0.10 wu` hitbox | `sniper rifle.weap` + `sniper bullet.proj` (`0x1e4 = 33.3333`) + OpenCE `projectiles.c` |
| **Needler** | **`20.0 wu`** | `25.0 wu` (clamped `20 wu`) | **`12.5 wu`** | None (`100%`, homing) | **`2.00° → 4.00°`** | `needler.weap` + `needle.proj` |
| **Rocket Launcher (M19)** | **`128.0 wu`** | `35.0 wu` (`70 wu` @ 2×) | **`17.5 wu`** (`35.0 wu` @ 2×) | Splash **`4.20 wu`** (`1.45 wu` core, `340` peak -> lethal to `~2.95 wu`) | **`0.0°`** | `rocket launcher\explosion.jpt!` (`300–330` retail upper dmg) |

### B. Explosive Blast Radii & Non-Negotiable Combat Rules
- **Solid-Cover Bullet & Reticle Blocking:** Both hitscan/projectile rays AND red-reticle acquisition MUST test solid BSP geometry AND opaque world props (buildings, rocks, trees) — bullets and RRR never pass through cover.
- **Retail Explosive Cutoff (Zero Floor Beyond Radius):**
  - **Frag Grenade:** `2.50 wu` max radius (lethal underfoot, strips shields at mid-splash, **`0` damage past `2.50 wu`**; `bloodgulch.map` `frag grenade explosion.jpt!`).
  - **Plasma Grenade:** `2.00 wu` max radius (lethal when stuck or underfoot, **`0` damage past `2.00 wu`**).
  - **Rocket Launcher:** `4.20 wu` max splash radius (`1.45 wu` full-damage core, `340` peak damage — lethal kill to `~2.95 wu`, `0` damage past `4.20 wu`).
- **Authentic Weapon Feedback & Reload Parity:**
  - **Shoot-to-Cancel Reload:** Firing mid-reload when `mag_ammo > 0` immediately cancels reload without consuming `reserve_ammo` and fires on the same tick using the remaining rounds in the magazine (`mag_ammo == 0` reloads cannot cancel).
  - **Plasma Battery & Overheat Color:** HUD displays actual battery charge (`0–100%`), shifting HUD outline, digits, plasma icon/bar, 3D weapon coils/gauge/hull, and physically flaring Plasma Rifle wing/rod vents (`role 20..23`) from cool cyan → warm amber → blazing pulsing crimson-red on high heat/overheat (and neon emerald-green on Plasma Pistol EMP overcharge).
  - **Needler Crystal Spikes:** All 16 retail `needle01..needle16` crystal bones (`role 1..16` in `fp_weapons.hpak`) visibly deplete as rounds fire (`20 → 0`), stay completely empty during reload (`u < 0.58`), and staggered spring-pop back out of the top housing (`u = 0.58..0.88`).
- **Automated Regression Lock (`crates/halo-sim/src/lib.rs`):** Every host test run verifies `weapon_ranges_and_red_reticle_match_retail_halo_ce`, `grenade_blast_radius_and_falloff_match_retail_halo_ce`, `shoot_to_cancel_reload_fires_immediately_with_old_mag_ammo`, and `battlecreek_all_red_and_blue_teammates_exit_base_entrances_without_getting_stuck`.
