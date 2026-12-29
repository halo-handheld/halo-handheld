# Halo Handheld — Firefight Map Porting & Parity Playbook

This document is the permanent engineering blueprint for building, slicing, cleaning up, and verifying **standalone Firefight arenas** in Halo Handheld (starting with `packs/ff_halo/` from `a30.map`, and reusable for future Covenant or Flood Firefight maps such as `c10` / 343 Guilty Spark or `b30` / Silent Cartographer).

Follow every section below strictly so every Firefight arena achieves **Halo 3: ODST / Halo: Reach parity**, **zero campaign bleed**, **rock-solid 30 FPS on real PSP-3000**, and **airtight boundaries**.

---

## 1. Standalone Sliced Arena Architecture (NEVER Reuse Full Campaign Packs!)

Never run Firefight directly on a full campaign pack (`packs/a30/`, `packs/c10/`). Always cook a dedicated standalone pack (`packs/ff_<name>/`) with its own `CAMPAIGN_MISSIONS` entry and mission ID:

- **Mission Registration (`crates/pack-format/src/campaign.rs`):**
  - Assign a dedicated mission ID (e.g., `FIREFIGHT_HALO_MISSION_ID = 17`, `code = "ff_halo"`).
  - Register it in `MpMatchConfig::is_firefight_mission(id)` and exclude it from `MpMatchConfig::is_campaign_mission(id)` and `MpMatchConfig::is_mp_mission(id)`.
  - Bump `CAMPAIGN_MISSION_COUNT` so `discover_installed_missions()` in `crates/halo-psp/src/main.rs` auto-detects `packs/ff_<name>/bsp0.hpak` in `installed_missions_mask` (`1u32 << id`).
- **Decoupled Visual vs. Collision Slicing (`crates/halo-cook/src/lib.rs` & `main.rs`):**
  - Always use **two independent XY bounding boxes** (`CookOptions::slice_xy` vs `CookOptions::col_slice_xy`):
    1. **Playable Containment Box (`FF_*_X_MIN..MAX`, `FF_*_Y_MIN..MAX`):** The exact enclosed arena where player + AI can walk.
    2. **Collision & Navmesh Slice (`col_slice_xy`):** Playable box `+ ~5–6 wu` margin (tight collision grid + compact navmesh for fast PSP pathfinding & sweeps).
    3. **Visual BSP Slice (`slice_xy`):** Playable box `+ ~28–40 wu` wide visual skirt! **Critical lesson:** If visual terrain is sliced too close to the barriers, players looking past the energy curtains see an ugly bright sky-gap slice cutoff. Widening visual-only terrain gives seamless rolling horizon hills while keeping collision/navmesh tiny.
    4. **Props Slice (`prop_pack.rs`):** Playable box `+ ~15–20 wu` margin for background trees/rocks outside the walls.
  - **Reference (`ff_halo` from `a30.map` BSP 0):**
    - Playable bounds: `x ∈ [-25.0, 35.0]`, `y ∈ [13.5, 66.5]`
    - Collision & Navmesh slice: `[-30.0..40.0] × [9.0..71.0]` (`col=6830`, `nav=648`)
    - Visual BSP slice: `[-66.0..64.0] × [-14.0..96.0]` (`tris=29572 -> 10198`, `2.28 MB`)
    - Props slice: `[-46.0..54.0] × [-2.0..84.0]` (`106` placements, `1.67 MB`)

---

## 2. Campaign Cleanup & Zero-Bleed Checklist

A Firefight arena must contain **ZERO campaign elements**. Verify every item below:

1. **Zero Friendly AI Soldiers / Marines:**
   - Authentic Xbox Halo 3: ODST and Halo: Reach Firefight is **pure player(s) vs. enemy waves** (no AI Marines stealing kills or breaking pacing).
   - Do **NOT** cook `characters\marine\marine` (or friendly allies) into `shared.hpak` (`cook_shared_pack` allowlist only: FP weapons, frag grenade, Spartan/Cyborg, enemy factions, and insertion Dropship!).
2. **Zero Campaign Scripts (`scripts.hpak`):**
   - Never cook `scripts.hpak` into `packs/ff_<name>/`.
   - In `halo-psp/src/main.rs`, `script_loader::clear_scripts()` and `world.hs_vm.loaded = false` MUST run on Firefight load, and `script_vm.step_campaign_timings` MUST be skipped.
3. **Zero Campaign Props & Named Script Objects (`prop_pack.rs`):**
   - Strip crashed pods / campaign set-pieces (e.g., Bumblebee escape pod, campaign vehicles, mission consoles).
   - Strip named HaloScript campaign props (`obj.name_index >= 0`), floating sky-level scripted objects (e.g., `z > 76.0` on `a30`), and emit **`0` `object_names`** when cooking Firefight props (`ff_slice.is_some()`).
4. **Zero Campaign Audio / Cortana Dialog / Campaign Music (`audio.rs` & `halo-sim/src/lib.rs`):**
   - Cook `sounds.hbnk` with **`streams = 0`** (no Cortana intro/combat VO streams or campaign ambient tracks) while loading Jeff Steitzer Firefight announcer & respawn cues from sibling `bloodgulch.map`.
   - Gate `DialogIntro`, `DialogCombat`, and `MusicLoop` behind `is_campaign_mission(mission_id)` and set `dialog_intro_played = true`, `dialog_combat_played = true` in Firefight init.
5. **Zero Campaign Checkpoints, Mission Advances, or Campaign HUD:**
   - In `halo-psp/src/main.rs`, gate ALL Save Checkpoint, Load Checkpoint, auto-checkpoint save, death-revert-to-checkpoint, and `advance_next_mission` blocks behind `is_campaign_mission(active_mission_id) && !world.firefight.active`.
   - In `halo-psp/src/hud.rs`, block campaign chapter/checkpoint banners when `world.firefight.active`.
   - In `halo-menu/src/lib.rs` & `menu_ui.rs`, show a clean **4-row `FIREFIGHT PAUSED`** menu (`RESUME FIREFIGHT`, `CONTROLS & SETTINGS`, `DEBUG METRICS`, `END FIREFIGHT`) with zero Save/Load Checkpoint rows.
   - When returning to `MainMenu` (via Pause `END FIREFIGHT` or Game Over `[O]`), always clear `world.firefight.active = false`.
   - On Game Over `[X] PLAY AGAIN`, always relaunch `FIREFIGHT_HALO_MISSION_ID` (never the source campaign mission ID!).
   - On Main Menu availability checks (`menu_ui.rs`), ALWAYS check `1 << FIREFIGHT_<MAP>_MISSION_ID`, never the source campaign bit!

---

## 3. Map Boundaries & Real PSP-3000 Hardware Barrier Rules

Never rely on "assumed cliffs" without probing actual collision geometry!

1. **Probe Every Meter of All 4 Perimeter Edges:**
   - Before placing visual barriers, probe the cooked `bsp0.hpak` collision height along ALL 4 edges (`X_MIN`, `X_MAX`, `Y_MIN`, `Y_MAX`) in 2–4 wu steps. Any walkable floor gap (`z < cliff_height`) MUST have a visible containment barrier — **zero invisible walls!**
2. **Hard Physical Clamping (`enforce_firefight_bounds`):**
   - Apply an **inner capsule clearance (`PAD = 0.45 wu`)** inside the visual barrier coordinates (`x ∈ [X_MIN+0.45, X_MAX-0.45]`, `y ∈ [Y_MIN+0.45, Y_MAX-0.45]`) so player cameras and biped meshes can NEVER poke through the translucent energy walls.
   - Zero outward velocity when touching a wall, trigger `boundary_warn_ticks = 45` (`"CONTAINMENT BARRIER - RETURN TO FORT"`), and include a **Z safety guard** (floor rescue to fort spawn if below valley floor; ceiling clamp if trying to climb over cliffs).
3. **Real PSP-3000 GE Hardware Guard-Band Subdivision (`draw_firefight_barriers_3d`):**
   - **CRITICAL PSP HARDWARE RULE:** Never draw a long barrier wall (20–55 wu) as a single 2-triangle quad! When a player walks within 1–2 wu of a long unsubdivided quad, its endpoints project outside the PSP GE's 4096×4096 screen guard-band and the entire wall disappears right in front of the player!
   - Always subdivide each barrier wall horizontally into **`~4–5 wu` segments** (`SEGS_PER_WALL`), render from `sceGuGetMemory`, and strictly restore GU state afterward (`sceGuDepthMask(0)`, `Disable(Blend)`, `Enable(CullFace)`, `Enable(Texture2D)`, `Enable(Fog)` — `real-hw-gotchas.md §1c`).

---

## 4. Authentic Halo Firefight Enemy Spawning (Location & Build-Up)

Mirror Halo 3: ODST and Halo: Reach Firefight **both in where enemies arrive and how waves escalate**:

### A. Insertion Locations (Dropship LZs + Flank Corridors)
1. **Probe 3+ Flat Open Valley Landing Zones (`DROPSHIP_LZS`):**
   - Verify every candidate LZ over a `5×5 wu` grid against `bsp0.hpak` collision (`9/9` solid walkable hits, flat Z spread `< 1.0 wu`, clear sky approach/departure vectors).
   - For Flood Firefight maps without dropships (e.g., `c10` / 343 Guilty Spark), replace Spirit Dropships with **cohesive perimeter ambush corridors / fog-line spawn pockets** rotated away from the player (`>= 14 wu` + out of immediate spawn-in-front-of-face sightline).
2. **True Dropship Troop-Bay Deployment (NOT Decorative Flyovers!):**
   - Enemies MUST **never** pop into existence while the Spirit is still flying inbound (`phase == 1`).
   - Spirit flies in from over the canyon rim (`~2.4s`, `phase == 1`) → slows to a low ~5 m hover over the flat LZ (`phase == 2`) → deploys a cohesive **4–6 enemy Covenant fireteam (lance)** from twin troop-bay offsets (`DROPSHIP_BAY_OFFSETS`) at a crisp `6-tick` (`0.2s`) drop rhythm → holds 0.8s → banks out over the opposite ridge (`phase == 3`).
   - **Zero Accidental Fall Damage on Drop:** Spawn dropped troopers at **`floor_z + 1.65 wu`** with initial **`vel[2] = -1.6 wu/s`** (`on_ground = false`). Under Halo CE gravity, they land at `~-6.1 wu/s` — well below the `-7.2 wu/s` fall-damage threshold (`crates/halo-sim/src/lib.rs:4923`), guaranteeing 100% full health & shields on touchdown!
3. **Cohesive Fireteams & LZ Rotation:**
   - Every consecutive Dropship inside a wave and across waves MUST rotate to a **different LZ** (`lz_idx != last_lz_idx`, preferring LZs far from the player) so you flank-defend the holdout position.
   - Dropping an Elite alongside Grunts in the same lance ensures retail Halo CE species psychology works naturally (killing the Elite triggers Grunt `ANIM_CLIP_FLEE` panic!).

### B. Wave / Round / Set Build-Up & Pacing
- **Structure:** `Sets` (endless) → **`3 Rounds / Set`** → **`5 Waves / Round`** → **45s End-of-Set Bonus Round** → Next Set.
- **PSP-3000 Concurrency Cap:** `FF_MAX_CONCURRENT_ENEMIES = 10` (keeps frame times locked at 30 FPS; dead corpses reclaimed after `7s` = `210` ticks).
- **Staged Drops Within Each Wave (`wave_drop_stage = 0, 1, 2+`):**
  - Wave opens with **Drop 1 (Vanguard)**.
  - Once Drop 1 finishes deploying and player thins hostiles to `alive <= 3` (Waves 1–2) or `alive <= 4` (Waves 3–5), call in **Reinforcement Spirit** (`REINFORCEMENTS ARRIVED`) to a *new* LZ!
  - **Escalation Curve across the 5 Waves:**
    - **Wave 1 (Scout Vanguard — 1 Drop, 6 enemies base):** Grunts + Jackal scouts (Elite Minor joins on Round 2+).
    - **Wave 2 (Skirmish Line — 2 Drops, 8 base):** Drop 1 Grunt/Jackal probe → Drop 2 introduces the first **Elite Minor** squad leader.
    - **Wave 3 (Combined Assault — 2 Drops, 10 base):** Twin-LZ Elites + Jackals + Needler Grunts.
    - **Wave 4 (Heavy Phalanx — 3 Drops, 12 base):** Jackal shield wall → **Crimson Elite Majors** (`armor_color = 1`).
    - **Wave 5 (Commander Finale — 3 Drops, 14+ base):** Escalates to a **Gold Zealot Commander** (`shield_mult * 1.65`, `armor_color = 4`) + Crimson Major bodyguard dropping onto the main valley LZ on the final Command Drop!
- **Escalating ODST / Reach Skulls:**
  - **Round 2+:** `TOUGH LUCK` (aggressive AI evades/dives, `+0.25×` score).
  - **Round 3+:** `CATCH` (frequent plasma grenades, `+0.25×` score).
  - **Set 2+:** `MYTHIC` (`+35%` enemy health & shields, `+0.50×` score).
  - **End-of-Set Bonus Round (45s Grunt Blitz):** `GRUNT BIRTHDAY PARTY` (Grunt headshot plasma burst + `+200` pts), **`2×` score**, **zero life loss on death**, hovering Spirit + far-corridor Grunt rushes, `+1` life + `+2500` pts on completion!

---

## 5. Fort Supply Racks, Player Respawn & Pickup Model Pitfalls

- **Fort Supply Racks (`FORT_SUPPLY_RACKS`):** Place 2× Health Packs, 1× power weapon (Sniper Rifle), Frag Grenades, AR Ammo, and Pistol Ammo on the holdout platform; refresh all racks + top up player health/ammo/grenades on every **Round Complete**.
- **Retail Tag Path Pitfall (`prop_pack.rs`):** Always verify exact retail Xbox `.map` tag paths — e.g. Health Pack is `"powerups\\healthpack\\healthpack"` (**NO space** between `health` and `pack`! A typo silently returns `u16::MAX` and renders pickups invisible!). Inspect `props.hpak` `pickup_model_idx` after every cook.
- **Firefight Player Respawn (`halo-sim/src/lib.rs`):**
  - Starting lives: Easy `7`, Normal `5`, Heroic `4`, Legendary `3` (`+1` life per Round Complete / Bonus Complete, capped at `9`).
  - `lives == 0` on respawn triggers `FF_BANNER_LAST_LIFE`; dying with `0` lives left triggers `GAME OVER` + `AnnGameOver`.
  - During Bonus Round, deaths deduct **0 lives**.
  - On every respawn, refill magazines using `Biped::weapon_spec_for(kind).mag_size` (never hardcode mag sizes!) AND ensure minimum reserve ammo (`reserve_ammo.max(2 * mag_size)`) so players never respawn empty-handed.
- **Last-3-Hostiles Straggler Navpoint (`firefight_straggler_target`):** When `1..=3` enemies remain in a normal wave, project an orange navpoint diamond above the nearest living hostile so waves never stall hunting stragglers.

---

## 6. Animation & Renderer Parity Requirements

- Every enemy species cooked into `shared.hpak` must have its full retail `antr` suite extracted (`crates/halo-tags/src/anim.rs`):
  - **Elite (33 clips)**, **Grunt (29 clips)**, **Jackal (28 clips)** (plus future Flood Combat/Carrier/Infection forms for `c10`).
  - Full 3P animation state machine, upper-body fire layering, 4-tick bone crossfades (`BipedAnimVis::prev_local: [RigidPose; 28]`), real crouch/flinch detection, vertical aim pitch, and Jackal holographic gauntlet shields anchored to animated `frame shield` (`node 26`).
- **Installer Wiring:** Add `--firefight-<name>` cooking to BOTH the GUI installer (`crates/halo-cook/src/wizard.rs` — remember to increment `total_steps`!) AND the CLI installer (`tools/setup_game.py`).

---

## 7. Mandatory Verification Gates Before Shipping Any Firefight Map

1. **Pack Inspection:**
   - `props.hpak`: `object_names == 0`, all fort/drop `pickup_model_idx` slots `!= 65535`, zero out-of-bounds/sky props.
   - `shared.hpak`: zero Marines/soldiers, zero campaign encounters, fits comfortably under `SHARED_PACK_CAP`.
   - `sounds.hbnk`: `streams == 0` (zero Cortana/campaign dialog).
2. **Host Unit Tests (`cargo test -p halo-sim --lib firefight` & `cargo test -p halo-menu --lib`):**
   - All 4 perimeter walls clamped with `0.45 wu` inner clearance.
   - Zero premature spawns during Spirit inbound (`phase == 1`); all dropped troopers spawn directly beneath the hovering Spirit LZ.
   - LZ rotation across drops + escalating archetypes (Elite Minor in Wave 2 Drop 2, Gold Zealot Commander in Wave 5 Command Drop).
   - Real `packs/ff_<name>/bsp0.hpak` test: solid ground, **`wall_crossings == 0`**, **zero fall damage on dropship landing (`hp == max_health`)**, zero AI Marines, zero campaign dialog/music queued.
3. **Live 480×272 PPSSPP Visual Proof:**
   - Seamless horizon hills past containment barriers (no sky-gap slice edge).
   - Visible subdivided glowing cyan containment curtains on all walkable exits.
   - Spirit Dropship swooping into LZ + Covenant squad dropping onto flat grass + visible fort supplies (Medkits, Sniper Rifle, Ammo) + clean Firefight HUD.
