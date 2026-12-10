# Halo: Combat Evolved -> PSP-3000 — Default Mission & Full-Parity Porting Plan

> **Mandatory Default Playbook:** Every agent porting a new Halo CE campaign mission (or raising an existing mission to 100% 1:1 parity) MUST follow this plan end-to-end in order. Never skip directly from cooking to "done" — real Halo CE parity requires every phase below plus both **host parity trace tests** and the **480×272 PPSSPP Visual Gate**.
>
> **Companion References (read alongside this plan):**
> - `AGENTS.md` — Always-on parity, source-first, thermal, and visual-proof rules.
> - `.agents/skills/halo-ce-parity/SKILL.md` — ChupathingyCE C-engine reference paths, non-negotiable parity rules, and completed audit checklists.
> - `.agents/skills/game-porting/SKILL.md` — Cross-layer porting principles and concrete PSP-3000 difficulties & proven solutions from `a10`/`a30`.

---

## Phase 0 — Retail Map & Blam! Source Reconnaissance (Before Writing Any Code)

Before cooking or coding anything for mission `<map>` (`a10`, `a30`, `a50`, `b30`, `b40`, `c10`, `c20`, `c40`, `d20`, `d40`):

1. **Inventory Retail Xbox v5 `.map` Tags** (`<HOME>/Desktop/halo-psp-plan/extracted-rev2/maps/<map>.map`):
   - List all BSP sections (`sbsp`), their triangle/cluster/portal counts, world bounds, indoor vs. outdoor nature, and BSP switch triggers (`bspX,Y`).
   - List `scnr.player_starting_profiles[0]` (armed vs. unarmed, starting weapons, mag/reserve ammo, grenades).
   - List all unique character bipeds (`bipd`), vehicle types (`vehi`), weapons (`weap`), scenery/devices (`scen`/`mach`/`ctrl`), and skyboxes (`sky `).
   - List all encounters, squads, firing positions, command lists, trigger volumes, camera points, recorded animations, and HUD messages (`hmt `).
2. **Audit HaloScript Coverage (`0 unknown / 0 stubbed`)**:
   - Run `halo-cook` script coverage report on `<map>.map`.
   - Every single function called by `<map>.map` MUST be verified against `ChupathingyCE` (`<HOME>/Desktop/test-work/sierra-tools/cache/engine-chupa-d98982b8e92c1bf2c96cf9953b9b890b2a421616/source/hs/`).
   - Check enum values, bitmasks, and wait conditions explicitly (e.g., `ai_conversation_status` finished = `6`, `VEHICLE_TEST_SEAT_LIST`, `ai_living_count`, `volume_test_objects`, `device_get_position`).
3. **Check Memory & Pack Slot Budgets (PSP-3000 64 MB `MEMSIZE=1`)**:
   - Confirm worst-case cooked sizes fit runtime slabs with headroom:
     - `bspN.hpak <= 9.0 MB` per BSP slot (`section_slot_a`/`b`)
     - `shared.hpak <= SHARED_PACK_CAP` (currently `4 MB`) & texture count `<= MAX_SHARED_TEXTURES` (currently `256`)
     - `props.hpak` fits within prop arena; `sounds.hbnk` bank + stream buffers `<= 5 MB`
     - `EBOOT.PBP <= 4 MB` with `MEMSIZE=1` patched into `PARAM.SFO`
   - **Rule:** If a mission adds new characters/vehicles/textures that grow `shared.hpak` or texture counts, update the runtime slab constants **in the same change** — never allow silent `try_load_file` truncation.

---

## Phase 1 — Asset Cooking & Visual Fidelity Pipeline (`halo-tags` + `halo-cook`)

Cook and verify every pack for `<map>` with platform-appropriate PSP budgets that still protect hero fidelity:

1. **BSP Geometry, Shaders, Collision & Pathfinding (`bsp0..N.hpak`)**:
   - Cook lightmaps, PVS clusters, collision grid (`PackCollisionTri` with `COL_FLAG_CLIMBABLE` / `COL_FLAG_BREAKABLE`), and walkable pathfinding nav nodes (`sbsp` pathfinding).
   - **Shader Translation Check:** Audit every `sgla` (glass), `swat` (water), `schi`/`scex` (transparent/additive), and `senv` surface in the mission:
     - Retail Xbox `sgla` stores `alpha = 255` and uses pixel-shader Fresnel — verify `halo-cook/src/lib.rs` converts opaque glass bitmaps to authentic translucent alpha (`~46`) so windows never turn into solid black walls.
     - Skip untextured additive light-cone quads that would draw as opaque white/blue sheets.
   - For large outdoor missions (`a30`, `b30`, `b40`, `c40`), verify far-terrain tiles (`far_terrain.rs`) and per-BSP `ViewConfig` (`fog_start`, `far_plane`, `far_switch_out/in`).
2. **Shared Characters, Vehicles & Skeletal Animations (`shared.hpak`)**:
   - Include **every** character biped and vehicle used in `<map>` (never substitute `marine_armored` for `crewman`, `jackal`, `hunter`, `flood`, `sentinel`, etc.).
   - Enforce `<= 8` bones per draw part (`Step 3.3` GE hardware skinning invariant) and `0` lost triangles.
   - **Zero T-Pose Gate:** Verify EVERY biped model in `shared.hpak` has `anims >= 3` (idle, walk, fire/die). If a biped shares a skeleton with another tag (e.g., `crewman` -> `marine.antr`), wire the exact retail `antr` tag + unarmed/alert clip fallback queries in `halo-tags/src/anim.rs` and `shared_pack.rs`.
   - **Hero Quality Budget:** Cook `ModelId::Cyborg` (Master Chief) at Superhigh LOD `4` (`256×256` with `cyborg multipurpose` Olive-Drab Sage Green MJOLNIR + Metallic Gold visor).
3. **Placed Props, Cutscene Actors, Devices & Skyboxes (`props.hpak`)**:
   - Cook all scenery, machines/doors (`PROP_MODEL_LIFT_DOOR` + `frame` animation offsets), controls, vehicles, and cutscene bipeds with `bsp_mask` and `PROP_FLAG_NOT_PLACED_AUTO` preserved.
   - **Skybox Fidelity:** Cook skybox models at LOD `3` with rectangular power-of-two textures up to `256×256` / `512×128` — never downsample skyboxes to muddy `64×64`.
   - **Translucent Prop Glass & Holograms:** Ensure cryo tubes, cockpits, windshields (`sgla`), and holograms (Cortana, Monitor, Covenant holotanks) render with authentic translucency/luminous tint.
   - **Jaw / Lip-Sync Skinning:** Preserve `frame jawbone` where present (Keyes, Cortana) and generate anatomical chin/mouth hinge binding (`limb 11`) for talking bipeds without an explicit jawbone (`marine_armored`, `marine`, `crewman`, etc.).
4. **Scripts, HUD Messages, Recorded Animations & Lip-Sync (`scripts.hpak`)**:
   - Extract full HaloScript AST/bytecode, trigger volumes, camera points, command lists, recorded animations (2-tick keyframe cadence), `snd!` `mouth_data` clips, and `hmt ` HUD messages (`128`-byte buffer, mapped to real PSP control labels).
5. **Audio Bank & Streaming Dialogue (`sounds.hbnk`, `script_audio.hpak`, `*.hstr`)**:
   - Cook SFX bank + ADPCM music/dialogue streams (`<= 5 MB` budget).
   - Verify `audio.rs` strictly limits looping to `is_music && entry.is_loop != 0` so one-shot dialogue/SFX/device sounds never loop forever.

---

## Phase 2 — HaloScript VM, Cutscenes & Mission Sequencing (`halo-sim/src/hs_vm.rs`)

1. **Zero-Shortcut Opcode Execution**:
   - Implement any missing or mission-specific HS opcodes directly from `ChupathingyCE` (`source/hs/hs_library_external.c`, `ai_script.c`, `objects.c`, `camera.c`, `cinematics.c`).
   - Verify no match arm variable shadowing (`n.opcode`) and exact Blam! return types/enums.
2. **Cutscene Cameras & Framing**:
   - Support `camera_set`, `camera_set_relative`, `camera_set_first_person <unit>` (locked to `<unit>`'s eye with `camera_control = true`), and live `cinematic_set_near_clip_distance` (`0.01` for close-ups/cockpits).
   - Verify cutscene-skip (`Start`) leaves the world in the **exact same state** as watching the cutscene naturally (player pose, BSP, unlocked controls, active encounters, music, HUD).
3. **Cutscene Character Motion & Lip-Sync**:
   - Decode all 23 Blam! `recorded_animations` events with exact `bipd`/`vehi` speeds, yaw interpolation, walk velocity EMA smoothing, and smooth BSP floor snapping (`<= 0.08 wu/tick`).
   - Drive `mouth_aperture` at 30 Hz from `snd!` `mouth_data` during dialogue playback.
4. **Device & Vehicle Seat Scripting**:
   - Wire `unit_enter_vehicle` / `unit_exit_vehicle` / `vehicle_test_seat_list` / `unit_open` / `unit_close` / `device_set_position` so doors, elevators, light bridges, cryo tubes, and scripted dropships animate cleanly with real marker offsets (`"driver"`, `"camera"`, etc.).

---

## Phase 3 — Gameplay, Physics, Weapons & Player Parity (`halo-sim/src/lib.rs`)

1. **Starting Profile & Mission State**:
   - Apply retail `scnr.player_starting_profiles[0]` on mission boot and live mission transition (`unarmed` with `0` ammo/grenades when `0xFF`, armed with exact mag/reserve/grenades otherwise).
2. **Movement, Collision & Environment**:
   - Enforce retail `matg` / `cyborg.bipd` movement speeds, eye heights (`standing_eye_h`, `crouch_eye_h`), jump arc, crouch toggle/hold, climbable ladders (`COL_FLAG_CLIMBABLE`), and breakable glass (`COL_FLAG_BREAKABLE`).
   - Enforce 1:1 `ChupathingyCE` `biped_falling_damage` (`units/bipeds.c:790-845`: mid-air terminal velocity `< -14.5 wu/s` or abyss `z < -45` = instant death; landing `7.2..11.8 wu/s` scaled damage) + immediate 3rd-person collapsing Master Chief (`ModelId::Cyborg`) death animation and orbiting death camera.
3. **Combat, Weapons, Shields & Health**:
   - Use cooked retail `PackGameplayGlobals` (`weap`/`jpt!`/`matg`): shield stun `180` ticks (chip-damage reset), recharge `120` ticks, headshots, plasma EMP/overcharge, melee, frag/plasma grenades, weapon pickups/swaps, health packs, overshield/active camo.
4. **Safe Checkpoints (`C1–C5`) & BSP Streaming**:
   - Trigger `game_save` / `game_save_no_timeout` only under Halo CE safe conditions (grounded, shields/health safe, no imminent projectile/hazard).
   - Verify seamless dual-slot `switch_bsp` loading (`section_slot_a`/`b`) with `0 B` memory leak across back-and-forth transitions.

---

## Phase 4 — AI, Encounters & Vehicles Parity (`halo-sim/src/ai.rs` + `vehicles`)

> **Golden AI Rule:** Never "dumb down" AI (sight range, reaction, cover, flanking, grenades, firing cadence) to hit framerate. Optimize scheduling, spatial queries, and rendering instead while preserving full retail Halo CE combat intelligence.

1. **Encounters, Squads & Firing Positions**:
   - Spawn encounters strictly when HaloScript (`ai_place`, `ai_migrate`, `ai_allegiance`, `ai_set_respawn`) requests them — zero fake hardcoded combat spawns.
   - Verify team allegiances (Human, Covenant, Flood, Sentinel) and `ai_braindead` / `ai_disregard` / `ai_magically_see_players`.
2. **Command Lists & Multi-Story Floor Safety**:
   - Wake sleeping NPCs whenever `step_command_lists` drives them, forbid sleeping while `cmd_status >= 2`, and use tight arrival radii (`0.14–0.22 wu`).
   - **Indoor Ceiling-Teleport Prevention:** In `snap_hs_bipeds_and_riders`, ALWAYS cast downward from waist height (`bp[2] + 0.45 wu`) first; only perform a high `+6.0 wu` terrain rescue when there is **no floor** beneath waist height (prevents snapping indoor multi-story NPCs onto ceilings/roofs).
3. **Dropships & Mission Vehicles**:
   - Support 8-seat dropship capacity, `vehicle_load_magic` / `vehicle_unload` on `(ai_actors ...)`, terrain hover cushion (`+1.8 wu`), bay door animation (`unit_open`), and floor-safe troop unloading.
   - Support drivable/AI vehicles per mission (Warthog driver/gunner/passenger, Ghost, Banshee, Scorpion, Covenant Turret) with matching seat markers and 3rd-person chase camera collision raycast.

---

## Phase 5 — HUD, Controls & Platform UX Parity (`halo-psp/src/hud.rs`, `main.rs`)

1. **Unarmed vs. Armed HUD**:
   - When `fp_weapon.unarmed` is true, hide the top-left weapon/ammo visor, bullet bar, grenade box, `"No Ammo"`, and aiming reticle; restore automatically once the player receives a weapon.
2. **Prompts, Banners & Zero Overlap**:
   - Render full `128`-byte `help_text` with 2-line word wrap and real PSP control icons (`[Stick]`, `[Face Btns]`, `[D-Up/Cross]`, `[D-Right/Circle]`, `[D-Left/Square]`, `[D-Down]`, `[L]`, `[R]`, `[Select]`, `[Start]`).
   - Keep `BANNER_CHECKPOINT`, `BANNER_CHAPTER`, `BANNER_OBJECTIVE`, and `help_text` on non-overlapping Y lanes.
   - Keep `tools/ppsspp_pc_controls.ini` documented and consistent with PSP button actions.
3. **Navpoints, Motion Tracker & Scope**:
   - Verify 3D-projected orange navpoint chevrons (`activate_nav_point_*`), motion tracker range (`15m`) & velocity-gated ally/enemy blips, damage direction arcs, and 2x/8x scope brackets.

---

## Visual Stability & Zero-Flicker / Zero-Popping Standard (All Levels)
Every ported mission and multiplayer map MUST maintain **minimal flickering and zero phasing in/out** across **objects, skybox, terrain, characters, and level geometry**:
- **Terrain & Level Geometry (Zero Floor Wedges / Wall Holes / Seam Lines):**
  - Cook all BSPs with conforming symmetric edge subdivision (`wall_edge_limit = 4.5 wu`, `floor_edge_limit = 4.5 wu`) so neighbouring triangles never produce T-junction dotted floor lines.
  - Route all near-camera BSP clusters and `far_tile_near_batches` crossing `near_plane + 0.05` through CPU Sutherland–Hodgman near-plane trimming (`crates/halo-psp/src/near_clip.rs`) so the PSP GE never drops close ground or wall triangles whole.
  - Maintain crisp 16-bit depth precision via adaptive wall-safe `near_plane` (`~0.48–0.52 wu` outdoors in the open, smoothly tightening to `0.20 wu` when hugging a wall) plus tight per-map `far_plane` and depth-biased coarse `far_list` tiles (`sceGuDepthRange(65480, 0)`) to prevent distant cliff Z-fighting.
- **Skybox (Zero Checkerboard / Zero Missing Frames):**
  - Always clip `draw_sky_prop` triangles through `near_clip::draw_clipped_prop_tris` so large sky dome & Halo ring triangles never drop out when a vertex rotates behind the camera.
  - Replace dummy clear-sky bitmaps cleanly on `sky_layer = 0` and integer-shift per-triangle UVs to stay within `[-16, 16]` without clamping stretch.
- **Objects & Props (Zero Popping / Phasing In & Out):**
  - Size `bsp_tri_budget`, `near_tile_tris` (`>= 6,500`), and `prop_budget` so visible rocks, bases, trees, vehicles, and crates stay consistently drawn across camera pans without popping in/out frame-to-frame.
  - Sort clusters front-to-back and never drop foreground geometry or objects abruptly under minor camera movement.
- **Characters (Zero Color Flicker / Disappearing / Animation Glitches):**
  - Use single-pass pre-baked hardware CLUT swaps (`TEAM_RED_CLUTS` / `TEAM_BLUE_CLUTS`) for Multiplayer Spartan armor — never budget-gated 2nd additive passes that flicker colors.
  - Reject `anim_type != 0` delta overlays in `extract_character_anims_styled`, render dead bodies with skinned `ANIM_CLIP_DIE`, and keep character draw distance generous (`180 wu` in MP) with zero spurious campaign checkpoint reverts during Multiplayer.
- **Temporal Verification (Not Just Single Screenshots):**
  - Always verify visual stability across consecutive frames using `python3 tools/dev.py harness <map>` (8s+ scripted/user replay, `ffmpeg` 2-second splices + `gameplay.mp4` + `contact_sheet.png`) so flickering, popping, and phasing bugs are caught before shipping.

## Phase 6 — Mandatory Verification Gates (Do Not Declare Done Until All 4 Pass)

### Fast Deterministic CLI (`tools/dev.py` — Use for All Repeated Tasks)
- `python3 tools/dev.py cook <map> --all` — Thermal-guarded cook + automatic PSP-3000 slab budget assertions (`shared.hpak <= 4 MB`, `bsp0.hpak <= 9 MB`).
- `python3 tools/dev.py inspect <map>` — Inspect pack sizes, texture counts, and `0 anims` T-pose warnings.
- `python3 tools/dev.py verify` — One-command `temp` + full `cargo test` + `MEMSIZE=1` `EBOOT.PBP` build + SHA-256 staging + PPSSPP hygiene cleanup.
- `python3 tools/dev.py capture <map> --frames 1,12,60 [--mp4]` — Automated PPSSPP capture + PPM->PNG conversion (+ optional `ffmpeg` `.mp4` reel) + auto-cleanup.
- `python3 tools/dev.py sync-psp` — SHA-256 verified sync to mounted `/Volumes/PSP` SD card.

### Gate 1 — Automated Host Parity Tests (`python3 tools/dev.py test`)
Add a dedicated mission parity test in `crates/halo-sim/src/lib.rs` verifying:
- Intro cutscene camera/actors/lip-sync + natural cutscene end AND skip equivalence.
- Starting profile (armed/unarmed, ammo, grenades).
- Key scripted NPC positions (confirming correct floor `z`, never ceiling-snapped) & animations (`anims > 0`).
- Every major encounter spawn, dropship arrival/unload, BSP switch, and objective progression.
- Fall damage death (`terminal < -14.5` & lethal landing `< -11.8`) + immediate `death_cam_ticks > 0`.

### Gate 2 — Clean PSP Build & Staging (`CARGO_BUILD_JOBS=1 ./tools/build-eboot.sh`)
- Zero compiler warnings; `PARAM.SFO` patched with `MEMSIZE=1` (64 MB mode).
- Verify SHA-256 match between `target/mipsel-sony-psp/release/EBOOT.PBP` and `<HOME>/.config/ppsspp/PSP/GAME/HALO/EBOOT.PBP`.
- Check thermals (`python3 <HOME>/.gemini/antigravity/scratch/check_temp.py`) before & after heavy compiles/cooks/runs (pause 60s if `soc_avg >= 56.0°C`).

### Gate 3 — Visual Proof on PPSSPP (480×272 Screenshots via `read_file`)
**Never trust host tests alone.** Capture and visually inspect actual 480×272 PPSSPP PNG screenshots for EVERY mission beat:
1. Opening cutscene shots (skybox sharpness, character faces/mouths, hero Master Chief armor/visor, glass/holograms, zero clipping).
2. Gameplay start (correct HUD state armed/unarmed, zero text overlap/truncation, correct characters in natural animated stance — zero T-poses, clear windows).
3. First combat encounter & vehicle/dropship beat (correct enemies, smooth movement, readable skybox & lighting).
4. Remove all temporary `.flag` and `perf/vid_*.ppm` files after capture.

### Gate 4 — Performance, Memory & Real PSP-3000 Hardware Check
- Confirm target 30 fps stability (`0` missed frames on baseline path), `kernel_free` nominal (`memory_report.txt`), `0 B` BSP reload drift, and no audio underruns.
- When `/Volumes/PSP` SD card is mounted, sync `EBOOT.PBP` + updated `packs/<map>/` and verify on retail PSP-3000 hardware.

---

## Campaign Mission Porting Tracker

| Mission | Map | Status | Remaining Parity Focus |
|---|---|---|---|
| 1. The Pillar of Autumn | `a10.map` | **Playable + Batch 1 & 2 Parity Verified (`3ce2b12`)** | Full bridge -> cafeteria -> airlock -> lifepod end-to-end walkthrough audit |
| 2. Halo | `a30.map` | **Playable + LZ/Dropship/Intro Parity Verified (`3ce2b12`)** | Full 3-site marine rescue (`cliff`/`rubble`/`river`) + Warthog + Pelican extraction audit |
| 3. The Truth and Reconciliation | `a50.map` | Planned | Follow Phases 0–6 (night skybox, Sniper Rifle, Spirit gravity lift, ship interior) |
| 4. The Silent Cartographer | `b30.map` | Planned | Follow Phases 0–6 (island beach assault, Warthog, Hunters, security/cartographer shafts) |
| 5. Assault on the Control Room | `b40.map` | Planned | Follow Phases 0–6 (snow BSPs, Scorpion tank, Banshee, bridges) |
| 6. 343 Guilty Spark | `c10.map` | Planned | Follow Phases 0–6 (swamp fog, Flood forms, Monitor, Jenkins helmet-cam cutscene) |
| 7. The Library | `c20.map` | Planned | Follow Phases 0–6 (Monitor escort, Flood waves, multi-floor elevators) |
| 8. Two Betrayals | `c40.map` | Planned | Follow Phases 0–6 (Sentinel vs. Flood vs. Covenant 3-way AI, Banshee pulse generators) |
| 9. Keyes | `d20.map` | Planned | Follow Phases 0–6 (damaged Truth & Reconciliation, Flood/Covenant brawls) |
| 10. The Maw | `d40.map` | Planned | Follow Phases 0–6 (engine room destruction, Warthog trench run timer, outro cutscene) |
