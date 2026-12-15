---
name: game-port-parity-oracle
description: >-
  Deep, generalized game-port parity verification and source-first porting framework combining
  host tick-by-tick lockstep diffing against a reference/decompiled engine (Option 1),
  source-first native rewriting (Option 2), same-camera-pose & retail-footage structural visual
  comparison (Option 3), zero-wall-clipping collision invariants, 10-pillar automated harness
  grading, and real target-hardware validation discipline (integrating SandstoneDev psp-developer
  and game-porting principles). Use whenever porting a game, auditing parity across story,
  missions, cutscenes, AI, collision, audio, or visuals, or building/upgrading parity test harnesses.
---

# Game Port Parity Oracle — Deep Verification & Source-First Porting Skill

> **CORE MANDATE:** Ship a **fast, native, target-tuned engine** while proving **true 1:1 parity**
> against authoritative ground truth across **story, scripts, missions, AI, physics/collision,
> audio, and visuals**. Never tune complex game logic "by eye" from gameplay video alone, and
> never bloat target hardware with unoptimized reference code.

---

## 1. The 4-Option Reference Oracle Architecture (Best First)

When a reference executable or decompiled source exists (e.g., OpenCE/ChupathingyCE for Halo CE,
or any PC/console decomp), run the reference engine **strictly on the development host (Mac/PC)**
as an out-of-tree verification oracle (e.g., `.oracle/`, gitignored) and keep the shipping engine
lean and native:

### Option 1 — Tick-by-Tick Lockstep State Diff (Host Oracle vs. Host Port Build)
Turn an open-ended bug hunt into an exact, ordered list of failing ticks:
1. **Instrument the reference engine (host-only):**
   - Add an env-gated hook at the end of the fixed simulation tick (e.g., `game_tick()`) emitting
     one JSONL line per tick to `ORACLE_TRACE`.
   - Support deterministic map override (`ORACLE_MAP`), shared PRNG seed override (`ORACLE_SEED`),
     deterministic recorded controller replay (`ORACLE_REPLAY`), tick limit (`ORACLE_TICKS`), and
     a fast headless fixed-timestep mode (`ORACLE_FAST=1`: disable rendering, step exact
     `dt = 1 / tick_hz` so thousands of ticks execute in ~1 second!).
   - Keep hooks completely inactive unless the env vars are set; never alter reference gameplay logic.
2. **Add identical JSONL trace output to the port's host build:**
   - Create a lightweight host CLI (`<game>-trace`) compiling the **exact same simulation crate/library**
     that ships on target hardware, driven by the **exact same replay file and PRNG seed**, emitting
     the **identical JSONL schema**.
3. **Run automated lockstep diffing (`oracle_diff.py`):**
   - Auto-detect startup tick alignment (`offset ∈ {-1, 0, +1}`, e.g., init pulse tick 0 vs tick 1).
   - Compare every tick across **BSP/zone**, **cinematic/letterbox/input lock**, **PRNG seed**,
     **player kinematics & vitals**, **camera pose & FOV**, **mission/script globals**,
     **named cutscene actors & AI actor counts**, and **hard physical invariants (`wall_crossings == 0`)**.
   - Report the **exact first diverging tick** per subsystem, paired with the authoritative
     reference source file and function name.
   - Adds **0 bytes and 0 CPU cycles** to the target hardware binary.

### Option 2 — Source-First Porting (Never Guess From Video)
Whenever Option 1 identifies tick `T` and subsystem `S`:
1. Open the matching decompiled/reference function (e.g., `hs_evaluate_sleep`, `scripted_camera_set`,
   `matrix4x3_rotation_from_angles`, `biped_update_physics`, `action_obey`).
2. Extract the exact mathematical law, state transition, edge case, or timing convention
   (e.g., `(sleep N)` waking at `now + N` instead of `now + N + 1`, `(sleep 0)` not yielding,
   Euler-to-basis matrix row/column order, per-sound remaining time tracking, exact LCG constants).
3. Rewrite the rule cleanly in the port's native language and target-friendly data layout
   (zero-alloc pools, 32-bit floats, pre-cooked offline packs).
4. Re-run `oracle_diff.py` immediately to prove the exact divergence vanished and verify zero
   regressions in downstream ticks.

### Option 3 — Same-Camera-Pose & Real-Gameplay Visual Parity
Visual parity CANNOT rely on global RGB histograms or mean brightness alone (global histograms
routinely score 80%+ even when heroes, vehicles, skyboxes, or horizon angles are completely wrong!).
1. **Same-Pose Oracle Captures:** Capture headless offscreen reference renders (`SCREENSHOT_DIR`,
   `SCREENSHOT_EVERY`) alongside the trace so camera `(pos, fwd, fov)` is known to 4 decimal places.
2. **Real Retail Footage Comparison:** Also capture real retail cutscene & gameplay reference frames
   (`ffmpeg` at 1–2 s intervals, matching cut boundaries) — especially vital when the decompiled
   reference is from an earlier dev/prototype build.
3. **5 Orthogonal Structural Visual Metrics (auto-cropped of black letterbox/pillarbox bars):**
   - **Multi-scale Structural SSIM** (grayscale luminance/contrast/structure — catches missing
     objects, broken skyboxes, wrong camera orientation).
   - **8×6 Spatial Grid NCC** (48 spatial tiles — catches spatial drift, wrong-side wingmen,
     off-center titles/HUD, shifted horizons).
   - **Sobel Structural Edge Overlap** (cosine similarity of gradient magnitudes — shading-tolerant
     across 16-bit/unlit target hardware while strictly checking geometry & silhouettes).
   - **3×2 Regional Color/Chroma Similarity** (catches wrong hull tints, wrong water color, washed-out fog).
   - **Vertical Horizon / Sky-Ground Profile Correlation** (row-mean luminance correlation — immediately
     exposes camera pitch and skybox errors).
4. **Always emit a 3-panel visual diff contact sheet (`[Reference | Port | 3× Amplified Diff]`)**
   so humans and vision agents can visually inspect every flagged frame pair.
5. **Calibrate tolerances to target hardware:** Allow expected 16-bit color quantization, lower
   shadow/bump fidelity, and reduced resolution, while remaining strict on geometry, framing,
   lighting mood, palette, and object presence.

### Option 4 — Selective Isolation of Cheap Reference Logic (Optional)
Profile first. If a non-hot-path subsystem (e.g., a mission script VM costing <2% of target tick
budget) has hundreds of subtle edge cases, wrapping or directly compiling that isolated subsystem
may be viable — **never** import slow reference collision, physics, AI pathing, skinning, or
rendering onto constrained handheld/console CPUs. Keep performance-critical simulation native.

---

## 2. Standardized Per-Tick Trace Schema & PRNG Lockstep Rules

Both the reference oracle and the port's host trace binary MUST emit identical JSONL rows:

```json
{
  "tick": 0,
  "rng_seed": 3735928559,
  "bsp": 0,
  "cin": 1,
  "lb": 1,
  "inp": 0,
  "wall_crossings": 0,
  "wall_blocks": 0,
  "cam": {"pos": [0.0, 0.0, 0.0], "fwd": [1.0, 0.0, 0.0], "fov": 70.0},
  "player": {"pos": [0.0, 0.0, 0.0], "vel": [0.0, 0.0, 0.0], "yaw": 0.0, "pitch": 0.0, "hp": 75.0, "sh": 75.0, "crouch": 0, "veh": 0},
  "globals": [0, 0, 9000],
  "bipeds": [{"slot": 1, "name": 237, "pos": [0.0, 0.0, 0.0], "vel": [0.0, 0.0, 0.0], "yaw": 0.0, "hp": 75.0, "sh": 0.0, "team": 2, "ai": -1}]
}
```

### Mandatory Determinism Rules
- **Port the exact original PRNG first:** Match the exact multiplier, increment, bit-shift, and
  float normalization (e.g., Blam! LCG: `seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); (seed >> 16) as u16`).
- **Separate global simulation RNG from local visual RNG:** Purely cosmetic effects (camera shake,
  idle weapon fidgets, particle jitter, attract mode) MUST draw from a dedicated `local_rng_state`
  so visual polish never desynchronizes gameplay randomness.
- **Normalize typed script globals:** Reference C engines often leave uninitialized upper bytes in
  32-bit slots (`0xFFFFFF00`/`0xFFFFFF01` for `bool`, `0xFFFF0000 | x` for `short`); normalize by
  type in the diff tool rather than mutating the reference runtime.
- **Store reusable deterministic input replays:** Save both scripted regression `.inp` files and
  real human-recorded gameplay `.inp` files in version control so every fix replays the exact
  same player motions without regenerating inputs.

---

## 3. Zero-Wall-Clipping & Spatial Collision Invariants (Non-Negotiable)

**Hard Law:** ZERO characters — player, friendly NPCs, enemy AI, scripted cutscene walkers, or
vehicle dismounts — may EVER walk through, tunnel through, or get pushed through solid level walls
or closed doors.

Enforce ALL FOUR layers simultaneously:
1. **Swept Segment Guard + Tangential Corner Slide (Player AND ALL NPCs):**
   - Never rely on 1-pass static capsule pushout (especially for NPCs/AI) — thin walls and 90°
     corners push characters straight out the far side.
   - Before static resolution, cast horizontal swept rays at **waist height** and **shin height**
     along `[prev_pos -> next_pos]` against static BSP walls (`|normal.z| < 0.55`).
   - On impact, clamp back with radius clearance, compute the tangential slide vector along the
     wall plane, and **re-sweep the tangential slide** so interior 90° corners cannot punch through.
   - Run `>= 2` capsule resolution passes for **every active biped** (never skip passes for NPCs),
     followed by a **post-step wall-crossing audit** that detects any residual horizontal wall
     crossing, reverts to the safe pre-step position, and increments `world.wall_crossings`.
2. **Door & Dynamic-Obstacle Pushout Guard:**
   - Whenever a closing door or moving platform pushes a biped out of its OBB, verify the push
     segment `[before -> after]` does NOT cross a static bulkhead wall; if blocked, cancel push
     along the wall normal.
3. **Cutscene & Recorded-Animation Wall Guard:**
   - Walking cutscene actors (`recording_play` / scripted bipeds) MUST check solid BSP walls before
     applying horizontal root-motion steps, not merely floor-snap `z`.
4. **Wall-Aware Navigation & Multi-Story Vertical Guards:**
   - Never let AI take a direct "close to goal" straight-line shortcut without checking
     `check_wall_segment(from, goal)` against static walls (stops NPCs walking face-first into
     bulkhead walls separating rooms).
   - Reject navmesh edges/nodes with unreachable vertical deltas (`|dz| > step_limit`) on stacked
     decks/balconies (prevents NPCs walking off upper catwalks or trying to climb ceilings).
5. **CI & Harness Enforcement:**
   - Export `wall_crossings` in per-frame runtime telemetry CSV and host JSONL traces.
   - Fail both `oracle_diff.py` and the live emulator harness if `wall_crossings > 0` on ANY tick!
   - Maintain a dedicated host regression test ramming both a player and an AI NPC at high speed
     directly into a thin 90° corner wall for 90+ ticks asserting `wall_crossings == 0`.

### 3.5 Weapon Range, Reticle Acquisition & Explosive Ballistics Parity
Never give close/mid-range firearms arbitrary infinite hitscan reach, cross-map red reticles,
or oversized explosion radii — extract and lock every ballistic limit to the original game's
weapon/projectile/damage tags and reference combat code:
1. **Per-Weapon Maximum Range (`range_wu` / projectile lifetime):** Every hitscan and projectile
   weapon (e.g., Assault Rifle vs. Sniper Rifle) MUST enforce its tag-authentic maximum reach,
   distance damage falloff window, and dynamic spray/bloom error cone.
2. **Red Reticle Range (RRR) vs. Aim-Assist Cutoff:** Compute reticle target acquisition directly
   from the original engine's formula (e.g., Halo CE `hud_weapon.c:779` `RRR = 0.5 * autoaim_range * zoom_mag`,
   magnetism tapering `1.0 -> 0.0` from `RRR` to `autoaim_range * zoom_mag` per `aim_assist.c:142-193`)
   and require solid world + prop cover line-of-sight before turning red or registering hits.
3. **Explosive Splash Radius & Falloff:** Match exact inner lethal radius, outer zero-damage cutoff,
   and linear/curve falloff directly from the original damage-effect tags (e.g., Halo CE Frag `2.50 wu`,
   Plasma `2.00 wu`, Rocket `3.0 wu`), never a flat floor past the cutoff.
4. **Reload, Battery & Visual Weapon State Parity:** Match native reload cancellation rules (e.g.,
   firing with remaining magazine rounds immediately cancels reload without consuming reserve),
   accurate battery/heat/overcharge visuals on both HUD and 3D weapon, and ammo-driven model
   elements (e.g., Needler crystal depletion & reload pop-up).
5. **Automated Unit-Test Lock:** Keep deterministic host unit tests asserting exact range cutoffs,
   RRR boundaries (inside vs. outside), damage falloff, blast cutoffs, solid-cover bullet blocking,
   and reload cancellation on every build.

---

## 4. The 10-Pillar Deep Parity & Target-Hardware Grading Matrix

Every test run and milestone audit must grade ALL 10 pillars — never declare victory from partial checks:

| # | Pillar | What Must Pass (Hard Gates) |
|---|---|---|
| **1** | **Visual Brokenness** | `0` unintended blank frames, `0` floor/wall/cliff holes, `0` seam pinhole lines, `0` checkerboard/missing skybox or texture corruption, `0` 1-frame A-B-A flickers. |
| **2** | **Frame Pacing & Target Hardware Perf** | Stable target FPS (e.g., `>= 26` avg / `30` locked on PSP), `<= 1` consecutive slow frame, CPU within budget, AND **real-hardware CPU-vs-GPU/GE bottleneck verdict** (never optimize from emulator timings!). |
| **3** | **Runtime & Hardware Glitches** | `0` NaNs/Infs, `0` out-of-world falls, `0` HUD desyncs, `0` object pops, `0` LOD flickers, valid near/far clip bounds, and clean target-hardware memory/cache/FPU/handle hygiene. |
| **4** | **Spatial & Collision Integrity** | **`wall_crossings == 0`** across player, all AI/NPCs, and cutscene actors; clean door blocking; accurate vehicle entry/exit & ground snapping; authentic fall damage & death animations. |
| **5** | **Character, AI & Combat Parity** | Authentic spawns/models (no placeholders), real AI perception/cover/flanking/grenades/retreat/difficulty tuning (not tanking blindly forward), **tag-calibrated weapon max range, Red Reticle Range (RRR), damage falloff, spread/bloom, and explosive blast radius** (never infinite range or cross-map RRR on close/mid weapons), weapon charge/zoom/melee/shoot-to-cancel reload/ammo visuals, hit/shield/blood feedback. |
| **6** | **Story, Mission & Script Parity** | Tick-accurate cutscene timing & camera cuts (`oracle_diff.py`), real lip-sync mouth aperture, tutorial prompts/button labels matching target controls, zone/BSP streaming switches, checkpoints, zero softlocks. |
| **7** | **Structural Visual Parity (Option 3)** | `visual_pose_compare.py` passes **SSIM**, **8×6 Spatial NCC**, **Sobel Edge Overlap**, **3×2 Regional Chroma**, and **Vertical Horizon Correlation** against OpenCE/reference GPU AND retail footage. |
| **8** | **Audio & Music Integrity** | `0` DMA/buffer underruns, bounded mixer cadence (e.g. `<= 55 ms` max gap), `0` infinite-looping one-shot foley, `0` rapid music restarts, authentic intro/loop/alt sections, clean stop on cutscene skip. |
| **9** | **LOD & Foliage Stability** | `0` LOD hysteresis oscillation flips, `0` aggressive near-camera downgrades or near-camera billboard swaps, calm indoor stability, persistent visible world objects up to fog limit. |
| **10** | **Real-Hardware / Console Gate** | Verified on physical target hardware (`psp-developer` / `game-porting`): clean boot & mission transitions, safe RAM headroom, persistent saves, zero FPU trap/D-cache/VRAM/file-handle crashes, native feel. |

---

## 5. Target-Hardware Discipline (Integrating `psp-developer` & `game-porting`)

> **Golden Rule (`psp-developer`):** *The emulator answers yes/no ("does it boot, render, and obey
> logic?"); the real device gives every number (milliseconds, megabytes, cache stalls, hardware crashes).*

When targeting constrained hardware (PSP-3000, Switch, mobile, retro consoles):
- **Never trust emulator speed or free RAM:** Emulators ignore CPU/GE bus contention, data-cache
  coherency, VRAM bank stalls, slow flash I/O, open file handle limits (~9 on real PSP), and
  hardware FPU exception masks (real PSP firmware boots with `FCR31=0x00000E00` which hard-crashes
  on float div-by-zero/NaN unless cleared + Flush-To-Zero `0x01000000` is set at thread entry!).
- **Measure CPU-bound vs. GPU/GE-bound on real hardware BEFORE optimizing:** Fix the proven wall
  first (e.g., on PSP: kill `double` soft-floats, batch draws to `32+` tris, sort by texture to cut
  `TFLUSH` stalls, swizzle T4/T8 textures with calibrated mipmap bias, keep vertex buffers in RAM
  in `s16/u8`, flush D-cache before DMA/GE reads, never write cached VRAM mid-frame, never flush
  logs synchronously per frame).
- **Offline asset cooking over runtime work:** Quantize geometry, swizzle textures, pre-compute
  mipmaps, bake collision grids, and pack contiguous archives on the host PC so target loading is
  fast, deterministic, and allocation-free.
- **Native UX & platform conventions:** Map controls thoughtfully for the device (and match every
  in-game tutorial/HUD prompt to the active preset), adapt UI legibility to screen resolution, and
  handle suspend/resume/reloads cleanly.

---

## 6. Known Pitfalls & Anti-Patterns to Avoid

1. **Prototype/Dev-Build Reference Caveat:** Decompiled engines often originate from pre-retail
   or devkit builds whose minor script/tuning quirks differ from retail. Whenever `oracle_diff.py`
   flags a behavior that looks suspicious, **cross-check against retail gameplay/cutscene video**
   before adopting a dev-build quirk.
2. **The False-Pass Histogram Trap:** Never accept a passing overall color-similarity score when
   visual inspection or structural metrics (SSIM / 8×6 NCC / Sobel Edge) disagree.
3. **Brittle Single-Frame Test Assertions:** Never assert an animated object's exact coordinate at
   one arbitrary hardcoded frame number `t == 4650` when the underlying invariant is continuous
   (e.g., "for every tick while recording `X` is active, altitude remains on the floor"). Single-tick
   checks falsely fail the moment you fix real timing drift!
4. **Silent Stubs & Fake Fallbacks:** Never replace a missing script opcode, model tag, or spawn
   with a silent no-op or hardcoded approximation. Log unknown opcodes/assets loudly and port the
   exact behavior from reference source + retail data.
5. **Unbounded Token/Time Waste:** Invest upfront in deterministic, single-command CLI tooling
   (`dev.py`, `oracle_diff.py`, `visual_pose_compare.py`, `harness.py`, stored `.inp` replays) so
   every iteration verifies in seconds without rewriting ad-hoc scripts.
6. **Clean-Room & License Hygiene:** Keep reference/decompiled engines isolated out-of-tree
   (`.oracle/`, gitignored) strictly as local verification tools. Do not copy reference source
   directly into shipping crates unless licensing explicitly permits it.

---

## 7. Repeatable Agent Parity Loop (Execute Every Iteration)

```text
1. Trace    -> Run `oracle_diff.py --map <M> --ticks <N> [--replay <R.inp>]`
               (runs Host Reference Oracle + Host Port Trace in lockstep)
2. Triage   -> Read the FIRST diverging tick per subsystem + check `wall_crossings == 0`
3. Research -> Open the mapped reference C/C++ source function AND retail map/tag data
               (if dev-build discrepancy suspected, cross-check retail reference video)
4. Port     -> Rewrite the exact rule cleanly in native target-friendly engine code
5. Verify   -> (a) Host unit & deep parity tests (0 warnings, 100% pass)
               (b) Re-run `oracle_diff.py` (confirm divergence closed & 0 regressions)
               (c) Rebuild target binary + run live emulator harness (10 pillars PASS)
               (d) Run `visual_pose_compare.py` against reference renders & retail frames
                   and inspect the 3-panel visual diff contact sheet
               (e) Validate timing, RAM, audio, and stability on physical target hardware
```
