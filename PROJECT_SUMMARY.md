# Halo: Combat Evolved — Native PSP Port (`halo-psp-port`) Project Summary

> **Status Snapshot** (Commit `f809190` · 61 commits · Dec 4 – Dec 12, 2026)  
> Native `#![no_std]` Rust re-implementation of **Halo: Combat Evolved** for the **Sony PlayStation Portable (PSP-3000, `MEMSIZE=1` 64 MB mode)**, cooking retail Xbox v5 `.map` tags directly into zero-allocation PSP packs and targeting **1:1 Halo CE gameplay, cutscene, AI, audio, and visual parity** at a locked **30 FPS**.

---

## 1. Executive Metrics

| Metric | Current Value |
|---|---|
| **Codebase Size** | **51,610 lines** (`50,024` Rust · `1,550` Python · `36` Shell) across **9 Cargo workspace members** + automation tooling |
| **Git History** | **61 commits** on `main` (`b185f3d` → `f809190`) |
| **PSP Binary (`EBOOT.PBP`)** | **`1,368 KB`** (`MEMSIZE=1` enabled, `debug = 0`, `strip = "debuginfo"`, MIPS Allegrex `mipsel-sony-psp`) |
| **Host Unit Tests** | **90 / 90 PASS** (`halo-sim` 46 · `pack-format` 14 · `halo-cook` 11 · `halo-prof` 5 · `halo-menu` 4 · `perf-report` 4 · `psp-math` 4 · `halo-tags` 2) |
| **Playable Content** | **3 Campaign Missions** (`a10` Pillar of Autumn, `a30` Halo, `b30` The Silent Cartographer) + **2 Multiplayer Maps** (`bloodgulch`, `beavercreek`) + authentic `ui.map` Main Menu |
| **Cooked Asset Footprint** | **153 MB** total on Memory Stick (`a10` 75 MB · `a30` 32 MB · `b30` 28 MB · `bloodgulch` 6.4 MB · `beavercreek` 5.1 MB · `ui` 6.4 MB) |
| **Runtime Memory Profile** | **`status=NOMINAL`** — `19,134 KB / 20,480 KB` Mission Arena (`19,389 KB` with video capture), `~12.5–17.6 MB` kernel free, `436–640 KB` VRAM free, `0 B` reload drift |
| **Frame Rate & Visual Stability** | **30.00 FPS locked**, `0` object pops, `0` LOD flickers, `0` skipped visible props/chunks, `0` HUD mismatches, MIPS stack frames all `≤ 12.2 KB` |

---

## 2. Workspace Architecture

All runtime crates (`pack-format`, `psp-math`, `halo-prof`, `halo-sim`, `halo-menu`, `halo-psp`) are `#![no_std]` with **zero dynamic heap allocation during gameplay** (everything lives in fixed, 16-byte-aligned arenas reserved once at boot).

| Crate / Directory | LOC | Role & Key Modules |
|---|---:|---|
| `crates/halo-sim` | 15,794 | Deterministic 30 Hz game simulation: physics & 32×32 spatial collision (`collision.rs`), weapons/grenades/melee/HUD state (`lib.rs`, `fp_weapon.rs`), Halo CE-parity AI (`ai.rs`), vehicles (`vehicle.rs`), compiled retail HaloScript VM (`hs_vm.rs`, `script.rs`), input/presets (`controls.rs`), checkpoints (`checkpoint.rs`), audio event bridge (`audio.rs`). |
| `crates/halo-psp` | 13,302 | Native PSP executable (`EBOOT.PBP`): GE/GU 30 FPS renderer (`main.rs`), CPU near-plane + guard-band triangle clipper (`near_clip.rs`), persistent multi-LOD tracker (`persist.rs`), world props & skinned biped renderers (`prop_renderer.rs`, `models.rs`), FP weapon renderer (`fp_renderer.rs`), Bungie single-atlas HUD & Scoreboard (`hud.rs`, `hud_assets.rs`, `font.rs`), `ui.map` 3D Ringworld Menu (`menu_ui.rs`, `ui_assets.rs`), 16-voice ADPCM mixer & MS streamer (`audio.rs`), async dual-slot BSP streamer (`stream.rs`), fixed boot memory map (`memory.rs`), runtime profiler overlay (`overlay.rs`). |
| `crates/halo-cook` | 8,465 | Offline PC/Mac asset compiler converting retail Xbox v5 `.map` files into swizzled PSP packs: BSP + PVS + lightmaps + conforming edge subdivision (`lib.rs`, `far_terrain.rs`), prop/scenery/skybox multi-LOD + foliage billboards (`prop_pack.rs`, `lod_simplify.rs`), rigged character/vehicle packs (`shared_pack.rs`), FP weapons & sparse quantized animations (`fp_pack.rs`), HaloScript bytecode & recordings (`script_pack.rs`), Bungie UI & HUD atlases (`ui_pack.rs`, `hud_pack.rs`), CLUT4/CLUT8/DXT1 texture quantization & swizzling (`texture.rs`), Xbox IMA ADPCM sound banks & streams (`audio.rs`). |
| `crates/halo-tags` | 5,980 | Zero-dependency retail Xbox Halo CE v5 `.map` parser: `scnr`, `sbsp` (clusters, PVS, portals, lightmaps, collision, pathfinding), `mode`/`mod2` geometry & variants, `antr` compressed bone animations (`anim.rs`), `bitm` & `font` (`bitmap.rs`, `font.rs`), `snd!` (`audio.rs`), `scnr` HaloScript syntax tree & recorded animations (`script.rs`), encounters/command lists/netgame pickups (`ai.rs`, `gameplay.rs`). |
| `crates/pack-format` | 4,304 | Shared `#![no_std]` binary pack schemas (`.hpak`, `.hbnk`, `.hstr`), campaign/MP registry & match settings (`campaign.rs`), Xbox IMA ADPCM decoder (`adpcm.rs`), prop/FP/HUD/UI/script pack headers. |
| `crates/halo-menu` | 843 | Platform-independent menu state machine (`Main`, `Campaign`, `Difficulty`, `Multiplayer`, `MultiplayerSetup`, `Pause`, `Controls`, `Debug`, `Scoreboard`). |
| `crates/psp-math` | 482 | VFPU-accelerated `Vec3`, `Mat4`, quaternions, frustum planes, and fixed-point helpers. |
| `crates/halo-prof` | 401 | Fixed-capacity bump `Arena`, frame-time histograms, VRAM/RAM telemetry, and CSV/report serializers. |
| `tools/perf-report` | 453 | Host analyzer verifying frame-time budgets, missed frames, and memory reports from PPSSPP/PSP logs. |
| `tools/` | 1,586 | Deterministic developer CLI (`dev.py`), 5-pillar Halo CE parity harness (`harness.py`), retail video frame slicer (`build_ce_ref.py`), `PARAM.SFO` `MEMSIZE=1` patcher (`patch-sfo-memsize.py`), EBOOT build wrapper (`build-eboot.sh`), and 10 stored `.inp` input replays (`tools/replays/`). |

---

## 3. PSP-3000 Memory, VRAM & Pack Architecture

### Fixed Zero-Heap Boot Memory Map (`crates/halo-psp/src/memory.rs`)
Designed specifically to leave **≥ 10 MB of free kernel/user RAM** on real PSP-3000 hardware running ARK-4 CFW (`MEMSIZE=1` = 64 MB total, ~52 MB user partition), with automatic graceful fallbacks:

| Tier | Total Reserved | Mission Arena | BSP Slot A | BSP Slot B | Display Lists | Target |
|---|---:|---:|---:|---:|---:|---|
| **Primary (PSP-3000)** | **36.0 MB** | 20.0 MB | 7.0 MB | 7.0 MB | 2.0 MB | PSP-3000 (`MEMSIZE=1`) — fits largest BSP (`a10/bsp5` 6.4 MB, `b30/bsp0` 6.25 MB) + full mission arena (`19.1 MB`) |
| **Plugin-Heavy Fallback** | **33.5 MB** | 20.0 MB | 6.5 MB | 6.5 MB | 1.5 MB | PSP-3000 with heavy CFW plugins fragmenting RAM |
| **PSP-1000 Fallback** | **19.0 MB** | 10.0 MB | 6.5 MB | 1.5 MB | 1.0 MB | 32 MB PSP-1000 (without `MEMSIZE=1`) |

### 2 MB eDRAM (VRAM) Budget
- **Framebuffers + 16-bit Z-buffer:** `816 KB` (480×272 double-buffered RGB565/RGBA8888 + Z16)
- **BSP Surface Textures:** `364 KB` (swizzled CLUT8/CLUT4/DXT1)
- **Shared Character / Vehicle / Weapon / HUD Textures:** `432 KB`
- **Headroom:** `436–640 KB` free (no mid-frame cached-VRAM copies; prop textures stream safely from uncached RAM with hardware mipmaps)

### Cooked Pack Layout (`ms0:/PSP/GAME/HALO/packs/<map>/`)
- `bsp<N>.hpak` — Swizzled BSP geometry chunks, lightmap vertex baking, indoor PVS bitsets, far-terrain low-LOD meshes, 32×32 collision grids, and pathfinding sectors (`a10` has 9 BSPs `bsp0..bsp8`; `a30` & `b30` have 2 BSPs each; MP maps have 1 BSP).
- `props.hpak` — Data-driven `scnr` scenery, machines/doors, skybox meshes, equipment/netgame pickups, and multi-LOD simplified meshes + camera-facing foliage billboards.
- `shared.hpak` — Rigged bipeds (Master Chief, Marines, Crewmen, Cortana, Keyes, Johnson, Elites, Grunts, Jackals, Hunters) & vehicles (Warthog, Banshee, Ghost, Pelican, Spirit dropship, Bumblebee lifepod) with compressed `antr` animation clips.
- `scripts.hpak` & `script_audio.hpak` — Compiled retail HaloScript syntax trees, trigger volumes, camera points, recorded animations, and voice-line index + Xbox ADPCM clips.
- `sounds.hbnk` & `*.hstr` — Resident Xbox IMA ADPCM sound-effect bank (`~407–437 KB`) + streamable music/dialogue tracks.
- `ui/` — `ui.hpak` (3D Ringworld, Bungie fonts, logos), `hud.hpak` (single-atlas Bungie visor/reticles/radar), `fp_weapons.hpak` (Master Chief hands + MA5B AR, M6D Pistol, Plasma Pistol, Plasma Rifle, SRS99C-S2 AM Sniper Rifle + sparse quantized `antr` animations).

---

## 4. Chronological Milestones (61 Commits)

1. **Phases 0–3 — Toolchain, BSP Renderer & Character Bring-Up (`b185f3d` → `c341858`):**
   Pinned Rust nightly + `cargo-psp`, `MEMSIZE=1` patcher, VFPU math, Xbox v5 `.map` parser, 6-plane frustum culling, lightmap vertex baking, CLUT8 swizzled textures, 16×16→32×32 collision grid, texture-sorted batching, and 20-enemy combat stress gate.
2. **Phases 4–7 — AI, Streaming, Vehicles & Audio (`977f03d` → `dbdd4a7`):**
   Retail `scnr` encounters + `sbsp` pathfinding navmesh, 30 Hz tiered AI scheduler + 2D DDA LOS, dual-slot async BSP streamer (verified 58.7 MB/s live `a10a→a10b` switch with 0 missed frames), 4-wheel Warthog with LAAG chaingun & AI gunner, Banshee flight, Pelican/Spirit dropships, 3rd-person chase cam, 333 MHz clock, and 16-voice 3D Xbox IMA ADPCM audio mixer + Memory Stick streamer.
3. **Phase 9 & Phase 10A–10E — True 1:1 Retail UI, HUD, FP Weapons, Props & HaloScript VM (`4d91d2a` → `65ddccd`):**
   Authentic `ui.map` 3D Ringworld main menu + Gregorian chant theme, Bungie single-atlas bitmap HUD & center-locked radar, Master Chief FP hands + real Bungie `antr` animations + live 3D MA5B ammo counter (v2 sparse quantized channels saving `570 KB` RAM), 100% data-driven `scnr` props/sliding doors/health packs, hardware distance fog, and a real `#![no_std]` compiled HaloScript bytecode VM (`scripts.hpak`) driving letterboxed retail cutscenes and the Cryo Bay tutorial.
4. **Tiers 0–3 & Option A — High-Parity Blam! Engine (`d8b8ea2` → `8d2a27a`):**
   v4 recorded animations, retail skyboxes, 97.6% `a10` HaloScript opcode coverage, 124 OpenCE `command_lists`, 96-sector A* pathfinding, 63 compressed Bungie `antr` clips, `ai_conversations`, smooth 2-bone skinned bipeds with 11-limb decoding & jaw lip-sync, OpenCE combat/physics/checkpoints/camera shake, and full `mode` variants/markers.
5. **1:1 Parity Audits, Visual Stability & Multiplayer Bring-Up (`4ed4f6e` → `efc4539`):**
   Fixed all 8 `a10`/`a30` parity bugs (Keyes, Cortana, Johnson, hero Master Chief, Cryo booth techs, unarmed tutorial HUD, fall death, Bumblebee crash & Spirit dropship wave), added **Blood Gulch** and **Battle Creek** multiplayer bots, built `tools/dev.py` and `tools/harness.py` with reusable `.inp` replays, eliminated floor seam cracks (conforming edge subdivision), added CPU near-plane & guard-band triangle clipping (`near_clip.rs`) + adaptive wall-safe `near_plane`, single-pass CLUT team colors, Plasma Rifle ramp/overcharge, and tuned Normal AI to Halo CE parity.
6. **Strict Cutscene Parity & Silent Cartographer (`3392f25` → `f0bd7f3`):**
   Built the 5-pillar Halo CE parity harness comparing PSP captures against sliced retail Xbox gameplay footage (`a10`, `a30`, `b30`), fixed `a30` ground holes & crashing pod dive/fire/smoke, fixed `a10` 1:1 vertical FOV & shader blends, ported **`b30` (The Silent Cartographer)** and fixed all 9 cutscene/beach parity audit items (replaying Bungie recorded Pelican flight paths directly, troop bay seating, metallic hull lighting, animated surf/water, cinema bars & right-aligned chapter title, mipmaps — raising `b30` parity score to **86.2%**), and implemented **persistent zero-pop multi-LOD rendering (`persist.rs`)** with camera-facing foliage billboards and `b30` fog/PVS optimizations.
7. **Real PSP-3000 Hardware Hardening & Combat/Vehicles/MP Feature Push (`c57a718` → `f809190`):**
   Installed the `psp-developer` skill, solved the real PSP-3000 mission-load/difficulty-select crash (`FCR31` FPU trap clearing across all threads, 36 MB RAM map, ≤12.2 KB MIPS stacks, chunked I/O, zero mid-frame cached-VRAM copies, full GE blend/state resets, FD cleanup on audio reload, stripped `1,368 KB` `EBOOT.PBP`), fixed `a10` T-posing & indoor PVS (`-57%` Bridge tris), and shipped **SRS99C-S2 AM Sniper Rifle (`2X`/`10X` zoom)**, **Left D-Pad Melee + Back-Smack**, **Frag & sticky Plasma Grenades**, **golden-yellow Bot Shield Recharge Shimmer & balanced AI**, **persistent Red/Purple Ground Blood Stains**, **drivable Ghosts + 3P Warthog Master Chief seating + unstuck AI Warthog gunners**, and **Halo CE PC-style MP Match Setup & PSP Scoreboard**.

---

## 5. Completed Subsystems in Detail

### 5.1 Asset Extraction & Cooking Pipeline (`halo-tags` + `halo-cook`)
- Direct parsing of retail Xbox v5 `.map` files (`ui.map`, `a10.map`, `a30.map`, `b30.map`, `bloodgulch.map`, `beavercreek.map`) with zero runtime tag parsing overhead.
- **BSP Geometry Conditioning:** Conforming edge-only midpoint subdivision (eliminating T-junction floor pinholes), shared quantization, lightmap vertex baking, multi-cluster indoor PVS extraction, and far-terrain AABB low-LOD generation.
- **Multi-LOD Prop & Foliage Simplification (`lod_simplify.rs`):** Extracts native Halo CE screen-pixel LOD thresholds from `mode`/`mod2` tags, synthesizes 25%-triangle simplified LODs when only 1 level exists, and bakes camera-facing foliage billboards for distant trees/bushes.
- **Equipment & Weapon Pickups:** Extracts retail `scnr.netgame_equipment` spawns (29 Blood Gulch + 23 Battle Creek pickups including base-roof Snipers and ammo/health).
- **Textures & Compression:** Swizzled PSP CLUT8, CLUT4, DXT1, and mipmap chains (`≥ 32×32` floor ensuring hardware Level-2 stride `≥ 16 B`).

### 5.2 Rendering, Visual Stability & Zero-Pop Persistence (`halo-psp`)
- **CPU Near-Plane & Guard-Band Clipper (`near_clip.rs`):** Clips BSP and prop triangles crossing the near plane or PSP guard band before GE submission, capped at `480 KB/frame` of `sceGuGetMemory` to prevent display-list overflow.
- **Adaptive Depth Precision:** Wall-safe `near_plane` (`0.55` outdoors, adaptive near walls) preserving 16-bit Z-buffer precision against distant cliff z-fighting.
- **Zero-Pop Persistent Multi-LOD (`persist.rs`):** Every visible world object and map chunk inside the fog limit is always drawn (never skipped due to leftover triangle budgets). Exceeding the fixed prop triangle cap steps farthest objects down one LOD with `1.1×` hysteresis to prevent LOD flicker; map overruns substitute far-terrain meshes instead of holes.
- **Skinned Bipeds & Hero Polish (`models.rs`, `prop_renderer.rs`):** Smooth 2-bone skinning with `45,056` skinned verts/frame budget + farthest-first LOD pre-pass guaranteeing **0% T-posing** even in crowded `a10` Bridge/Cryo Bay scenes; audio-driven jaw lip-sync for talking characters (Keyes, Johnson, Cortana, Marines); single-pass 8-color hardware CLUT Spartan armor tinting; always-drawn pulsing golden-yellow Halo CE shield recharge shimmer & impact flares.
- **Persistent Ground Blood Stains & Scorch Marks:** 48-slot ring buffer rendering 6-lobe organic ground pools — **crimson red** for Spartans/Humans and **blueish-purple** for Covenant (Elites, Grunts, Jackals, Hunters) — plus explosive blast scorch decals.
- **Indoor PVS & Outdoor Fog:** Multi-cluster PVS cut `a10` Bridge triangle load by `57%`; hardware distance fog smoothly masks horizon cutoffs on `a30`, `b30`, and MP maps.

### 5.3 Gameplay Sandbox: Weapons, Melee, Grenades & Vehicles (`halo-sim`)
- **Weapons & Zoom:** MA5B Assault Rifle (with live 3D ammo counter), M6D Pistol (`2X` scope), Plasma Pistol (charge/overcharge bolt), Plasma Rifle (authentic fire-rate ramp + heat buildup), and **SRS99C-S2 AM Sniper Rifle** (retail Xbox FP model & SFX, headshot 1-shot kill, 4 tall cyan HUD rounds, **`SELECT` tap cycling `2X` 35° → `10X` 7.5° → `1X`** optical mil-dot scope).
- **Melee (`btn::LEFT` Default):** Instant Left D-Pad melee with auto-migration for legacy `controls.bin`, `2.25 wu` forward LOS cone, lunge magnetism, knockback, and 1-hit Back-Smack assassinations.
- **Frag & Sticky Plasma Grenades:** `L` tap throws, `L + D-Right` toggles Frag ↔ Plasma; physics bounce/roll settling, sticky Plasma attachment to bipeds and world surfaces with pulsing cyan glow, and full detonation credit (kills, scoreboard, blood stains, scorch marks, vehicle impulse).
- **Vehicles & Seating (`vehicle.rs`):**
  - **M12 Warthog:** 4-wheel suspension/driving, Driver / Passenger / LAAG Chaingun Gunner seats (`Hold D-Right` enter/exit, tap `D-Right` cycle seat), **visible 3rd-person Master Chief (`ModelId::Cyborg`) seated in every slot**, and Halo CE AI gunner behavior (auto-dismounting when driver exits or combat clears instead of getting stuck on the turret).
  - **Type-32 Ghost:** Hover cushion physics, strafe/banking, twin rapid plasma cannons, visible seated Master Chief, 2 Ghosts spawned at retail Blood Gulch bases.
  - **Type-26 Banshee:** 3D flight physics, fuel-rod & plasma fire, AI patrol behavior.
  - **Pelican (Echo 419 / Bravo 022) & Covenant Spirit Dropship:** Recorded flight-path replay, ramp unload, and engine/turret visuals.

### 5.4 Halo CE-Parity AI (`halo-sim/src/ai.rs`)
- Tiered 30 Hz AI scheduler supporting up to 16+ simultaneous active combatants (`<= 16` full-think budget/tick) across Marines, Elites, Grunts, Jackals, Hunters, and MP Spartan bots.
- 96-sector A* navmesh pathfinding + early-out 2D DDA line-of-sight checks + OpenCE `command_lists` & `ai_conversations`.
- Tactical behaviors: weapon-specific engagement ranges, lead target prediction, cover retreats below 36% shields, strafing/flanking, teammate spacing (no clumping or mindless forward tanking), reaction delay, melee lunges, grenade dodges, and Halo CE Normal difficulty damage/accuracy tuning.

### 5.5 Retail HaloScript VM & Campaign Missions (`hs_vm.rs`)
- Complete `#![no_std]` interpreter executing compiled retail Xbox `scnr` HaloScript syntax trees, global variables, sleeping threads, trigger volumes, `camera_set` / `camera_set_relative`, `object_create`, `recording_play` (direct Bungie flight/actor path replay), `sound_impulse_start`, `ai_place` / `ai_allegiance`, `fade_in` / `fade_out`, and `START`/Confirm cutscene skipping.
- **Campaign Missions:**
  - **`a10` (The Pillar of Autumn):** Full 9-BSP streaming ship interior, retail outer-space & Cryo Bay/Bridge cutscenes, unarmed Cryo Bay look/shield tutorial with booth technicians, Cortana/Keyes/Johnson voice + jaw sync, fall death animations, Covenant boarding encounters.
  - **`a30` (Halo):** 2-BSP ringworld valley + subterranean tunnel, crashing Bumblebee lifepod dive with volumetric fire/smoke trail, watertight post-crash cabin spawn, twilight skybox, Covenant Spirit dropship arrival & first-wave firefight, Warthog & Banshee sandbox.
  - **`b30` (The Silent Cartographer):** 2-BSP island exterior & interior facility, retail dual-Pelican (Echo 419 & Bravo 022) beach assault cutscene at **86.2% parity** (direct Bungie flight recording replay, clear ramp sightlines, metallic hull shading, animated water/surf, right-aligned chapter title), beach Covenant battle, Warthog drop, fog/PVS optimization for smooth 30 FPS.

### 5.6 Multiplayer Setup, Bots & Scoreboard
- **Maps:** **Blood Gulch** (`bloodgulch`) and **Battle Creek** (`beavercreek`), populated with retail `scnr.netgame_equipment` weapon/ammo/health pickups and base Warthogs + Ghosts (Blood Gulch).
- **Halo CE PC-Style Match Setup (`MenuScreen::MultiplayerSetup`):** Configure Mode (`Team Slayer` / `Slayer (FFA)`), Score Limit (`15 / 25 / 50`), Bot Skill, independent Team 1 & Team 2 bot counts (`0..8`), player team, and **8 hardware-CLUT Spartan armor colors**.
- **PSP Scoreboard / Leaderboard:** Live **Hold `SELECT`** overlay (works cleanly without toggling flashlight in MP), **Pause Menu → `SCOREBOARD`**, and non-overlapping bottom-center score ticker (`y=253..267`).

### 5.7 Audio Engine (`crates/halo-psp/src/audio.rs`)
- **16-Voice 3D Mixer:** Software Q15 Xbox IMA ADPCM decoder + 3D spatial panning/attenuation running on a dedicated PSP audio thread.
- **Memory Stick Streamer:** Dual-buffered `64 KB` async stream thread playing retail Gregorian chant menu music, mission scores, and HaloScript cutscene/combat voice lines directly from `script_audio.hpak` and `.hstr` files (`472 KB / 5,120 KB` audio RAM budget).

### 5.8 Real PSP-3000 Hardware Hardening (`psp-developer` Invariants)
Resolved the silent firmware crash that froze/powered off real PSP-3000 hardware right after difficulty selection while PPSSPP masked it:
1. **MIPS FPU Trap Clearing:** `clear_fpu_traps()` sets `FCR31 = 0x01000000` (Flush-To-Zero, clearing real firmware's default `0x00000E00` Invalid/Div0/Overflow traps) at entry of `psp_main_inner`, `audio_mixer_thread`, `audio_stream_thread`, and `loader_thread_entry`.
2. **VRAM & D-Cache Coherency:** Removed mid-frame cached-VRAM texture copies (`PROP_VRAM_CACHE`), enforced `w >= 32 && h >= 32` mipmap floor (`-1.8` AUTO LOD bias), and added `sceKernelDcacheWritebackAll()` after mission/BSP loads.
3. **GE State Hygiene:** Full neutral GE state reset at start of every frame plus neutral `sceGuBlendFunc` restore after every `BlendFactor::Fix` pass; `480 KB/frame` `sceGuGetMemory` cap.
4. **Thread Quiesce, Handle & Stack Discipline:** Safe `AUDIO_PAUSED` / `MIXER_IN_MIX` / `STREAM_IN_IO` reload handshake closing old `ms0:` stream FDs (staying well inside real PSP's ~9-handle limit), reusing `audio_bank_ptr` (`-434 KB` RAM), compiled MIPS stack audit confirming all frames `≤ 12.2 KB`, `scePowerTick(PowerTick::All)` each frame, and stripped `1,368 KB` `EBOOT.PBP`.
5. **Hardware Diagnostics:** Milestone-only `ms0:/PSP/GAME/HALO/perf/boot_trace.txt` (zero gameplay I/O), `memory_report.txt`, and in-menu Debug HUD & fidelity metrics logger.

### 5.9 Tooling, Testing Harness & Agent Context
- **`tools/dev.py`:** Deterministic single-command workflow (`temp`, `test`, `cook`, `build`, `capture`, `inspect`, `clean-ppsspp`, `sync-psp`, `verify`) enforcing thermal limits (`CARGO_BUILD_JOBS=1`, pause if `soc_avg ≥ 56°C`) and saving tokens across iterations.
- **`tools/harness.py`:** Automated 5-pillar Halo CE parity & visual stability harness playing deterministic `.inp` replays (`tools/replays/`, including a 74s user-recorded Blood Gulch baseline), splicing video via `ffmpeg`, and checking: (1) FPS & frame pacing, (2) 0 object pops / 0 LOD flickers, (3) floor/sky bleed & blank-frame visual glitches, (4) HUD & gameplay state telemetry, and (5) color/structural parity against retail Xbox footage (`tools/halo_ce_ref/{a10,a30,b30}/`).
- **Persistent Project Context & Skills:**
  - `AGENTS.md` — Always-on parity, thermal, visual stability, and real PSP-3000 rules.
  - `PROJECT_CONTEXT.md` — Deep architectural notes, findings, difficulties, and proven solutions.
  - `MISSION_PORTING_PLAN.md` — Repeatable 7-phase + 4-gate blueprint for porting any Halo CE mission to full parity.
  - `.agents/skills/` — Bundled `halo-ce-parity`, `game-porting`, and `psp-developer` skills (synced in-repo for every agent).


### 5.10 Weapon Ballistics, Range Parity & First-Person Combat Polish
- **Retail Weapon Range, RRR, Falloff & Spread Calibration (`crates/halo-sim/src/lib.rs`):** Calibrated all 7 weapons (`AR 22 wu / 7.5 wu RRR / 7.5–22 wu falloff / 2.4°–7.5° bloom`, `Pistol 26 wu / 10–20 wu RRR / 16–26 wu falloff`, `Plasma Rifle & Pistol 50 wu`, `Needler 20 wu`, `Rocket 128 wu`, `Sniper 220 wu` with zero bullet bending & tight `0.15/0.10 wu` torso/helmet hitbox) and explosive blast cutoffs (`Frag 2.50 wu` with retail `0.52×` air gravity high-arc throw, `Plasma 2.00 wu`, `Rocket 4.20 wu / 1.45 wu core / 340 dmg`) directly to retail Xbox `bloodgulch.map` `.weap`/`.proj`/`.jpt!` tags and OpenCE (`aim_assist.c`, `hud_weapon.c:779`), with full BSP + rock/tree cover blocking and automated unit-test locks.
- **Authentic Weapon Feedback (`crates/halo-sim/src/lib.rs`, `crates/halo-psp/src/{hud.rs,fp_renderer.rs}`, `crates/halo-cook/src/fp_pack.rs`):**
  - **Shoot-to-Cancel Reload:** Firing during reload with `mag_ammo > 0` immediately cancels reload without consuming reserve ammo and fires with the remaining rounds.
  - **Plasma Rifle & Pistol Battery/Heat Parity:** Accurate `0–100%` battery readout on HUD plus dynamic cyan → amber → blazing pulsing crimson-red overheat tint on both HUD and 3D weapon coils/hull, plus physically flaring Plasma Rifle wing/rod vents (`FpNode.role 20..23`) and emerald-green Plasma Pistol EMP overcharge glow.
  - **Needler 16-Crystal Spike Animation:** All 16 retail crystal bones (`needle01..needle16`, `FpNode.role 1..16`) visibly deplete as rounds fire, stay gone during reload, and staggered spring-pop back up at `u = 0.58..0.88`.
- **Balanced Normal MP Bots & Battle Creek Base Exit Routing (`crates/halo-sim/src/ai.rs`):** Tuned Normal MP bots for fair, engaging gunfights and added exact `beavercreek/bsp0.hpak` interior baffle clearance, doorway tunnel centerline steering, and single-file doorway yield so teammates flow smoothly out of both Red and Blue bases without jamming.

---

## 6. Playable Levels & Verification Matrix

| Map | Type | BSPs | Pack Size | Key Verified Capabilities | PPSSPP (`f809190`) | Real PSP-3000 |
|---|---|---:|---:|---|---|---|
| **`ui`** | Menu | — | 6.4 MB | 3D Ringworld, Bungie fonts, Gregorian Chant, Campaign/Difficulty, MP Setup | PASS | Pending `f809190` SD sync |
| **`a10`** | Campaign | 9 | 75 MB | Pillar of Autumn intro cutscene, Cryo Bay tutorial, Keyes/Cortana/Johnson, 0% T-pose, indoor PVS (`-57%` tris), live BSP streaming | PASS (`LOAD_DONE`, `FRAME_GE_OK`) | Pending `f809190` SD sync |
| **`a30`** | Campaign | 2 | 32 MB | Halo crashing Bumblebee pod + fire/smoke, twilight skybox, Spirit dropship + Covenant wave, Warthog & Banshee | PASS (`LOAD_DONE`, `FRAME_GE_OK`) | Pending `f809190` SD sync |
| **`b30`** | Campaign | 2 | 28 MB | Silent Cartographer dual-Pelican recorded-path cutscene (**86.2% CE parity**), beach assault, fog/PVS optimized | PASS (`LOAD_DONE`, `FRAME_GE_OK`) | Pending `f809190` SD sync |
| **`bloodgulch`** | Multiplayer | 1 | 6.4 MB | Team Slayer / FFA, custom bot counts & 8 CLUT colors, Sniper `2X`/`10X`, Melee, Frag/Plasma grenades, Warthog + Ghost, blood stains, Scoreboard | PASS (`30.0 FPS`, `0 pops`, `0 flickers`) | Pending `f809190` SD sync |
| **`beavercreek`** | Multiplayer | 1 | 5.1 MB | Battle Creek Team Slayer / FFA bots, 23 retail `netgame_equipment` pickups, blood stains, Scoreboard | PASS (`90/90` tests + cooked) | Pending `f809190` SD sync |

---

## 7. Next Steps & Remaining Roadmap

1. **Real PSP-3000 Hardware Verification of `f809190`:** Sync the staged `1,368 KB` `EBOOT.PBP` and 5 re-cooked pack files (`ui/fp_weapons.hpak`, `bloodgulch/{props.hpak,sounds.hbnk}`, `beavercreek/{props.hpak,sounds.hbnk}`) to `/Volumes/PSP/PSP/GAME/HALO/` and verify `a10`, `a30`, `b30`, `bloodgulch`, and `beavercreek` boot cleanly through difficulty select and gameplay on real hardware (inspecting `perf/boot_trace.txt` if anything unexpected occurs).
2. **PSP Ad-Hoc Wi-Fi Multiplayer:** Implement `sceNetAdhoc` / `sceNetAdhocMatching` lobby discovery and deterministic 30 Hz host-authoritative snapshot/input sync over PSP local Wi-Fi (supporting multi-PSP Slayer & Co-op).
3. **Remaining Campaign Missions (`a50` → `d40`):** Follow `MISSION_PORTING_PLAN.md` to cook, script-verify, and parity-audit Truth and Reconciliation (`a50`), Assault on the Control Room (`b40`), 343 Guilty Spark (`c10`), The Library (`c20`), Two Betrayals (`c40`), Keyes (`d20`), and The Maw (`d40`).
4. **Optional Media Engine Audio Offload (`docs/media-engine.md`):** Offload ADPCM mixing/decoding to the PSP Media Engine co-processor if future heavy missions need extra Allegrex CPU headroom.
