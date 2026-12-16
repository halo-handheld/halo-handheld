---
name: halo-ce-parity
description: >-
  Unbreakable 1:1 Halo: Combat Evolved parity engineering standard for the native Rust PSP port
  (halo-psp-port). Activate for EVERY task touching gameplay, cutscenes, HaloScript VM, AI,
  characters, vehicles, animations, lip-sync, audio, shaders, camera, or asset cooking.
---

# Halo: Combat Evolved — Strict 1:1 Parity Mandate (`halo-psp-port`)

> **NON-NEGOTIABLE CORE RULE:** This project targets **perfect 1:1 parity** with retail Xbox
> **Halo: Combat Evolved** (build `01.10.12.2276`, v5 `.map`). Never ship approximations,
> fake spawns, placeholder models, hardcoded mission workarounds, or silently stubbed
> HaloScript opcodes. Whenever any behavior is in question, **read the decompiled Blam! C
> engine source (`ChupathingyCE`) AND the retail Xbox `.map` tag data first**, then implement
> the exact Blam! behavior.

---

## 1. Authoritative Ground-Truth References (On Disk)

Always inspect BOTH references before designing or modifying any subsystem:

1. **Decompiled Blam! C Engine Source (`ChupathingyCE`):**
   `<HOME>/Desktop/test-work/sierra-tools/cache/engine-chupa-d98982b8e92c1bf2c96cf9953b9b890b2a421616/source/`
   - **Lip-Sync & Mouth Aperture:** `sound/sound_definitions.c` (`sound_permutation_get_real_mouth_aperture`), `sound/game_sound.c` (`unit_set_mouth_aperture`), `units/units.c` (`_unit_seat_animation_mouth_aperture`, `mouth_aperture` decay & `overlay_animation_apply_scaled`)
   - **Recorded Animations:** `cutscene/recorded_animation_playback.c` (exact v4 event stream & `event_data_sizes[23]`, `update_controller_char/short`, `apply_throttle`), `cutscene/recorded_animations.c` (`unit_control`)
   - **Cutscene & First-Person Seat Cameras:** `camera/camera_scripting.c` (`scripted_camera_set`, `_camera_script_mode_first_person`, `camera_set_relative`), `camera/first_person_camera.c` (`_unit_seat_first_person_camera_bit`, `unit_get_camera_position`), `math/real_math.c` (`vectors3d_from_euler_angles3d`), `math/matrix_math.c` (`matrix4x3_rotation_from_angles`)
   - **Units, Seats, Bipeds & Vehicles:** `units/units.c` (`unit_enter_seat`, `unit_exit_seat`, `unit_open`/`unit_close`), `units/bipeds.c` (root-motion animation walk/run physics, floor snapping), `units/vehicles.c` (`_vehicle_control_crouch_bit = 0` descend, `_vehicle_control_jump_bit = 1` ascend, hover/flight physics)
   - **AI & Conversations:** `ai/ai_communication.c` (`ai_conversation_status`: `0`=none, `1`=unbegun, `2`=waiting, `3`=speaking, `4`=waiting_to_advance, `5`=unable_to_begin, `6`=finished_successfully, `7`=aborted), `ai/ai_script.c`
   - **HaloScript Runtime:** `hs/hs_runtime.c`, `hs/hs_library_external.c`
2. **Retail Xbox v5 `.map` Files:**
   `<HOME>/Desktop/halo-psp-plan/extracted-rev2/maps/` (`ui.map`, `a10.map`, `a30.map`, `b30.map`, ...)

---

## 2. Prohibited Anti-Patterns (STRICTLY FORBIDDEN)

Never introduce or leave behind any of the following:
1. **No fake / hardcoded gameplay spawns:** Never inject fake Warthogs, Banshees, Pelicans, or enemies via Rust helper functions (`spawn_a30_vehicles`, hardcoded `cryo_tech` bypasses, etc.). Retail `scnr` placements + HaloScript `(ai_place ...)` + `(object_create ...)` own 100% of spawning.
2. **No wrong character model fallbacks:** Every `actor_variant` in `scnr.actor_palette` MUST resolve to its real `bipd` -> `mode` tag (`crewman` for Cryo Bay techs/Sam & bridge crew, `captain` for Keyes, `marine` vs `marine_armored`, `jackal` for `a30`, `elite`, `grunt`), NEVER falling back to `marine_armored` or another species.
3. **No ignored vehicle/seat attachments:** `(unit_enter_vehicle (player0) cryotube_1 ct-driver)` MUST seat the player inside `cryotube_1` at its `camera`/`driver` marker, animate `frame cryo tube door` on `unit_open`/`unit_close`, lock locomotion until `unit_exit_vehicle`, and teleport cleanly to `tutorial_exit_cryotube_flag`.
4. **No stubbed cutscene camera modes:** `(camera_set_first_person <unit>)` MUST lock the scripted camera to `<unit>`'s first-person eye/head (e.g. `chief` inside crashing `intro_pod_2` in `a30`), NEVER turning off `camera_control`! `(cinematic_set_near_clip_distance <d>)` MUST update the live projection near plane (so close-ups like Cortana at `0.02–0.12 wu` and `intro_pod_2` interior are never clipped).
5. **No fake synthetic walk speeds or missing jaw bones:**
   - Recorded animation streams MUST decode all 23 Blam! event types (`0..=22`), apply real `bipd`/`vehi` speeds & BSP floor snapping (so Keyes walks UP the bridge stairs from `z = -0.40` to `z = 0.00` instead of clipping underground, and Johnson walks at `alert unarmed move-front` speed instead of rocketing through walls).
   - Speaking characters (Keyes, Cortana, Johnson, Cryo Tech) MUST preserve their `frame jawbone` / mouth vertices and animate mouth aperture every 30 Hz tick from real retail `snd!` `mouth_data` bytes + `stand talk` overlay.
6. **No silent HS opcode bugs or wrong status enums:** Always verify enum return values (`ai_conversation_status` finished = `6`, NOT `4`!), opcode match variable shadowing (`n.opcode`), `vehicle_load_magic` / `vehicle_unload` on `(ai_actors ...)`, and `ai_braindead` / `ai_disregard`.

---

## 3. Active P0 Parity Checklist (User Real-Hardware Audit)

Every item MUST be verified both via **host `cargo test` parity traces** AND **480×272 PPSSPP visual inspection** against retail Halo CE:

| # | Mission | Reported Defect | Verified Root Cause (ChupathingyCE + Retail `.map`) |
|---|---|---|---|
| 1 | `a10` | Captain Keyes's mouth not moving & movement glitched | `frame jawbone` collapsed into 11-limb `head`, zero `snd!` `mouth_data` lip-sync; `recorded_animations` ignored BSP floor height (Keyes clipped underground at `z=-0.40` walking up stairs to `0.00`) & used wrong speed/wrap |
| 2 | `a10` | Cortana nowhere to be seen | Close-up `cinematic_set_near_clip_distance 0.01` unimplemented + `cortana_x10` hologram alpha/additive brightness & short visibility window / `x20` trigger |
| 3 | `a10` | Sgt. Johnson not moving correctly in cutscene | `johnson_pep_5a` ran at `1.26 wu/s` (3× too fast, rocketing into walls) instead of `alert` walk speed (`~0.41 wu/s`), plus 1-tick `VS(7)` yaw-wrap spikes and missing floor snapping |
| 4 | `a30` | No enemies in *Halo* (`a30`) | `hs_vm` returned `4` instead of `6` for finished `ai_conversation_status`, deadlocking EVERY `(sleep_until (< 4 (ai_conversation_status ...)))` in `mission_lz`, `mission_lz_dropship`, `first_wave`, `rubble`, `river`! Plus `vehicle_load_magic`/`vehicle_unload` ignored `(ai_actors ...)` & `ai_braindead` |
| 5 | `a30` | Dropship in *Halo* (`a30`) not showing correctly | `lz_cship` deadlocked by `ai_conversation_status`, `ctrl_flags` bit `0` (`crouch` = descend) had inverted sign (flew UP into orbit on `lz_cship_landing_drop`!), `unit_open` shadowed `n.opcode` (bay doors never opened), fake `spawn_a30_vehicles()` polluted LZ, and `c_dropship` flight/visibility |
| 6 | `a30` | Cutscene not correct in *Halo* (`a30`) | `camera_set_first_person chief` turned OFF `camera_control` instead of locking to `chief` inside crashing `intro_pod_2`; outdoor cutscene `near_plane = 0.75` clipped pod interior; `camera_set_relative` ignored pod pitch/roll & exact `intro_pod_fly` trajectory |
| 7 | `a10` | Wrong characters waking Master Chief in tutorial | `shared_pack.rs` lacked `characters\crewman\crewman` (and `jackal`/`captain`/`marine`), forcing `cryo_tech/tech` & `cryo_tech/asst` (Sam) to render as armored combat Marines (`marine_armored`) |
| 8 | `a10` | Player not in cryo status / wrong positioning | `player_in_cryotube` & `cryotube_name_idx` set by `unit_enter_vehicle` were completely ignored in `main.rs`; `unit_open cryotube_1` had `n.opcode` shadowing bug; `cryotube_1` door never animated |

---


### Completed Batch 2 Real-Hardware & PPSSPP Parity Audit (`3ce2b12` — 10/10 Resolved)

| # | Area | Reported Defect | Verified Root Cause & Fix |
|---|---|---|---|
| 9 | `a10` | Talking characters (Sgt. Johnson, Marines, Crewmen) mouths not moving | Generated anatomical chin/mouth hinge skinning (`limb 11`) for human talkers lacking `frame jawbone`, driven by retail `snd!` `mouth_data` |
| 10 | `a10`/`a30` | Blurry, low-fidelity skyboxes | Cooked skybox models at LOD `3` with `256×256` (`threshold`, `basis`, `ring dusk`, `horizon land`) & `512×128` (`galaxy`, `clouds dusk`) textures |
| 11 | `a10` | Herky-jerky unnatural character walking | 2-tick `recorded_animations` keyframes, yaw lerp + walk velocity EMA smoothing, softened procedural gait cadence/bob |
| 12 | `a10` | Master Chief white/silver & standing half outside `cryotube_1` | Superhigh LOD `4` `cyborg` + `256×256` `cyborg multipurpose` Olive-Drab Sage Green MJOLNIR + Metallic Gold visor, reclined inside `cryotube_1` via `"driver"` seat marker |
| 13 | `a10` | Cryo Bay upper observation booth empty & Sam T-posing | Fixed 3 root causes: waist-height floor snap (stopped ceiling-roof teleport), BSP `sgla` translucent glass (`alpha = 46`), `Crewman` `marine.antr` fallback (4 clips) + `4 MB` `SHARED_PACK_CAP` |
| 14 | `a10` | Cannot exit cryo tube + cryo-exit sound looping infinitely | Fixed `audio.rs` (`st.looping = is_music && entry.is_loop != 0`), `VEHICLE_TEST_SEAT_LIST` in cryo tube, and `[D-Left]`/`[Square]` cryo exit once door opens |
| 15 | `a10` | Armed with weapon, `598` ammo & reticle during Cryo Bay tutorial | Enforced retail unarmed `starting_profile` (`0` ammo/grenades, firing disabled) and hid top-left weapon/ammo/grenade visor & reticle while unarmed |
| 16 | `a10` | HUD text overlap (`Checkpoint... Done`) & truncated invert-look prompt | Expanded `PackHudMessage.text` to `128` bytes, aligned button labels to PSP control preset, separated checkpoint banner & 2-line wrapped tutorial prompt |
| 17 | `a10` | Invert-look prompt & PC/PSP key mapping clarity | Exposed `[D-Right]`/`[Circle]` (`Q`/`Tab`/`D` on PPSSPP) cancel/invert toggle & `[D-Up]`/`[Cross]` (`Space`/`S`) accept during prompts |
| 18 | `a10`/`a30` | Standard Halo CE fall damage & death animation | Ported `ChupathingyCE` `biped_falling_damage` (`<-14.5 wu/s` / `z < -45` instant death, `7.2..11.8 wu/s` scaled impact) + 22-tick 3rd-person collapsing `ModelId::Cyborg` death body & orbiting death camera |

*See `MISSION_PORTING_PLAN.md` for the default end-to-end mission porting playbook (Phases 0–6 + Verification Gates) and `.agents/skills/game-porting/SKILL.md` for the full cross-layer porting lessons table.*

## 4. Build, Cook & Thermal Verification Protocol

- **Thermal Guard (MANDATORY):** Run `python3 <HOME>/.gemini/antigravity/scratch/check_temp.py` before/after compiles, cooks, and PPSSPP runs. Always pass `CARGO_BUILD_JOBS=1`. If `soc_avg >= 56.0°C`, wait 60s before continuing.
- **Host Tests:** `CARGO_BUILD_JOBS=1 cargo test` (must pass 100%, including `a10` & `a30` script/parity traces).
- **Cook Packs:** Re-cook `a10` & `a30` packs (`--shared-only`, `--props`, `--scripts`) whenever `pack-format` or `halo-cook` changes, and copy to `~/.config/ppsspp/PSP/GAME/HALO/packs/<map>/`.
- **PSP EBOOT Build:** `./tools/build-eboot.sh` (verifies `MEMSIZE=1`, `EBOOT.PBP <= 4 MB`).
- **Visual Gate:** Never claim a visual/cutscene/character fix is done without inspecting actual 480×272 PPSSPP screenshots of the exact scene.

## Visual Stability & Zero-Flicker Mandate
- Enforce **minimal flickering and zero phasing in/out** for **objects, skybox, terrain, characters, and levels**:
  - CPU Sutherland–Hodgman near-plane clipping (`crates/halo-psp/src/near_clip.rs`) on near BSP chunks, `far_tile_near_batches`, and `draw_sky_prop`.
  - Adaptive wall-safe `near_plane` + tight `far_plane` + `far_list` depth bias for 16-bit depth stability on distant cliffs.
  - Conforming symmetric `4.5 wu` edge-splitting (`halo-cook`) to eliminate T-junction floor seams.
  - Single-pass pre-baked hardware CLUT palettes for Multiplayer Spartans (zero color flicker) and generous draw budgets so objects/characters never pop in and out.
  - Always verify temporal stability with `python3 tools/dev.py harness <map>` (stored/user `.inp` replays + `ffmpeg` 2-second splices + `debug_metrics.csv`).

---

## 5. OpenCE Host Oracle & Structural Visual Verification (`game-port-parity-oracle`)

See `.agents/skills/game-port-parity-oracle/SKILL.md` for the complete generalized verification methodology:
- **Tick-by-Tick Oracle Diff (Option 1):** `python3 tools/oracle_diff.py --map <a10|a30|b30> --ticks 1800` compares Mac OpenCE (`.oracle/opence/build/macos/halo`, gitignored) tick-for-tick against `target/release/halo-trace` (running real `halo-sim`) on identical `.inp` replays and Blam! PRNG seed (`1664525 * s + 1013904223`, with separate `local_rng_state` for visual shake).
- **Zero-Wall-Clipping Invariant:** `wall_crossings == 0` is enforced across player, all AI/NPCs, door pushouts, and cutscene walkers (`crates/halo-sim/src/collision.rs :: sweep_and_resolve_biped_world`, `ai.rs :: compute_nav_waypoint_with_doors_col`, `lib.rs`, `tools/harness.py`, `tools/oracle_diff.py`).
- **Structural Visual Comparison (Option 3):** `python3 tools/visual_pose_compare.py` grades multi-scale SSIM, 8×6 spatial NCC, Sobel edge overlap, 3×2 regional chroma, and horizon profile against both OpenCE headless renders and retail Xbox captures (`tools/halo_ce_ref/<map>/`), producing a 3-panel diff sheet.

---

## 6. Weapon Range, Red Reticle Range (RRR), Spread & Explosive Blast Parity

Every Halo CE weapon MUST enforce tag-accurate maximum range, Red Reticle Range (`RRR = 0.5 * autoaim_range * zoom_mag`), magnetism attenuation (`RRR -> autoaim_range * zoom_mag`), distance damage falloff, dynamic spread/bloom, solid-cover LOS blocking (BSP + rocks/trees/buildings), and zero-floor explosive blast radii — NEVER infinite range or cross-map red reticle on close/mid weapons:

- **Assault Rifle (MA5B):** `range_wu = 22.0`, `RRR = 7.5 wu`, magnetism fades `7.5 -> 15.0 wu`, falloff `7.5 -> 22.0 wu (100% -> 25%)`, bloom `2.4° -> 7.5°` (always keeps minimum spray).
- **M6D Pistol:** `range_wu = 40.0` (exact retail `bullet.proj +0x1c8`), `RRR = 15.0 wu` (`30.0 wu` @ 2×, exact `pistol.weap +0x3e8 = 30 wu`), zero distance falloff (`100%` to `40.0 wu`, `OpenCE projectiles.c:1544`), spread `0.20° -> 2.00°`.
- **Plasma Rifle / Plasma Pistol:** `range_wu = 50.0`, `RRR = 12.5 / 10.0 wu`, falloff `20.0 -> 50.0 wu (100% -> 45%)`, battery `0–100%` on HUD + cyan→amber→crimson heat/overheat color shift on both HUD and 3D weapon (plus flaring Plasma Rifle wings/rods).
- **Sniper Rifle:** `range_wu = 220.0`, `RRR = 17.5 / 35.0 / 175.0 wu` (`1× / 2× / 10×`), `0.31°` hip / `0.0°` scoped, **zero bullet bending** (`bend_magnetism = false`), tight `0.15 wu` torso / `0.10 wu` helmet hitbox.
- **Needler:** `range_wu = 20.0`, `RRR = 12.5 wu`, homing needles, 16 `needle01..16` crystal bones deplete as fired and spike up on reload.
- **Rocket Launcher:** `range_wu = 128.0`, `RRR = 17.5 / 35.0 wu`, `4.20 wu` blast (`1.45 wu` core, `340` peak dmg -> lethal to `~2.95 wu`).
- **Explosives & Reload:** Frag `2.50 wu` / Plasma `2.00 wu` blast cutoffs (`0` damage outside radius); firing mid-reload with `mag_ammo > 0` immediately cancels reload and fires with remaining old magazine ammo.
- **Verification:** Always keep `weapon_ranges_and_red_reticle_match_retail_halo_ce`, `grenade_blast_radius_and_falloff_match_retail_halo_ce`, and `shoot_to_cancel_reload_fires_immediately_with_old_mag_ammo` passing in `cargo test`.
