# Halo: Combat Evolved — Native PSP Port (`halo-psp`) Project Context

> Living status, architecture, decisions, controls, and phase log for the native Rust PSP port of **Halo: Combat Evolved** (Xbox retail v5 `.map`, build `01.10.12.2276`).

| **Phase 5** | *latest* | Full `a10` (7 BSPs, 4.18–6.38 MB) + `a30` (2 BSPs, 4.66–4.79 MB) cooking, `scnr` HaloScript coverage (0 unknown fns), 126+74 trigger volumes, 292+25 cameras, 12+2 BSP switches, zero-alloc `ScriptVm`, high-prio dual-slot background BSP streamer (`section_slot_a`/`b`), reusable 768 KB BSP VRAM slab, PSP-3000 `memory_report.txt` (`NOMINAL`), exact Bungie `antr` 1:1 FP AR & Pistol framing, `sceGuCopyImage` live video capture | `a10`: `cpu_script p99 = 0.039 ms`, `cpu_ai = 1.50 ms`, `tris = 11,150`, `tx = 23`, **0 missed frames**, `kernel_free = 15.8 MB`, `reload_drift = 0 B` — **PASS** |

---

## 0. Strict 1:1 Halo CE Parity Mandate (NON-NEGOTIABLE)
> **See `.agents/skills/halo-ce-parity/SKILL.md` and `AGENTS.md` (always-on rules).**
- **Perfect 1:1 Parity Standard:** Every cutscene, animation, lip-sync movement, character model/permutation, vehicle/seat attachment, AI encounter, HaloScript opcode, and camera shot MUST match retail Xbox **Halo: Combat Evolved** (build `01.10.12.2276`), verified directly against the decompiled Blam! C source (`ChupathingyCE` at `<HOME>/Desktop/test-work/sierra-tools/cache/engine-chupa-d98982b8e92c1bf2c96cf9953b9b890b2a421616/source/`) and retail `.map` tags.
- **Zero Shortcuts:** Never use fake spawns (`spawn_a30_vehicles`), fallback character models (`marine_armored` for `crewman`/`jackal`), silently stubbed HS opcodes (`camera_set_first_person`, `cinematic_set_near_clip_distance`), or approximated status codes (`ai_conversation_status`).
- **Completed P0 Real-Hardware Parity Audit (8/8 Host + PPSSPP Visually Verified):**
  1. [x] `a10` Captain Keyes mouth lip-sync (`snd!` `mouth_data` + `frame jawbone` + `stand talk` `rfl`/`tfl` bitmask) & bridge movement/floor-snapping
  2. [x] `a10` Cortana bridge hologram visibility (`cinematic_set_near_clip_distance 0.01`, luminous translucent violet-cyan `PROP_BLEND_ALPHA_BLEND` hologram, `x10`/`x20` lip-sync)
  3. [x] `a10` Sgt. Johnson cutscene movement (23-event Blam! `recorded_animations`, `alert` walk velocity, yaw-wrap, floor-snapping)
  4. [x] `a30` Enemies spawning & fighting (`ai_conversation_status` finished=`6`, `BEGIN_RANDOM` Fisher-Yates full execution, 8-seat dropship capacity + floor-safe unloading)
  5. [x] `a30` Covenant Spirit Dropship (`lz_cship` et al.) flight/descent (`crouch` bit 0 = descend, BSP hover cushion `+1.8 wu`, `unit_open` bay doors, zero fake LZ vehicles)
  6. [x] `a30` Opening lifepod crash cutscene (`camera_set_first_person chief` cockpit tracking, `camera_set_relative`, `near_plane = 0.01`, `intro_pod_fly`/`intro_pod_fly_2`)
  7. [x] `a10` Tutorial Cryo Bay characters (`characters\crewman\crewman` for Sam & Tech Officer, plus `jackal`/`captain`/`marine` in `shared.hpak`)
  8. [x] `a10` Cryo Tube status & player positioning (`unit_enter_vehicle` seat camera/lock, translucent frosted `cryotube_1` glass, full-clearance `1.15 wu` animated door on `unit_open`/`unit_close`)
- **Completed Batch 2 Parity Audit (`3ce2b12`, 10/10 Host + PPSSPP Visually Verified; 78/78 tests passing):**
  9. [x] Talking human jaw lip-sync (`marine_armored`/Sgt. Johnson, `marine`, `crewman` anatomical `limb 11` chin hinge + `snd!` `mouth_data`)
  10. [x] High-fidelity skyboxes (LOD `3`, `256×256` & `512×128` rectangular power-of-two textures)
  11. [x] Smooth character walking (2-tick `recorded_animations`, yaw lerp + velocity EMA, smooth gait)
  12. [x] Hero Master Chief polish (`cyborg` Superhigh LOD `4`, `256×256` Olive-Drab Sage Green MJOLNIR + Metallic Gold visor, reclined inside `cryotube_1`)
  13. [x] Cryo Bay observation booth Tech Officer & Sam visible and animated (waist-height floor snap fixing ceiling teleport, translucent BSP `sgla` glass `alpha = 46`, `Crewman` `marine.antr` 4 clips, `SHARED_PACK_CAP = 4 MB`, `MAX_SHARED_TEXTURES = 256`)
  14. [x] Cryo-tube exit (`[D-Left]`/`[Square]`, `VEHICLE_TEST_SEAT_LIST`) & one-shot SFX loop fix (`audio.rs:913`)
  15. [x] Unarmed `a10` tutorial (`starting_profile`, `0` ammo/grenades, weapon/ammo/reticle hidden while unarmed)
  16. [x] Non-overlapping, non-truncated HUD (`PackHudMessage.text = [u8; 128]`, accurate PSP button prompts, separated `Checkpoint... Done` row)
  17. [x] Invert-look prompt accept/cancel buttons (`[D-Up]`/`[Cross]` & `[D-Right]`/`[Circle]`) + PC PPSSPP keymap documentation
  18. [x] Standard Halo CE fall damage (`ChupathingyCE` `biped_falling_damage`) + 3rd-person collapsing `ModelId::Cyborg` death animation & death camera
- **Default Mission Porting Plan:** Follow `MISSION_PORTING_PLAN.md` (Phases 0–6: Recon -> Cooking -> HaloScript/Cutscenes -> Gameplay/Physics -> AI/Vehicles -> HUD/Controls -> 4 Verification Gates) for every mission ported to full Halo CE parity.
- **Porting Institutional Knowledge:** See `.agents/skills/game-porting/SKILL.md` for all cross-layer parity requirements, difficulties encountered, and proven solutions from this port.

---

## 1. Active Scope & Constraints
- **Campaign Focus (for now):** First two campaign missions only:
  1. **The Pillar of Autumn (`a10.map`)** — 7 gameplay BSP sections (`a10a`..`a10g`)
  2. **Halo (`a30.map`)** — 2 huge outdoor BSP sections (`a30_a`, `a30_b`)
  *(Remaining 8 missions deferred until `a10` + `a30` are playable end-to-end.)*
- **Target Hardware:** **PSP-3000** (64 MB RAM via `MEMSIZE=1`, 333 MHz MIPS R4000 + VFPU, GE GPU, 2 MB eDRAM VRAM).
- **Day-to-Day Testing:** **PPSSPP** (`/Applications/PPSSPPSDL.app`) with automated CSV performance captures (`perf-report`) and 480×272 framebuffer screenshots (`perf/frame.ppm`).
- **Thermal Policy (Dev Machine):** Monitor Apple Silicon SoC sensors via `<HOME>/.gemini/antigravity/scratch/check_temp.py`. Always compile with `CARGO_BUILD_JOBS=1`. Pause and wait for cooldown whenever `soc_avg >= 56.0°C`.
- **Clean Repo Rule:** No Xbox `.map`, `.iso`, or `.hpak` game assets are ever committed to git. Extracted maps live in `~/Desktop/halo-psp-plan/extracted-rev2/maps/`, cooked packs in `~/Desktop/halo-psp-plan/cooked-packs/`, and PPSSPP runtime files in `~/.config/ppsspp/PSP/GAME/HALO/`.

---

## 2. Repository Architecture
| Crate / Tool | Purpose | Key Constraints |
|---|---|---|
| `crates/pack-format` | Flat 16-byte-aligned binary formats (`HPAK` level packs + `SHPK` shared packs) | `#![no_std]`, 40-byte `PackHeader`, `PACK_VERSION = 1` |
| `crates/psp-math` | `Vec3`, `Vec4`, `Mat4` scalar + PSP `vfpu_asm!` (`vmmul.q`, `vtfm4.q`) | `#![no_std]`, `< 1e-5` parity vs scalar |
| `crates/halo-prof` | 14-field CSV profiler, 32-bit wrapping microsecond timer, 16-byte bump `Arena` | `#![no_std]`, zero symbols when `--no-default-features` |
| `crates/halo-tags` | Xbox v5 zlib `.map` reader: `sbsp`, `bitm` (Morton/DXT1/3/5), `mode` models, `scnr` encounters, `sbsp` pathfinding | Host-only (`std`) |
| `crates/halo-cook` | Offline asset cooker (`bspN.hpak` ≤ 9 MB slot, `shared.hpak` ≤ 10 MB row) | Edge split, lightmap bake, CLUT8/CLUT4 swizzle, far terrain, navmesh |
| `crates/halo-sim` | Deterministic 30 Hz gameplay, collision, weapons, AI & tiered scheduler | `#![no_std]`, **ZERO `alloc`**, `World` = 26 KB |
| `crates/halo-psp` | Native PSP EBOOT renderer (GE/GUM), VRAM texture cache, HUD, profiler | `mipsel-sony-psp`, `MEMSIZE=1` (40 MB reserved at boot) |
| `tools/perf-report` | Automated CSV budget, 5%-regression, and missed-frame gate evaluator | Matches `PLAN.md` budgets |

---

## 3. Completed Phases & Gate Baselines

| Phase | Commit | Key Deliverables | Strict Gate Metrics (PPSSPP) |
|---|---|---|---|
| **Phase 0** | `66d6a15` | CI, `pack-format`, `psp-math` VFPU (`vfpu_ok=true`), `halo-prof`, `perf-report`, `MEMSIZE=1` 40 MB boot reserve (`full_40mb=true`), 816 KB VRAM double-buffered `Psm5650`+`Psm4444` | 0 profiler symbols without feature; 0 missed frames |
| **Phase 1** | `73c0c82` | Xbox v5 `.map`/`sbsp`/`bitm` extractor, lightmap bake, CLUT8 swizzled 1.2 MB VRAM cache, 6-plane frustum + PVS culling, 32 m far terrain + 256 KB 512² sheet, sky dome, 4 surface presets | `b30a` (`1.84 MB`): `tris p99 = 6,714`, `far_tris = 132`, `tex_changes = 54`, `mean_err = 1.03/255` — **PASS** |
| **Phase 2** | `2e8678b` | Zero-alloc `halo-sim`, 18-action `BindingTable`, 32-bit raycast & capsule-tri spatial grid, MA5B AR / M6D Pistol / Frag Grenades / Melee, PSP aim-assist override, 2-vertex GE sprite HUD | `a10a`: `tris p99 = 13,812`, `tex_changes = 15`, `cpu_sim = 0.58 ms`, `hud_mismatches = 0` — **PASS** |
| **Phase 3** | `c341858` | Xbox `mode` lowest-LOD extractor, `shared.hpak` (`≤8` bones/part, 128 px CLUT8 FP weapons, 64 px CLUT4 characters), 20 patrolling Elites & Grunts, blob shadows, 256 particles, 32 decals | 20-enemy gate: `tris p99 = 14,919`, `tex_changes = 36`, `cpu_sim = 2.84 ms`, `vram_tex = 336 KB` — **PASS** |
| **Phase 4** | `977f03d` | `scnr` encounters (`a10`: 39 encs / 2,381 FPs; `a30`: 22 encs / 4,645 FPs), `sbsp` walkable navmesh (`a10a`: 2,568 nodes / 80 KB; `a30_a`: 7,463 nodes / 193 KB), sight/hearing perception, navmesh movement, Elite/Grunt/Marine combat & grenades, `≤16` 30 Hz tiered AI scheduler, early-out 2D DDA LOS | `fight`: `cpu_ai p99 = 1.38 ms`, `tris = 10,355`, `tx = 20` (**PASS**)<br>`ai-stress` (20 combat AI, `16/18` @ 30 Hz): `cpu_ai p99 = 4.76 ms`, `tris = 14,817`, `tx = 36` (**PASS**) |

| **Phase 6** | `298614f` | NZ:P-inspired PSP hardware `PsmDxt1` (4 bpp, zero CLUT loads) + strict `align(16)` VFPU safety; Xbox `a30` vehicle models (`Warthog` 486 tris, `Banshee` 172 tris, `Pelican` 675 tris, `CovenantDropship` 1,625 tris — all `<=8` bones/part, 64 px CLUT4), zero-alloc `vehicle.rs` (4-wheel Warthog suspension/steering/powerslide/roadkill, 3 seats, LAAG chaingun, auto-boarding AI Marine gunner, Banshee 3D flight + AI patrol, Pelican dropship unload, 3rd-person wall-clamped chase cam, `map_a30.flag` switch) | `a30-vehicles`: `tris p99 = 7,941`, `far_tris = 46`, `tx = 46`, `cpu_sim = 5.36 ms`, `cpu_ai = 0.148 ms`, `free VRAM = 546 KB`, **0 missed frames** (**PASS**)<br>`a10` regression: `tris = 12,082`, `tx = 24`, **0 missed frames** (**PASS**) |
| **Phase 7** | `dbdd4a7` | Xbox `snd!` ADPCM extractor (`a10` & `a30`), shared `#![no_std]` branchless Xbox IMA ADPCM codec (`pack-format::adpcm`) + fused Q15 decode-mix, `sounds.hbnk` (`434 KB` resident SFX) + `>5s` `.hstr` streams (`music.hstr` `31.3 dB` SNR, `dialog_intro.hstr`, `dialog_combat.hstr`), 3D attenuation/pan & 16-voice priority allocator (`halo-sim::audio`, 0 `sound_` stubs), 333 MHz PSP-3000 boot clock (`scePowerSetClockFrequency`), VBlank-aligned hardware 22.05 kHz SRC mixer thread + background stream reader, `docs/media-engine.md` 5-row path table | `a10`: `cpu_audio p99 = 2.514 ms`, `cpu_sim = 2.058 ms` (-30%), `cpu_ai = 0.877 ms` (-34%), `0` underruns, `0` missed (**PASS**)<br>`voice-stress` (900 ticks @ 16/16 voices): `cpu_audio p99 = 2.555 ms`, `0` underruns, `0` missed (**PASS**)<br>`a10a→a10b` stream + audio (`5.78 MB` in `93.8 ms`), `a30-vehicles`: `0` underruns, `0` missed, `498–502 KB / 5,120 KB` audio RAM (**PASS**) |
| **Phase 9 + Animations** | *latest* | **Real Halo CE Animations:** Xbox `antr` skeletal clip extractor (`Idle`/`Walk`/`Fire`/`Die` for Elite, Grunt, Marine), PSP GE hardware 8-bone skinning (`sceGuBoneMatrix` + `WEIGHT_8BIT | WEIGHTS8` + dying corpses), full Halo CE FP weapon animations (walk bob, recoil climb, reload tilt/slap, melee lunge, swap, grenade dip, hit flinch). **Extensible Campaign & Phase 9:** 10-mission `CAMPAIGN_MISSIONS` registry (`pack-format::campaign`) with automatic `ms0:` pack discovery & zero-leak live mission switching (`a10` ↔ `a30` ↔ any future cooked map), 30 Hz timed campaign scripting (chapter cards, intro/combat dialogue, `sleep` waves, objectives, `game_save` checkpoints, mission-complete → next-mission handoff, **0 script stubs**), `halo-menu` (`opt-level="s"`: Main, Mission Select, Pause, Controls & Settings with presets, Aim Assist Off/Orig/PSP, Sensitivity, Invert Y, Hold/Toggle Crouch, interactive remap/swap/Start-protect persisted in CRC32 `controls.bin`), CRC32 `checkpoint.bin` (900-tick bit-exact parity), Full Halo CE HUD (Motion Tracker Radar, 8-segment health, low-shield flash, magazine pips, campaign banners, aim-assist LOS wall occlusion) | `menu`: `vblanks max=2.0`, `0` missed (**PASS**)<br>`a10`: `cpu_list=1.669 ms`, `cpu_sim=2.199 ms`, `cpu_ai=0.875 ms`, `0` missed, `0` underruns (**PASS**)<br>`a30-vehicles`: `cpu_list=1.249 ms`, `tris=7,943`, `0` missed, `0` underruns (**PASS**)<br>62/62 host tests PASS, `--no-default-features` 0 warnings, `EBOOT.PBP = 2.3 MB <= 4 MB` |

---

## 4. Critical Platform Findings & Upstream Workarounds
1. **`rust-psp::sceGumLookAt` upstream bug:** `gum_look_at` shadows its `&mut ScePspFMatrix4` parameter with `let mut mat = ...` and never writes back, leaving the View matrix as Identity! **Fix:** Build the exact right-handed look-at `ScePspFMatrix4` directly in `halo-psp/src/main.rs` and load via `sceGumLoadMatrix`.
2. **Halo CE units & winding:** `1 Halo world unit (wu) = 3.048 m`. Xbox `sbsp` triangles are **CW** front-facing (`FrontFaceDirection::Clockwise`), `VERSION = 5`, tag index header = **36 bytes** (vs PC 40), `sbsp` offsets shifted `-0x10` vs PC.
3. **`cargo-psp` `mksfo` lacks `MEMSIZE=1`:** Patched via `tools/patch-sfo-memsize.py` + `pack-pbp` in `tools/build-eboot.sh`.
4. **`rust-psp` `vfpu_asm!` register aliases:** Needs `global_asm!(".set __psp_regnum_$ra, 31", ...)` and `vtfm4.q C200, E000, C100` (transposed `E000`) for column-major `Mat4`.
5. **`PsmT4` / `TEXTURE_16BIT`:** `TEXTURE_16BIT` maps `i16` to `[-1, +1)` → pack `(uv * 1024.0) as i16` with `sceGuTexScale(32.0, 32.0)`. `PsmT4` packs even pixel in low nibble, odd in high nibble, swizzled with `row_bytes = width / 2`.

---

## 5. PPSSPP PC Keyboard Controls (`tools/ppsspp_pc_controls.ini`)
Synced to `~/.config/ppsspp/PSP/SYSTEM/controls.ini` (gamepad `10-xxx` preserved):
- **Move:** `W` `A` `S` `D` (`△` `□` `×` `○`)
- **Look:** `Arrow Keys` or `I` `J` `K` `L` (Analog Stick)
- **Fire:** `F` or `Enter` (`R`) | **Grenade:** `G` (`L`)
- **Jump:** `Space` (D-Up) | **Crouch:** `C` / `LShift` (D-Down)
- **Reload / Use:** `R` (D-Left) | **Switch Weapon:** `Q` / `Tab` (D-Right)
- **Scope Zoom:** `E` (`Select`) | **Pause:** `P` (`Start`)

---

## 6. Roadmap (Next Phases for `a10` + `a30`)
- [x] **Visual Polish (DONE):** 1:1 Halo CE FP weapon framing (AR & Pistol), camera-billboarded realistic-scale plasma bolts & muzzle flashes, verified via live 480×272 PSP framebuffer screenshots.
- [x] **Phase 5 — HaloScript & Level Section Streaming (DONE):** Cook all 7 gameplay BSPs of `a10` (`a10a`..`a10g`) and both BSPs of `a30` (`a30_a`, `a30_b`), extract `scnr` trigger volumes & HaloScript nodes, stream next BSP asynchronously into `section_slot_b` / swap slots seamlessly with zero hitches.
- [x] **Phase 6 — Vehicles (DONE):** Warthog physics, turret/driver seats, and outdoor driving across *Halo* (`a30_a` & `a30_b`).
- [x] **Phase 7 — Audio (DONE):** Xbox IMA ADPCM weapon/impact/vehicle/AI SFX (`sounds.hbnk`), 3D spatialization + 16-voice priority mixer, Memory Stick music & dialogue streaming (`0` underruns across BSP switches & 900-tick 16-voice stress test), `333 MHz` PSP-3000 clock boost.
- [x] **Phase 9 + Real Animations (DONE):** Hardware 8-bone `antr` skeletal animations & FP weapon animations, extensible 10-mission campaign registry & timed scripting (`0` stubs), `halo-menu` (Main, Mission Select, Pause, Controls & Remap → `controls.bin`), `checkpoint.bin` (900-tick parity), Full Halo CE HUD + Motion Tracker Radar.


### Plan Revision v2.0 — True 1:1 Halo: Combat Evolved Parity Roadmap (Active!)
Guided by `<HOME>/Desktop/halo-psp-plan/research/halo-ce-gameplay-reference.md`, `ui.map` / `a10.map` / `a30.map` retail Xbox assets, and Sierra-III's data-driven architecture (see `<HOME>/Desktop/halo-psp-plan/phases/phase-10-true-1to1-parity.md`):
- [x] **Phase 10A — Authentic `ui.map` Main Menu (DONE & VERIFIED):** 3D rotating Halo Ringworld (`levels\ui\ui`), `halo_logo`, Gregorian chant theme (`title1`), Bungie UI fonts, Difficulty Select (`Easy/Normal/Heroic/Legendary`), mission preview thumbnails.
- [x] **Phase 10B — Authentic Bungie Bitmap HUD (DONE & VERIFIED):** Real `bitm` curved weapon/ammo/grenade visor panel (top-left), curved shield/segmented health bars (top-right), circular sweeping Motion Tracker (bottom-left), weapon-accurate reticles, live MA5B digital ammo screen.
- [x] **Phase 10C — Master Chief FP Hands & Weapon `antr` (DONE & VERIFIED):** Real `characters\cyborg\fp\fp` MJOLNIR olive-green armor + charcoal gloved hands merged into unified `antr` skeletons for MA5B Assault Rifle (10 clips, 87f reload, live glowing 3D `numbers_plate` digits), M6D Pistol (9 clips, 35f flip, 65f/67f reload), Plasma Rifle (9 clips), and Plasma Pistol (9 clips) in `packs/ui/fp_weapons.hpak` (`1.4 MB` v2 sparse quantized channels, ~78% anim RAM saved), plus real cropped Bungie Xbox muzzle flashes (`flash h ar fp` / `flash h pistol` / `flash c generic muzzle`) and `a10`/`a30` 30 fps `0`-missed-frame perf gates (`perf/baselines/10c/`).
- [x] **Phase 10D — Placed Map Objects, Animated Doors & Tag Dump (DONE & VERIFIED):** 100% data-driven `packs/<map>/props.hpak` (`a10` = `1.29 MB`, `41` models, `537` placements, `245` machines, `61` pickups, `379` script object names; `a30` = `681 KB`, `19` models, `726` placements, pine trees, granite boulders, crashed Bumblebee escape pod, Beam Emitters, Torpedo Bridge), `halo-cook --dump-gameplay` rev2 tag extractor (`matg`, `bipd`/`coll`, `weap`, `jpt!`, `player_starting_profiles`), animated split-leaf & lift doors with dynamic collision + `device_set_position`/`device_get_position`, non-regenerating health + Health Packs + Overshield + 2-weapon Hold-LEFT swap + enemy weapon/grenade drops (`a10`/`a30` 30 fps `0`-missed-frame perf gates `PASS` in `perf/baselines/10d/`).
- [ ] **Phase 10E — Real HaloScript Bytecode VM, Cutscenes & Full `a10`/`a30`:** Real `script_syntax_data` AST interpreter, `cinematic_start`/`camera_set`/`recording_play` cutscenes, real `a10` Cryo Bay tutorial → Bridge/Keyes Pistol → all 7 BSPs → `a30` Warthog & Marine rescues (zero mission-specific Rust code!).
- [ ] **Phase 10F — Explosions, Camera Shake & OpenCE §9 Parity:** Real `effe`/`jpt!` explosion timings & hull shakes, breakable glass, C1–C5 checkpoint safety, 92-tick death camera + revert, headshots, plasma overheat/battery, off-screen corpse physics.

---

## 5. Project Dev, Cook, Capture & QA Tools Reference (MANDATORY FOR ALL AGENTS)

Always use these deterministic tools instead of writing ad-hoc inline shell/Python scripts:

| Tool / Path | Purpose | Exact Command |
|---|---|---|
| **`tools/dev.py`** | Unified deterministic CLI (`CARGO_BUILD_JOBS=1`, thermal guard, budget checks, PPM->PNG, SHA-256) | `python3 tools/dev.py <cmd>` (see subcommands below) |
| `tools/dev.py verify` | Full CI gate: thermal check + host tests + `MEMSIZE=1` EBOOT build + PPSSPP staging + SHA-256 + cleanup | `python3 tools/dev.py verify` |
| `tools/dev.py cook` | Cook retail `.map` packs to `~/.config/ppsspp/PSP/GAME/HALO/packs/<map>/` + assert `shared<=4MB`, `bsp<=9MB` | `python3 tools/dev.py cook <map> [--bsp 0 \| --shared \| --props \| --scripts \| --all]` |
| `tools/dev.py capture` | Launch PPSSPP, capture frames -> PNG (+ optional `ffmpeg` `.mp4`), auto-clean `.flag`/`.ppm` | `python3 tools/dev.py capture <map> --frames 1,12,60 [--out <dir>] [--mp4]` |
| `tools/dev.py inspect` | Inspect cooked pack sizes, texture table headroom (`N/256`), and detect `0 anims` T-pose models | `python3 tools/dev.py inspect <map>` |
| `tools/dev.py test` | Run host workspace unit & parity trace tests | `python3 tools/dev.py test [filter] [--nocapture]` |
| `tools/dev.py build` | Thermal-guarded `EBOOT.PBP` build + stage + SHA-256 verification | `python3 tools/dev.py build` |
| `tools/dev.py sync-psp` | Sync `EBOOT.PBP` + `packs/` to mounted `/Volumes/PSP/PSP/GAME/HALO/` with SHA-256 verification | `python3 tools/dev.py sync-psp` |
| `tools/dev.py temp` / `clean-ppsspp` | Check Apple Silicon SoC thermals / remove leftover `.flag` & `vid_*.ppm` files | `python3 tools/dev.py temp` |
| **`tools/build-eboot.sh`** | Builds MIPS PSP release `EBOOT.PBP` and patches `MEMSIZE=1` via `tools/patch-sfo-memsize.py` | `CARGO_BUILD_JOBS=1 ./tools/build-eboot.sh` |
| **`tools/ppsspp_pc_controls.ini`** | Reference PC keyboard mapping for PPSSPP (`WASD` move, Arrows/`IJKL` look, `R` action/exit cryo, `Q`/`Tab` cancel/invert) | Reference file |
| **`check_temp.py`** | Apple Silicon SoC thermal monitor (pause 60s if `soc_avg >= 56.0°C`) | `python3 <HOME>/.gemini/antigravity/scratch/check_temp.py` |
| **Retail Xbox v5 `.map` Files** | Source assets for `halo-cook` (`a10`, `a30`, `bloodgulch`, `beavercreek`, `ui`, etc.) | `<HOME>/Desktop/halo-psp-plan/extracted-rev2/maps/` |
| **ChupathingyCE Blam! C Source** | Ground-truth 1:1 Halo CE C reference (`source/hs/`, `source/ai/`, `source/units/`, `source/shaders/`) | `<HOME>/Desktop/test-work/sierra-tools/cache/engine-chupa-d98982b8e92c1bf2c96cf9953b9b890b2a421616/source/` |

### Automated Gameplay & Halo CE Parity Test Harness (`tools/harness.py`)
- Run `python3 tools/dev.py harness <a10|a30|bloodgulch|beavercreek> [--scenario full|move|combat] [--duration 8] [--splice 2.0]` (or `python3 tools/harness.py ...`).
- Generates a scripted binary `harness.inp` (movement, aiming, jumping, crouching, firing, reloading, weapon swap, scope zoom, grenade, melee), runs PPSSPP with `record_video.flag` + `debug_log.flag`, encodes `gameplay.mp4` via `ffmpeg`, splices PNG frames every 2 seconds (`splice_NN.png` + `contact_sheet.png`), and runs an automated Halo CE parity scorecard against `debug_metrics.csv`.
- **In-Game Debug Metrics & Logging:** Toggle `DEBUG METRICS: < YES / NO >` in Pause Menu or Controls & Settings (persisted in `controls.bin` byte 11) to show the live top-of-screen metrics bar (`FPS`, `CPU/GE ms`, `TRIS`, `NEAR`, `MEM`, `POS/VZ/GND`, `WEAPON/AMMO/CHG`) and log buffered telemetry to `ms0:/PSP/GAME/HALO/debug_metrics.csv` on both PSP and PPSSPP.
- **Stored & User-Recorded Replays (`tools/replays/*.inp`):**
  - Default test inputs are persisted in `tools/replays/{bloodgulch,beavercreek,a10,a30}_full.inp` and automatically reused on every run.
  - While `DEBUG METRICS: YES` (or `record_input.flag`) is active during live gameplay, `halo-psp` automatically records every live gameplay `InputTick` to `ms0:/PSP/GAME/HALO/recorded_input.inp` (reset cleanly on mission start).
  - Record a custom user session directly: `python3 tools/harness.py record <map> --name <my_run>` (or save the latest run with `python3 tools/harness.py save-replay <my_run>`).
  - Replay exact recorded user movements 1:1: `python3 tools/harness.py <map> --replay tools/replays/<my_run>.inp` (or `python3 tools/dev.py harness <map> --replay <my_run>`).

### Visual Stability & Zero-Flicker Mandate (Objects, Skybox, Terrain, Characters, Levels)
- **Minimal flickering and phasing in/out is a hard quality bar** across all rendered layers:
  - **Terrain & Levels:** Conforming symmetric `4.5 wu` edge subdivision (no T-junction dots), CPU near-plane triangle clipping (`crates/halo-psp/src/near_clip.rs`) on near BSP clusters & ground tiles (no flashing floor wedges or close see-through walls), adaptive wall-safe `near_plane` (`0.48–0.52 wu` outdoors -> `0.20 wu` near walls) + tight per-map `far_plane` + `far_list` depth bias (no distant cliff Z-fighting).
  - **Skybox:** CPU near-plane clipped `draw_sky_prop` so clouds/ring never drop on turning frames; integer UV wrap shift; clean clear-sky fallback.
  - **Objects & Props:** Generous front-to-back triangle budgets (`near_tile_tris = 6,500`, `bsp_tri_budget = 13,500`) so bases, trees, rocks, and vehicles stay solid without popping in/out.
  - **Characters:** Single-pass hardware CLUT team colors (no tri-budget color flicker), `180 wu` MP draw distance, skinned death poses, strict `anim_type == 0` filtering, and no MP checkpoint reverts.
  - **Multi-Frame Verification:** Validate across motion via `python3 tools/dev.py harness <map>` (`gameplay.mp4` + 2s `ffmpeg` splices + `debug_metrics.csv`).
- **4-Pillar Quality Audit (`tools/harness.py`):** Every harness run automatically grades:
  1. **Visual Brokenness:** blank/black frames, floor-hole sky-bleed wedges, isolated terrain seam pinhole dots, checkerboard sky.
  2. **Stuttering:** avg FPS (`>= 26`), low-FPS drop ratio (`<= 3%`), max consecutive drop streak (`<= 2`), p95 CPU frame time (`<= 28 ms`).
  3. **Glitches:** 1-frame A→B→A visual flicker/flash detector, same-yaw chunk-popping collapse detector, zero NaNs, zero HUD desync, valid `near_plane`, triangle budget.
  4. **Character Behavior:** active NPCs/bots present, AI movement speed (`ai_avg_speed >= 0.25 wu/s`), AI combat engagement (`ai_combat_cnt` / projectiles), player movement/aim/jump/weapon/respawn health.

## 5-Pillar Quality & Retail Halo CE Parity Audit (Updated)
- **5th Pillar (`HALO CE PARITY`)** added to `tools/harness.py` backed by `tools/build_ce_ref.py` (`tools/halo_ce_ref/{a10,a30}/ref_signature.json`), spliced directly from retail Xbox Halo CE gameplay recordings (`~/Desktop/haloce-gameplay/level-pillar-of-autumn.mp4` and `level-halo.mp4`):
  - Computes 12-bin RGB palette cosine similarity, mean luminance/exposure delta, outdoor sky/ground composition ratio, cinematic letterbox ratio, and a composite Halo CE visual parity percentage, plus auto-generates side-by-side `parity_vs_ce.png` (PSP left vs Retail Halo CE right).
  - Run campaign cutscene + gameplay parity audits via `python3 tools/harness.py a30 --scenario cutscene --duration 68 --splice 4.0`.
- **Zero-Flicker / Zero-Popping / Mipmap Visual Stability Upgrades:**
  - **Padded 5-plane Sutherland–Hodgman frustum clipper (`near_clip.rs`):** Clips close chunks (`< near_plane + 1.2 wu`) against Near + slightly padded Left/Right/Bottom/Top planes in local normalized space (zero 1px border slivers, zero PSP GE `0..4096` guard-band triangle drops).
  - **Frustum-corner adaptive `near_plane` probes (`main.rs`):** Casts 5 forward-frustum rays (bottom-center + 4 corners) projected onto `fwd` alongside cardinal probes so hillsides, downward pitch, and overhangs are never sliced by `near_plane` (`floor_holes` dropped `6 -> 0` across all 370 frames of `user_bloodgulch.inp`!).
  - **Hardware Trilinear Prop Mipmaps (`prop_renderer.rs`):** Zero-EBOOT-overhead `.bss` LRU cache (`48 x 10 KB` slots, `sceKernelDcacheWritebackRange`) generating 2x2 box-filtered `Level1`/`Level2` mipmaps with 1.25x alpha-coverage preservation for `Psm4444` foliage, eliminating shimmering trees/bushes.
  - **Stable Object Budget & Hysteresis (`main.rs`, `prop_renderer.rs`):** Guaranteed outdoor prop triangle floor (`6,500`), raised outdoor BSP budget (`18,500`), extended outdoor prop cutoffs (`215 / 145 wu`), and previous-frame sticky prop bitset (`PREV_PROP_DRAWN`, `0.78x` sort preference / `1.12x` cutoff hysteresis).
  - **Shoreline & Twilight Skybox Parity (`halo-cook`):** Unified `water_edge_limit = 4.5` (zero shoreline T-junctions) and synthesized Halo CE starry twilight `sky dusk` + misty `horizon land` shaders for `a30` (`95.2%` Halo CE parity index, `cos = 0.992`).
- **Next `a30` Parity Targets (from `parity_vs_ce.png`):**
  1. Tint `a30` river water surface dark translucent twilight instead of bright sky-blue.
  2. Add orange-red engine fire/smoke trail to crashing Bumblebee pod (`t=10s`), refine post-crash player spawn strictly inside the enclosed cabin, and extend `a30` combat test across the stone bridge into the Covenant Spirit dropship (`c_dropship`) + `first_wave` firefight.
