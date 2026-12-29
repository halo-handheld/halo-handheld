# Changelog — Halo Handheld (`halo-psp-port`)

Persistent cache of changes across version increments. Keep new work under **`## [Unreleased]`** using these exact sections:

- `### New features:`
- `### Improvements:`
- `### Bug fixes:`

Roll `## [Unreleased]` into a stamped version section whenever cutting a release with `python3 tools/bump_version.py`.
For **Discord / public announcements**, use the same 3-section template and omit all Ansible, deployment, monitoring/Grafana, VPS hostnames/IPs, internal paths, and other sensitive/infra-only info.

---

## [Unreleased]
*`SIMULATION_REVISION = 22` (breaking wire/sim cut; requires updating `EBOOT.PBP` and re-running the installer to refresh `packs/`)*

### New features:
- Added **Sidewinder**, the iconic snowy horseshoe canyon multiplayer map with Warthogs, Ghosts, Scorpions, teleporters, full Capture the Flag / King of the Hill / Oddball support, and retail map preview art.
- Added **Oddball** and **Team Oddball** multiplayer game modes (offline bots, Ad Hoc LAN, and online servers) featuring the authentic 1st- and 3rd-person skull models, 80-damage melee bash, drop/toss and 40-second untouched reset, carrier/escort/intercept bot AI, Jeff Steitzer announcer lines, and live hold-time HUD & scoreboard tracking.
- Added **Instant-Action Seed Bots** (`--seed-bots [N]`, default `5` bots in 8-player lobbies) on `halo-server`: when a solo player joins a seeded lobby, 5 clearly labeled `[BOT]` Spartans (`SARGE [BOT]`, `CABOOSE [BOT]`, `TUCKER [BOT]`, `CHURCH [BOT]`, `SIMMONS [BOT]`) populate ready seats immediately so the human player is the only one not ready; real humans joining swap out bots 1-for-1 until 6+ humans make the match 100% PvP, Server Browser player counts always reflect real humans only (`1/8`, never `6/8`), and seed bot aim/burst tuning is gently softened for fun solo drop-in matches (works server-only with existing `BETA 1.0.0` / `1.0.1` clients too).

### Improvements:
- Upgraded classic Halo CE reticle targeting feedback: reticle now turns red when aiming at occupied enemy vehicles (Warthogs, Ghosts, Scorpions, Banshees) and Rocket Launcher targets within range, and turns green when aiming over friendly teammates (0 FPS cost).
- Added per-map atmospheric fog and sky color grading (crisp icy-blue snow haze on Sidewinder, warm sunlit canyon haze on Blood Gulch, and deep violet-teal / purple-indigo depth fog on Damnation, Chill Out, and Hang 'Em High) with zero extra draw calls.
- Added offline mipmap sharpening and gentle lightmap contrast tuning in `halo-cook` so level textures and lighting look noticeably crisper on PSP with zero runtime FPS cost.
- Upgraded the shield-break / low-health HUD warning with smooth color pulsing and replaced the 4-way hit indicator with a smooth 360-degree directional hit arc with impact flash and ease-out fade.
- Overhauled 3rd-person Spartan animations for bots and multiplayer players using the full retail Halo CE animation set (4-way directional running/strafing/backpedaling, turn-in-place footwork, jump/airborne & soft/hard landing recovery, real articulated crouch for rifles/pistols/rockets, Pistol & Rocket stances, retail upper-body reload, melee/flag/oddball bash, weapon swap/ready, and running grenade-throw clips, Scorpion driver & Warthog passenger weapon poses with steering/turret pitch, upper-body hit flinch, varied death collapses, smooth clip crossfading, and a fix preventing running Spartans from freezing their legs while firing).
- Implemented exact retail Halo CE per-weapon melee speeds & keyframe hit delays (`fp.antr` `frame_count - (frame_count >> 2)`: Plasma Pistol `25`, Plasma Rifle / Sniper / Shotgun `27`, Assault Rifle `28`, Flag / Oddball `30`, Pistol `34`, Needler `36`, Rocket Launcher `39` ticks; 6-bit zero-overhead wire encoding in `SIMULATION_REVISION = 22`) synced across 1st-person, 3rd-person, AI, and online prediction.
- Ported retail Blam! `ChupathingyCE` vehicle physics for the **Ghost** (grounded hover-fraction drift, quadratic yaw inertia, authentic CE `[JUMP]`/`[CROUCH]` nose-lift wheelie, removed non-CE Halo 2 boost), **Banshee** (forward throttle-seek flight arcs, velocity-cross automatic banking, removed Halo 2 boost & drone-strafing), and **Scorpion** (20-ton differential tread inertia & independent turret tracking).
- Overhauled online vehicle networking (`SIMULATION_REVISION = 22`): added 0 ms client-side driver prediction with smooth reconciliation error decay for Ghosts, Warthogs, Banshees, and Scorpions, 0 ms local Warthog LAAG turret prediction, smooth 30/60 Hz remote vehicle interpolation with bounded jitter extrapolation, exact seat locking for local and remote riders plus 3rd-person chase camera and Ghost/Banshee FX trails, and improved adaptive input lead (`ack_lag` 2–4 tick adaptation + JIP headroom) to eliminate online vehicle stutter and input lag.
- Refined Firefight presentation: Covenant Spirit dropships now lift off smoothly and depart slowly over the canyon rim instead of zipping away, and replaced the bottom Firefight HUD bar with a clean, boxless two-line `Round` / `Wave` display with no enemy counter (plus subtle floating Score & Lives under the shield bar).

### Bug fixes:
- Fixed inconsistent Ghost (and Warthog LAAG / Banshee / Scorpion MG) firing sound and mid-burst jamming online: packed a zero-overhead 4-bit `fire_seq` counter into `ArenaVehicle`, added zero-latency local vehicle weapon audio/muzzle prediction with snapshot deduplication, and recycled oldest `PlasmaBolt`/`Bullet` wire slots when rapid-fire bursts saturate `ARENA_SLOTS` so sustained Ghost fire never stalls or skips sounds.
- Fixed Warthog dynamic-light / dust-particle strobing and tightened Warthog near-plane clipping hysteresis so the hull never flickers under the 3rd-person chase camera.
- Fixed Covenant and Campaign AI (Grunts, Jackals, Elites, Hunters, Marines, Crewmen) rabbit-hopping against obstacles and vehicles — they now stay grounded when steering around geometry and evading incoming vehicles (Elites execute horizontal ground dives; Grunts/Jackals scramble sideways), matching retail Halo CE.
- Enforced strictly Covenant-only arsenal for all Covenant AI (Elites, Grunts, Jackals, Hunters): they now carry and throw only Covenant Plasma Grenades (zero human Frag Grenades), drop only Plasma Grenades and Covenant weapons on death (with `Picked up Plasma Grenade` HUD toast), and sanitize any weapon slot to Covenant weapons only.
- Fixed mission availability masks from 16-bit to 32-bit so Sidewinder and future multiplayer maps above mission ID 15 are properly discovered, synced, and playable online and offline.
- Expanded multiplayer pickup networking capacity (`32 -> 48` map pickups) so large vehicle maps like Sidewinder synchronize all 37 retail pickups cleanly inside the standard UDP packet budget.

---

## [BETA 1.0.1] — 2026-12-27
*Tag: `beta-v1.0.1` | `SIMULATION_REVISION = 21` (wire-compatible)*

### New features:

### Improvements:
- Changed the online lobby warmup/ready flow so `WARMUP` is now a separate row gated behind `READY` (staying greyed out until you ready up).
- Added an animated loading spinner and 3-step connection bar (`Network → Server → Lobby Seat`) when joining or loading into online lobbies so the screen never looks frozen.
- Sped up lobby joins by verifying map files smoothly in the background and caching them for the rest of your session.
- Updated public server browser names to clearly show game modes (`CTF 3V3`, `FFA SLAYER`, `TEAM SLAYER 3V3`) and streamlined both US and EU regions to those three active lobbies each.

### Bug fixes:
- Fixed the Assault Rifle charging handle shifting back while walking (and minor finger-pose shifts) so it stays properly locked in place like Halo CE.
- Fixed online lobby status badges to accurately distinguish `READY` vs. `IN WARMUP`, and fixed the warmup header to display true server capacity instead of `1/2`.
- Fixed dedicated servers not counting match starts when a Warmup round transitions into a live match.
- Re-run the installer to refresh `packs/` when updating so you get the fixed Assault Rifle animations.
---

## [BETA 1.0.0] — 2026-12-25
*Tag: `beta-v1.0.0` | `SIMULATION_REVISION = 21` (breaking wire/sim cut)*

*First public multiplayer beta release! Thank you to all the alpha testers! Requires updating `EBOOT.PBP` and re-running the installer to refresh `packs/`.*

### New features:
- Up to 8 Players Online (4v4 Blood Gulch, 3v3/6p elsewhere): 8 dedicated US & EU lobbies (Battle Creek CTF, Blood Gulch Team Slayer, Damnation FFA, Chill Out Team) with Server Browser, Warmup Arena, Quick Join, JIP, bots, ping, and map voting.
- Modes & Sandbox: CTF, Team Slayer, FFA, and King of the Hill (Shotty Snipers, Rockets, Pistols, SWAT) across 6 maps with all 8 CE weapons, Warthog, Ghost, Banshee, and Scorpion.
- Customization & Social: 3D Spartan preview (11 helmets, 6 visors, 9 shoulders, 10 chests, 8 emblems, Service Tags, colors), quick chat/typing, Career Stats, medals, and death spectating.
- Local, Ad Hoc & Hosting: PSP-to-PSP Ad Hoc, offline bot matches, and public or password-protected private servers.
- Discord: https://discord.pocketce.win/ — Bring your own legal original Xbox Halo CE `.iso`/`.map` (no game assets; Campaign is WIP).

### Improvements:
- Warmup flow is now `READY` -> `WARMUP`: `WARMUP` sits below `READY` (greyed out until ready) so players stay in the lobby until opting in.
- Improved bot anti-vehicle combat on King of the Hill objectives (faster targeting, Rockets priority, Plasma sticks).
- Re-run the latest Installer zip to refresh `EBOOT.PBP`, `ERROR_CODES.txt`, and `packs/` (saves stay untouched).

### Bug fixes:
- Lobby status badges now show `READY` in the lobby and `IN WARMUP` when inside an active warmup round.
- Warmup lobby header now shows real server capacity (`1/6`, `1/8`) instead of `1/2`.
- Fixed 8-player (4v4) lobbies listing in the Server Browser directory.

---

## [ALPHA 2.1.1] — 2026-12-24
*Tag: `alpha-v2.1.1` | `SIMULATION_REVISION = 20` (wire-compatible)*

*Wire-compatible with ALPHA 2.1.0.*

### New features:

### Improvements:
- Changed the default controls to Analog Stick Move with D-Pad Down to Jump and D-Pad Up to Crouch (saved controls migrate smoothly).
- Improved bot pathfinding across Blood Gulch, Battle Creek, Hang 'Em High, and Chill Out so bots reach high ledges, ramps, and teleporters reliably without getting stuck.
- Hardened both the PSP game and dedicated servers against rare edge-case crashes during loading and lobby transitions.

### Bug fixes:
- Fixed mid-match lobbies hiding other waiting players and assigning everyone to Red team instead of balanced Red and Blue teams.
- Fixed LAN and favorite server pings not responding when public directory listing is turned off on self-hosted servers.
- Fixed the version number shown on the PSP home screen info menu.
---

## [ALPHA 2.1.0] — 2026-12-24
*Tag: `alpha-v2.1.0` | `SIMULATION_REVISION = 20` (breaking wire/sim cut)*

*Wire-incompatible with ALPHA 2.0.x — update both your game and servers to play together.*

### New features:
- Added Warmup Arena for online lobbies: hop into an unscored free-for-all match with 1-second respawns while waiting for players, with live Quick Chat shared between the match and the lobby and a clean reset when the real match starts.
- Added 4-character Service Tags next to player names in lobbies, the scoreboard, over teammates, and while spectating (customizable in Player Options).
- Added opt-in password-protected private lobbies with a gold padlock icon in the server browser (Quick Join skips locked servers).
- Added death spectating: press `[L]` / `[R]` during the respawn countdown to cycle between living teammates.

### Improvements:
- Tuned Assault Rifle and Plasma Rifle damage and shield/health multipliers to match classic Halo CE feel (AR stronger against health, Plasma Rifle stronger against shields with 2× headshots).
- Raised the player profile name limit to 13 characters, replaced the `LOCK` badge with a clean gold padlock icon, and hid team prefixes during free-for-all Warmup lobbies.
- Improved bot pathfinding across Damnation's bridge, balconies, and ramps so bots no longer get stuck or ping-pong on ledges.

### Bug fixes:
- Fixed Damnation ladders so players climb smoothly all the way onto the upper decks.
- Fixed online Warmup lobbies so players can opt in via `JOIN WARMUP` instead of being dropped straight into the arena, and restored the in-game `WARMUP` indicator.
- Fixed bots occasionally getting stuck in loops along railings, drop-offs, and balcony edges.
---

## [ALPHA 2.0.4] — 2026-12-23
*Tag: `alpha-v2.0.4` | `SIMULATION_REVISION = 18` (wire-compatible)*

### New features:

### Improvements:

### Bug fixes:
- Matched Ad-Hoc multiplayer custom armor, helmet, visor, and color syncing to Online and Local modes across match start and live state updates.
- Locked Ghost plasma cannon fire to the horizontal plane of the vehicle's yaw so looking up or down with the camera no longer angles Ghost shots vertically.
- Tuned Plasma Pistol battery drain to match Halo CE (5× more uncharged shots per full battery, slower drain while holding a full charge) and made the fully charged green plasma orb clearly visible leaving the barrel in Local, Ad-Hoc, and Online matches.
---

## [ALPHA 2.0.3] — 2026-12-23
*Tag: `alpha-v2.0.3` | `SIMULATION_REVISION = 18` (wire-compatible)*

### New features:

### Improvements:

### Bug fixes:
- Stopped remaining campaign-only scripts, music/dialogue cues, and enemy weapon drops from triggering during multiplayer bot matches (including team-1 bots previously dropping Plasma weapons or throwing Plasma Grenades at Warthogs).
- Fully isolated multiplayer matches from campaign script loading, checkpoints, and chapter/objective text banners.
---

## [ALPHA 2.0.2] — 2026-12-23
*Tag: `alpha-v2.0.2` | `SIMULATION_REVISION = 18` (wire-compatible)*

### New features:

### Improvements:

### Bug fixes:
- Fixed Local Practice bot matches (including Hang 'Em High and Wizard) falsely showing `MISSION COMPLETE` and returning players to the main menu mid-match.
- Fixed Battle Creek crouching and bot movement clipping through canyon walls or falling under the map along overhanging rock banks.
---

## [ALPHA 2.0.1] — 2026-12-22
*Tag: `alpha-v2.0.1` | `SIMULATION_REVISION = 18` (wire-compatible)*

### New features:

### Improvements:
- Increased combat vehicle durability across Local Practice and Online Multiplayer (`halo-sim/src/vehicle.rs`; zero wire changes, fits `ArenaVehicle::health` `u8 * 2.0 <= 510`): raised max HP (`Banshee 150→240`, `Ghost 230→340`, `Warthog 320→450`, `Scorpion 480→510`) and hardened small-arms/explosive armor scaling (`Banshee 0.45×/0.90×`, `Ghost 0.35×/0.85×`, `Warthog 0.25×/0.72×`, `Scorpion 0.12×/0.48×`).

### Bug fixes:
- Decoupled the on-screen FPS/debug overlay from `debug_log.flag` (`crates/halo-psp/src/main.rs`; zero wire changes) so turning `DEBUG OVERLAY` OFF in Settings always hides the overlay cleanly even when `debug_log.flag` is present on the Memory Stick for CSV logging.
---

## [ALPHA 2.0.0] — 2026-12-22
*Tag: `alpha-v2.0.0` | `SIMULATION_REVISION = 18` (breaking wire/sim cut)*

*Target next cut: `ALPHA 2.0.0` (`SIMULATION_REVISION = 18`, breaking wire/sim cut — staged locally for playtesting, not yet tagged or published)*

### Bug fixes:
- Fixed massive `ALPHA 2.0.0` AI pathfinding FPS drops on both real PSP-3000 and PPSSPP (`ai.rs`, `collision.rs`, `main.rs`; zero wire changes): precomputed reverse edges, seam/drop bridges, and teleporter portal mappings once per map in a zero-alloc `NavEdgeOverlay` (raised to `MAX_NAV_OVERLAY_NODES = 2048` so Blood Gulch's `1966`-node navmesh uses the overlay + O(1) `node_slot` A* lookup while skipping the O(N²) indoor seam scan via `MAX_SEAM_SCAN_NODES = 1024`), replaced the O(N²) open-list scan & duplicate lookup with a binary min-heap + O(1) `node_slot` map, hoisted `has_locked_doors` out of the A* inner neighbor loop (3.9× faster 4-map test `1.40 s → 0.36 s`), added per-bot `repath_cd` cooldown + a 1-A*-call-per-tick scheduler budget (eliminating multi-bot & every-tick A* pile-ups), throttled `stuck_ticks` repaths to every 16 ticks, guarded `has_waypoint` on staggered initial repaths, and scoped/throttled the 2-raycast bottomless-chasm guard to Damnation & Campaign (15 Hz). Live PPSSPP `cpu_ai_ms` across all 3 profiled maps now has **0 frames > 3 ms**: Blood Gulch `5.25 → 0.48 ms` avg (`51.20 → 2.12 ms` max), Battle Creek `3.02 → 0.41 ms` avg (`239.64 → 2.00 ms` max), Damnation `2.11 → 0.69 ms` avg (`33.05 → 1.66 ms` max).
- Fixed Online/Ad Hoc Lobby skipping VBlank pacing, GE timing, and `audio::signal_vblank_window()` on 64 MB PSPs (`main.rs`, zero wire changes): guarded the 32 MB pre-compaction GE drain on `MenuScreen::AdHocLobby` with `!boot_mem.full_40mb && !boot_mem.is_net_compact()` (eliminating unpaced/tearing ~60 Hz lobby renders, frozen `ge_ms`, and false multi-second `fps=0.16` spikes on lobby exit).
- Decoupled the Settings `DEBUG OVERLAY` (FPS counter) from synchronous 64 KB `debug_metrics.csv` Memory Stick flushes (`main.rs`, zero wire changes) so turning on the in-game FPS overlay no longer causes 50–67 ms periodic hitches every ~11.4 seconds on real PSP Memory Sticks (`debug_metrics.csv` now streams only when `debug_log.flag` is present).
- Added standardized in-game multiplayer error codes (`E1xx` local map packs, `E2xx` server admission/lobby refusals including `E204: MAP MISMATCH - RE-RUN SETUP`, `E3xx` match load barrier, `E4xx` Wi-Fi/UDP transport; documented in `docs/error-codes.md`, zero wire changes) displayed directly on screen (for 10s on Server Browser bounce-back) and mirrored into `mp_trace.txt` and `halo-server` rejection logs, and preserved `mp_trace.txt` across multiple `InetStack::open()` calls within the same boot so reopening the browser never wipes join rejections or `mp_net` summaries.
- Added 3rd-person Spartan skeletal melee animations visible from other players' perspectives (`models.rs`, `halo-net/src/play.rs`, `ai.rs`; zero wire changes) for rifles, pistols/one-handed weapons, and CTF flags (plus fixed `halo-net` wire validation cap from `20` to `30` ticks so Online CTF flag melee snapshots never drop, and synced Local Practice AI bot melee cooldowns), and added timed blood/scorch decal fade-out (`BLOOD_DECAL_LIFETIME_TICKS = 20s`, `SCORCH_DECAL_LIFETIME_TICKS = 30s` with smooth 5s alpha decay) across both Local Practice and Online Multiplayer.
- Fixed Blood Gulch Ghost & Warthog spawns (`BLOOD_GULCH_MP_VEHICLES` in `halo-sim/src/vehicle.rs`; zero wire changes) so both Ghosts spawn strictly on open grass beside Red Base (`[82.22, -153.99, 0.17]`) and Blue Base (`[51.11, -89.98, 0.46]`) instead of on top of the base roofs, aligning all 8 Blood Gulch vehicle slots with exact retail Xbox `bloodgulch.map` `scnr` ground pads across both Local Practice and Online Multiplayer.
- Calibrated explosive-death body launch distance & bounce (`launch_explosive_death` in `halo-sim/src/lib.rs`; zero wire changes) to match retail Xbox Halo CE `damage.c` (`jpt!.instantaneous_acceleration` × `cyborg_mp.acceleration_scale = 0.70`): toned down Frag/Plasma grenade launches from ~9.7–14 wu down to ~2.4–3.2 wu and Rocket/Scorpion/vehicle blast launches from ~16.5 wu down to ~4.1–4.5 wu with a tighter ground-slam skip bounce across both Local Practice and Online Multiplayer; also fixed `safe_muzzle_pos` to raycast along the true `eye -> muzzle` segment (including `z_drop`) and point-blank rockets to spawn on the shooter's side with `fuse_ticks = 0` so firing a Rocket Launcher straight down at feet never tunnels beneath the floor.
- Hardened Spartan & biped texture/CLUT rendering across Local Practice, Online Multiplayer, Player Profile, and real PSP-3000 hardware (`models.rs`, `main.rs`; zero wire changes): added a defensive GE texture-state barrier (`TextureCoords`, `Modulate`, `Repeat`, `TexScale(32.0, 32.0)`, `TexOffset(0.0, 0.0)`, neutral white `sceGuColor`) at the start of every batched biped draw run so no preceding vehicle shadow, env-map, or shield pass can ever wash players/bots flat or grey; fixed `SharedAssets::bind_texture` mipmapped `PsmT8` command ordering to call `sceGuTexMode` / `sceGuTexLevelMode` / `sceGuTexFilter` strictly BEFORE `sceGuTexImage(0..max_lv)` when transitioning from `Psm4444`/`Psm5650` passes; scanned both Cyborg LOD0 and LOD1 parts when populating `TEAM_COLOR_CLUTS`; matched `draw_profile_spartan` additive armor LEDs (`light shield`) to true `One+One` additive blending with Z-write off (removing the opaque back box in Player Profile); and drained `ge_in_flight` via `sceGuSync` before overwriting VRAM on Online Multiplayer map loads (`real-hw-gotchas.md` §1a).
- **ALPHA 2.0.0 Online Multiplayer vs Bot Multiplayer (Local Practice) Parity Pass (Zero Wire Changes):**
  - Fixed Online CTF/KotH objective callout banners (`RED TEAM HAS THE FLAG!`, `HILL CONTROLLED!`, `BLUE FLAG DROPPED!`, etc.) staying frozen on screen forever on Online clients (`begin_guest_frame` now decrements `banner_ticks` and `flag_failure_cd` at 30 Hz), and mirrored Bot Multiplayer's `"YOUR FLAG MUST BE AT BASE TO SCORE!"` banner + 4s buzzer on Online clients in `apply_wire_objective`.
  - Fixed Online CTF flag teleportation on disconnect or Join-in-Progress (`deactivate_seat` and `spawn_jip_seat` now drop any carried CTF flag cleanly at the outgoing bot/player's actual world position before vacating or respawning the seat), and updated `enter_nearest_vehicle` so CTF flag carriers boarding a driven Warthog hop directly into the Passenger seat (`seats[2]`) WITH the flag instead of mounting the Gunner seat and dropping it.
  - Disambiguated Scorpion 90mm Cannon (`Rocket`) vs Coaxial 7.62mm MG (`Bullet`) audio, VFX, camera shake, and 3.5s reload bar (`boost_cooldown = 105`) on Online clients (`projectiles.rs::restore_arena`), synced Covenant Ghost boost thruster flares & exhaust trails (`engine_rpm >= 0.90`), real-terrain raycasted Ghost hover shadows & antigrav glows (`restore_arena_vehicles_with_col`), Ghost splatter explosive launches + `WarthogImpact` SFX, Warthog/Scorpion enter/exit SFX, and Plasma Grenade pickup audio.
  - Fixed respawn countdown & respawn chime audio parity across Online & Bot Multiplayer (`step_multiplayer_slayer` now emits `SoundId::PlayerRespawn` on tick-90 respawn, and Online Ad Hoc Host emits all three countdown beeps at ticks `88 | 60 | 30`), and synced `death_flying` from `ANIM_CLIP_AIRBORNE_DEAD` in `restore` / `restore_arena` for full Online mid-air explosive tumbling corpses & wide `2.85 wu` death cameras.
  - Upgraded Online `--bot-backfill` (`Duel::sample_bot_movement`) to full parity with Local Practice bots (`ai.rs`): floor power-weapon / Overshield / Active Camo / Health Pack seeking & authoritative `[USE]` weapon swaps, smart range/variant weapon switching (`Shotty Snipers` CQB/range, Rocket self-blast safety, Anti-Air), fair grenade throwing (respecting CTF flag carry, SWAT 0-grenade rules, and teammate blast clearance), allied human Warthog Gunner boarding / LAAG firing (with Banshee lead) / clean dismount, speeding hostile vehicle perpendicular dodge + jump, Battle Creek upper/basement doorway routing, Damnation bottomless-chasm cliff guard, active ladder climbing, corner stuck recovery, CTF carrier doorway right-of-way, and Slayer control-point patrol while opponents respawn.
- Fixed dying players occasionally falling through the floor on Blood Gulch (and any sloped/thin terrain across Local Practice & Online Multiplayer, zero wire changes): added a 3D swept floor anti-tunneling guard in `sweep_and_resolve_biped_world` so fast falling / explosive `death_flying` corpses and high-speed hillside impacts cannot pass through single-sided terrain triangles in one tick; fixed `resolve_biped_collision_world` / `resolve_biped_collision` so a feet sphere dipping slightly beneath a walkable floor triangle is lifted cleanly back onto the surface instead of being shoved downward through the floor; re-clamped Z above the floor whenever post-step wall rejection reverts XY on a slope; extended Local Practice dead-occupant ejection to all vehicle types (Warthog, Ghost, Banshee, Scorpion) with terrain floor-clamping on seat release / vehicle detonation (`clamp_biped_above_floor`) and collision-safe hillside vehicle exits (`exit_vehicle_with_col`); and clamped the 3rd-person death camera cleanly above sloped terrain.
- Fixed multi-tier AI pathfinding across Damnation, Hang 'Em High, Wizard, Chill Out, and Battle Creek (zero wire changes, zero re-cook required) and fixed FFA/Team multiplayer match-start and respawn placement across all 6 MP maps (Offline & Online):
  - **Multi-Tier AI Pathfinding (`ai.rs`, `multiplayer.rs`):** Replaced the flat `step_dz > 0.90` cutoff with Halo CE slope-based ramp traversal (`step_dz <= 1.65`, slope `<= 0.72`) so bots climb Damnation's 3-tier ramps and Hang 'Em High's Blue Base ramps reliably; raised A* stack budget (`192 -> 384`) and reverse-edge recovery cap (`512 -> 1024`, unlocking Damnation's 745-node navmesh); skipped `neighbor_count == 0` decorative wall-trim polygons in nearest-node lookups; added teleporter-aware A* portal edges, runtime same-floor seam & safe 1-story balcony drop-off bridging, active ladder climbing, and a bottomless-chasm cliff guard (preventing bots from walking off Damnation's hydro chasm); fixed the `stuck_ticks` dead-code reset so tick-12/18 reroutes execute; replaced Hang 'Em High's unreachable sniper platform control point with the reachable North Catwalk Center; and added 180°-symmetric lower-level doorway exit routing for Battle Creek's basement floor (`Y = 16.25` Red, `Y = 11.25` Blue).
  - **Diverse FFA Spawns & Strict Red/Blue Team Side Adherence (`lib.rs`, `multiplayer.rs`, `main.rs`):** Unified all 6 MP maps onto retail-verified 9–10 spawn pools per side (fixing inverted Red/Blue pools on Wizard and wrong-side Blue spawns on Damnation and Chill Out); seeded Local Practice match launches from PSP hardware wall-clock RTC + uptime entropy (`sceRtcGetCurrentTick` + `sceKernelLibcTime` + `sceKernelGetSystemTimeLow`) and rematch round entropy so consecutive matches never repeat identical spawns; placed FFA / KotH players & bots across the entire map using randomized greedy farthest-point spread; and enforced strict Red-on-Red / Blue-on-Blue side adherence at match start AND every future respawn/JIP across both Local Practice (`TeamSlayer`, `CaptureTheFlag`) and Online Dedicated/Ad Hoc Multiplayer.
- Fixed Capture the Flag flag-drop auto-repickup, team colors, HUD icons, and announcer parity across Local Practice and Online Multiplayer (zero wire changes): manual alive flag drops now toss the flag cleanly **`~1.65 wu` forward** (wall-clamped with lateral/rear fallbacks & floor-snapped, matching Halo CE `unit_drop_item` in `units.c`) outside the tightened `1.15 wu` pickup radius — with a `dropper_must_reenter` safety lock if cramped walls force a closer drop — so players can always drop the flag and move away or fight without it vacuum-snapping back into their hands (while still allowing forward-stride Halo CE flag juggling); prevented FFA profile colors (e.g. White) from leaking into CTF Team 1 in Local Practice Setup and locked CTF strictly to **Red (`0`) vs Blue (`1`)** across all 6 maps, fixed Online Team Slayer & CTF off-by-one `seat_armor_color` (`1`/`2` Blue/Green -> `0`/`1` Red/Blue), locked the top-right CTF HUD icon to the player's actual Red/Blue team color, color-coded `"CARRYING RED/BLUE FLAG"` prompts & Red/Blue flag banners, matched Halo CE `_ctf_weapon_handled_bit` (`game_engine_ctf.c`) so re-grabbing a dropped flag no longer re-spams `"RED/BLUE TEAM HAS THE FLAG!"` banners or announcer voice lines (showing `"YOU HAVE THE BLUE/RED FLAG!"` on initial personal steals), and moved the `flag_failure` buzzer off manual drops onto blocked capture attempts when touching home base while your own flag is away.
- Fixed Capture the Flag AI teammates blindly tailgating behind the friendly flag carrier instead of actively supporting them across both Local Practice (`ai.rs`, `objective.rs`) and Online `--bot-backfill` (`multiplayer.rs`) (zero wire changes): replaced the single trailing leash point with dynamic squad-coordinated support roles — **Home Base Sweeper / Flag Guard** (`CtfDefendHome`, keeps our own flag safe and clears base campers before the carrier arrives), **Rearguard Pursuer Interceptor** (steps between pursuers and the carrier to screen & fight enemies chasing or shooting the carrier), and **Vanguard Pointman / Flank Overwatch** (pushes ahead to eliminate lane blockers, or scouts `5–12.5 wu` AHEAD toward home base & screens outward on the doorstep so bots never bunch on the flag stand); added high-priority carrier-threat focus-fire (`priority_enemy` + any visible enemy within `16 wu` of the carrier), aggressive full-combat override & cover-skip when defending the carrier, reduced pickup detours during active escort fights, outward overwatch scanning when holding position, and personal-space right-of-way / doorway yield so teammates never body-block the flag carrier.
- Fixed Covenant Ghost visual, seating, reticle, levitation, acceleration/boost glow, and Spartan character texture parity to match retail Halo CE 1:1 across Local Practice and Online Multiplayer (zero wire changes; re-cook `ui/hud.hpak` and MP `shared.hpak` via Setup for full `G-driver` seated pose, baked `ghost multi` finish, clean Spartan armor LEDs, and retail Ghost reticle — backwards-compatible with older packs): extracted retail `cyborg.antr` seated animations (`G-driver unarmed idle`, `W-driver unarmed idle`, `W-gunner fixed idle`) and anchored Ghost riders at exact retail `ghost.mode` `driver` marker `(-0.075, 0.0, 0.114)` with full 3D hull pitch/bank; baked retail `ghost multi` reflection & self-illumination into the 256×256 Ghost texture (vibrant glossy Covenant purple hull + brushed silver inner intake wings + chrome env-map sheen); wired the exact retail Halo CE Ghost reticle (`hud_reticles` sub-bitmap 11: `( o o )` with top `▼`); raised piloted Ghost antigravity levitation to `0.58 wu` (settling low at `0.26 wu` when parked) and projected a crisp dark hover shadow (`GHOST_SHADOW_QUAD`) + cyan antigrav glow directly onto terrain `ground_z` underneath; upgraded Ghost acceleration (`7.4 wu/s` cruise, `9.8 wu/s` `[JUMP]`/`[CROUCH]` plasma boost surge) with dynamic electric cyan-blue thruster flares and translucent exhaust streaks; fixed Spartan `light shield` / `light shield generator` `schi` parts rendering an opaque green rectangle on the lower back & solid blue blotches (zeroed green atlas padding + switched additive parts to true `One+One` additive blending with Z-write off) and masked `TEAM_COLOR_CLUTS` so black techsuit joints stay dark charcoal-black while Mjolnir armor plates take team colors.
- Removed synthetic bottom-right vehicle HUD status text (`WARTHOG / SCORPION / BANSHEE / GHOST [...] 100% ... KM/H`) and matched retail Halo CE `hud_weapon.c` by hiding the handheld weapon ammo/grenade visor and `Low Ammo`/`Reloading...` prompts in non-handheld vehicle seats (and hiding crosshair in the Warthog driver seat) while preserving authentic vehicle reticles.
- Fixed AI bots ignoring player-piloted Banshees in the sky and added smart anti-air detection & capped squad distribution across Local Practice (`ai.rs`), Online `--bot-backfill` (`multiplayer.rs`), and AI Warthog LAAG gunners (`vehicle.rs`): ignored the target's own vehicle hull collider during LOS raycasts so Banshee hulls no longer blind AI; added weapon-smart AA ranges (Sniper/Rocket prioritize sky flyers up to `88–96 wu`, Rifles/Pistols track overhead sweeps, CQB Shotguns/Needlers/Plasma Pistols skip distant high flyers unless strafed), forward vision cone + `30 wu` engine-roar detection (no map-wide 360° ESP), hard anti-dogpile squad AA caps (`1` Easy, `1–2` Normal, `2–3` Heroic/Legendary) so remaining bots keep fighting ground threats, predictive velocity lead, sky pitch up to `+1.35 rad`, and `42.0` AI Sniper vehicle hull damage.
- Fixed Banshee texture/material, articulated canopy & rudder animations, enclosed pilot seating, glows, and wingtip after-trails to match retail Halo CE 1:1 across Local Practice and Online Multiplayer (zero wire changes; re-cook `bloodgulch` via Setup to refresh `shared.hpak` for full 4-part articulation & baked `banshee multi` finish — backwards-compatible with older packs): enforced `sceGuTexScale(32.0, 32.0)` on near-clipped vehicle paths (`draw_model_clipped` / `draw_model_clipped_basis`), baked retail `banshee multi` metallic violet sheen + cyan/magenta self-illumination into the 256×256 Banshee texture with Covenant purple environment-map reflection, split `vehicles\banshee\banshee` into all 4 retail articulated nodes (`frame hull`, `frame cab` smoothly closing `-26.5°` over 22 frames when piloted and opening when parked, and `frame left/right rudder` pivoting `±30°` synced via `steer_angle`), enclosed the Spartan pilot completely inside the sealed canopy shell (tucking cleanly during the 22f enter transition with zero hull clipping), and matched retail warm golden-white wingtip thruster lights (`banshee wing.ligh`, subtle cyan-blue idle glow when parked), open-canopy cyan cockpit light, and sleek translucent pale golden-white wingtip vapor contrails.
- Fixed all playable combat vehicles (`Warthog`, `Ghost`, `Banshee`, `Scorpion`) being indestructible across Local Practice and Online Multiplayer (zero wire changes — reuses existing `ArenaVehicle::health` `u8 * 2.0 <= 510` sync field): restored Halo CE hull vitality (`Banshee = 150`, `Ghost = 230`, `Warthog = 320`, `Scorpion = 480`; campaign scripted `Pelican`/`CovenantDropship` stay non-destructible), wired all weapons/projectiles/grenades/rockets/90mm shells/Fuel Rods/melee plus moving-vehicle Plasma Grenade sticking into `damage_vehicle` / `detonate_vehicle`, added progressive smoke (`<55%`) & critical black smoke + fire sparks (`<28%`), catastrophic fireball/scorch/sound/shake explosions that kill seated occupants with attacker kill credit & splash nearby infantry/vehicles, 20s MP vehicle respawn, Online guest explosion FX on snapshot destruction, and vehicle hull `%` with amber/flashing-red HUD warnings.
- Fixed Scorpion tank (and subsequent vehicles/bipeds/grenades drawn after Vehicle 0's contact shadow) rendering with flat untextured polygons in `models.rs`: vehicle/biped contact shadow and Jackal shield glow passes set `sceGuTexScale(1.0, 1.0)` without restoring `sceGuTexScale(32.0, 32.0)`, shrinking all `shared.hpak` UVs by 32× into a single texel. Restored `sceGuTexScale(32.0, 32.0)` at all shadow/glow exits and on entry to `draw_model_filtered`/`draw_model_lod1`/`draw_model_skinned`, and added Scorpion (`model_id = 18`) to the UNSC steel specular material tier.
- Fixed King of the Hill placement & reachability across all 6 multiplayer maps (`bloodgulch`, `beavercreek`, `hangemhigh`, `chillout`, `wizard`, `damnation`) using exact retail Xbox `scnr.netgame_flags` convex-hull polygons (`KothHill`) & exact Halo CE `convex_hull2d_test_point` hill containment (`ChupathingyCE/source/game/game_engine_king.c`), removing Hang 'Em High's unreachable isolated sniper arch (`Hill[0]`) and Wizard's floating jump-only center platform (`Hill[0]`) and steering bots to verified BFS-reachable solid floor `nav_target` points (avoiding skylight/drop-shaft/pillar holes on Blood Gulch base roofs, Damnation upper bridges, and Wizard corner rooms) — zero wire changes.
- Fixed CTF Flag Melee parity to match retail Xbox Halo CE (`weapons\flag\melee.jpt!`, `weapons\flag\fp\fp.antr`, `weapons\flag\flag.weap`, and `ChupathingyCE` `bipeds.c`/`units.c`) across both Local Practice and Online Multiplayer (zero wire changes): exact `80.0` front/side damage (strips full 75 shield + 5 HP -> 2-hit front kill, never insta-kills through Overshield, 1-hit kill on unshielded Spartans & backsmacks), exact 40-frame first-person swing & 21-frame flag-ready clip durations (no longer inheriting the hidden gun's duration), exact 30-tick (`1.00s`) cooldown (`40 - (40 >> 2)`), exact `key_frame_index = 6` (`0.20s`) contact timing (cancels cleanly if dropped/killed mid-swing), zero Halo-2 magnetic lunge & grounded recoil with vehicle nudge, grenade throwing blocked while carrying the flag (`_weapon_prevents_grenade_throwing_bit`), authentic cooked retail `flag_melee` & `flag_ready` audio (with backwards-compatible fallback for older banks) plus Online melee hitmarkers/impact thuds, 3rd-person carried flagpole melee swing animation, and bot flag-carrier self-defense bashing.
- Fixed all 6 multiplayer maps (`bloodgulch`, `beavercreek`, `hangemhigh`, `chillout`, `wizard`, `damnation`) silently failing to load `sounds.hbnk` on PSP/PPSSPP because the Wave 3/4 announcer & heavy-vehicle sound additions grew MP sound banks to `1,148–1,190 KB` while `audio_bank_cap` was still `960 KB` — raised the shared `SOUND_BANK_MAX_BYTES` limit to `1,792 KB` (`1.75 MiB`), enforced it at cook time in `halo-cook`, and fixed scrambled spatial `compute_spatial_gain_pan` arguments for external vehicle engine audio in `audio.rs`.
- **Online vs Offline Multiplayer Parity Audit (Zero Wire Changes):**
  - Fixed optical weapon scoping (`Pistol 2x`, `Sniper 2x/10x`, `Rocket 2x`) being completely non-functional in Online Multiplayer — `[SELECT]` tap now toggles zoom stages with authentic Halo CE FOV, scope vignette/HUD, FP weapon hide, long-range hover nametags, zero-drift zoomed look prediction on guests, and Offline-identical descope rules (death, swap, reload, melee, flag carry, non-handheld vehicle seat).
  - Fixed vehicle engine audio (`audio::update_vehicle_engine`) being permanently muted during Online Multiplayer matches (Warthog, Ghost, Banshee, and Scorpion engines now roar live online identically to Local Practice).
  - Fixed vehicle passenger combat, HUD reticles, and CTF flag-carry parity across Online and Offline (`seat_allows_handheld_weapons`): Scorpion Left Tread (`SeatRole::Gunner`) can now aim, shoot, throw grenades, and carry the CTF flag online and offline; Offline Warthog & Scorpion tread passengers can now scope, shoot, and throw grenades; and passenger seats now render their actual handheld weapon reticle and 2x scope vignette instead of the Warthog/Scorpion vehicle reticle.
  - Fixed Scorpion 90mm cannon, Banshee plasma/Fuel Rod, and Ghost plasma kills being mis-credited as `[SPLATTER]` + awarding fake `SPLATTER` medals & `ROADKILL` accolades across both Online and Offline — genuine splatters now tag `KILL_FLAG_SPLATTER` explicitly at the 4 roadkill sites while vehicle cannons attribute cleanly (`ROCKET` for Scorpion 90mm, `TURRET` for Banshee/Ghost/Warthog LAAG, handheld weapon for tread/passenger seats).
  - Fixed Online `--bot-backfill` bots ignoring Active Camo stealth (cloaked humans now stay hidden beyond `3.5 wu` bump range unless firing, matching Local Practice AI).
  - Fixed Online client replica HUD/FX sync for Scorpion `[RELOADING]` + amber 90mm reticle (`boost_cooldown = 105`), Banshee `[FUEL ROD...]` recharge bar + `FuelRodFire` 3D/2D audio (`boost_cooldown = 45`), Active Camo 30 Hz HUD drain rate (`2` ticks per 15 Hz snapshot instead of half-speed `1`), and local/remote Teleporter cyan flash + `TeleporterActivate` audio + particles.
  - Fixed Online King of the Hill post-match `MVP` accolade ranking by kills instead of `hill_seconds`.
- Fixed MIPS FPU `FCR31` trap safety on PSP networking worker threads (`dns_worker` in `inet/dns.rs` and `worker_entry` in `adhoc.rs` now clear FPU trap enables and enable Flush-to-Zero at thread entry alongside main, stream, and audio threads — preventing hardware power-offs on physical PSP-3000 units).
- Fixed unmanned Ghosts on Blood Gulch slowly levitating upward when idle (`step_ghost` was raycasting against its own collider via `raycast_all` instead of `raycast_world`).
- Fixed duplicate immobile static scenery copies of retail `scnr.vehicles` appearing and colliding alongside live drivable vehicles on Blood Gulch (skips static `scnr.vehicles` during MP map cooking, collision, and prop rendering — also cutting `bloodgulch/props.hpak` by `863 KB`).
- Fixed Local Practice scoreboard incorrectly displaying the online `PING` column and renaming bot #1 (`SARGE`) to `PLAYER 2` due to `ARENA_PLAYER_COUNT` initializing to `2`.
- Fixed `--bot-backfill` and test duel eye-to-eye LOS checks (`has_line_of_sight`) so bots no longer treat horizontal floors/ceilings as transparent or add a redundant waist offset above eye height, preventing multi-tier stalls on Battle Creek and other vertical arenas.
- Fixed AI bots having infinite ammo and rapid-firing Rocket Launchers: MP bots now consume finite magazine & reserve ammo, obey real Halo CE reload times (3.7s after every 2 rockets), swap back to their Assault Rifle/Pistol sidearm once power weapons run empty, reset to standard starting weapons on respawn, and no longer convert picked-up M90 Shotguns (`subtype 7`) into Rocket Launchers (`subtype 6`).
- Fixed Player Profile swatch & compact stats caption spacing so color swatches and the Spartan Preview stats line sit cleanly inside their panel borders.

### New features:
- **Friendly Fire Toggle (Local Bot Play, Ad Hoc/Relay Lobbies & Dedicated Multiplayer Servers):** Added a configurable `FRIENDLY FIRE` (`OFF` default / `ON`) setting across Team Slayer and Capture the Flag (`MpMatchConfig.friendly_fire`, `Rules.friendly_fire` packed into reserved bit 7 of the 5-byte lobby rules wire payload with zero MTU growth):
  - **Local Practice (`MultiplayerSetup`)**: Added `FRIENDLY FIRE: < OFF / ON >` toggle row (greyed out `N/A (FFA)` in FFA/KotH/Crazy King).
  - **Ad Hoc / Relay & Online Lobbies**: Added `FRIENDLY FIRE` row to Match Rules (host-editable in custom lobbies, read-only status for dedicated guests) plus a live `(FF)` indicator in the lobby header when enabled.
  - **Dedicated Server (`halo-server`)**: Added `--friendly-fire` / `--no-friendly-fire` CLI flags (default off, logged as `ff=on|off`).
  - **Unified Simulation Parity**: Enforced `is_blocked_friendly_fire` / `allows_mp_friendly_fire` across hitscan gunfire, Shotgun pellets, Sniper bullets, Melee, Plasma/Needler/vehicle projectiles, Plasma grenade sticks, Frag/Plasma/Rocket/Fuel Rod/Needler/vehicle explosions, vehicle damage, and all 4 vehicle splatters (keeping Needler homing enemy-only and ensuring betrayals never award kills, medals, or team points).
- **Main Menu Splash Banner (`Open Multiplayer Beta!`):** Added a Minecraft-inspired tilted, rhythmically pulsing Halo-aesthetic splash banner beside the `HALO HANDHELD` title logo using Bungie's `ui\large_ui` (Handel Gothic) font with a metallic MJOLNIR Visor Gold vertical gradient, periodic specular sheen sweep, breathing additive energy-shield aura, and deep-cobalt drop shadow (zero wire or pack changes), and centered the main menu panel beneath the logo so all rows fit cleanly inside the glass frame.
- **Heavy Vehicles on Blood Gulch — Banshee & M808B Scorpion Tank (Wave 4):** Expanded Blood Gulch to all 8 retail MP vehicles (2 Warthogs, 2 Ghosts, 2 Scorpions, 2 Banshees) across Local Practice and Online Multiplayer — genuine retail Xbox `scorpion_mp` (3-pass articulated hull, 360° turret, and elevating 90mm cannon, 4-corner terrain conforming, `[R]` 90mm explosive shell with 3.5s reload, `[L]` coaxial 7.62mm MG, and 2 tread passenger seats) and genuine retail Xbox `banshee` (3D flight, boost surge, hover air-brake stall, aerodynamic bank roll, twin wingtip plasma cannons, `[L]` emerald Fuel Rod Mortar, and anti-ceiling clamp) packed cleanly inside `<= 1,200 B` 6-player `ArenaSnapshot`s (`1,198 B` worst-case; requires `a30.map` alongside `bloodgulch.map` when cooking).
- **Objective Modes — Capture the Flag, Classic King of the Hill, & Crazy King (All 6 MP Maps):** Added full CTF (`3`/`5`/`10` captures, retail Xbox `scnr.netgame_flags` Red/Blue bases, pickup/carry/authentic Halo CE 2-hit front & 1-hit backsmack flag melee/weapon-swap drop/30s auto-return, upright floor-snapped drops, friendly touch return, 3D waving cloth flag poles & genuine retail Xbox first-person flag rig), **Classic King of the Hill** (stationary hill, `120`s FFA default win target with `60`/`120`/`180`s options), and **Crazy King** (`MpMode::CrazyKing`, 60-second rotating hill with `HILL MOVED!` callouts & audio, `120`s FFA default win target, wire-packed cleanly into `Rules` mode nibble `4` and `directory::Info` bit 7 with zero extra MTU bytes) across Local Practice, Ad Hoc, Online Server Browser, `halo-server --mode ctf|koth|crazy`, AI objective pathfinding, 3D-projected HUD waypoints, authentic Bungie CTF/KotH HUD badges, and all 12 retail Xbox Jeff Steitzer announcer voice clips — packed cleanly inside `<= 1,200 B` 6-player `ArenaSnapshot`s (`1,192 B` worst-case).
- **Preset Slayer Variants (`CLASSIC`, `SHOTTY SNIPERS`, `ROCKETS`, `PISTOLS ONLY`, `SWAT`):** Added 4 curated Slayer variants alongside Classic across Local Practice, Ad Hoc Match Rules, Online Server Browser, Lobby Top Bar, and `halo-server --variant` (wire-packed cleanly in the high nibble of `Rules` byte `1` and `directory::Info` byte `20`, zero extra wire bytes). Includes authentic starting loadouts, stripped weapon pickups for preset variants, and SWAT zero-shield / zero-radar / zero-grenade 1-shot headshot rules.
- **New Maps — Wizard (`wizard.map`, `mission_id = 14`) & Damnation (`damnation.map`, `mission_id = 15`):** Expanded multiplayer rotation from 4 → 6 maps across Local Practice, Ad Hoc, Online Server Browser, Map Voting, and Setup Wizard — Wizard includes all 16 retail Slayer starts, all 4 retail symmetrical teleporters, and retail `mp_map_grafix` thumbnail; Damnation includes all 30 retail Slayer starts, both retail Lower↔Top teleporters, 26 retail pickups, multi-tier AI pathing, and retail thumbnail (`Message::Hello` grows from 38 → 46 bytes for 6 map digests).
- Player Options groups Callsign, Player Stats and Customize Armor. Multiplayer profiles now support independent slim shoulder pads, three additional helmets and two accent colors. Choose from nine chest accessories or keep the stock look. The preview zooms in while editing armor. Existing profiles keep their original gear. Clients and servers need matching revision 18 builds.
- **Quick Join:** Added one-button Quick Join (`[L]` in Server Browser and `[SQUARE]` on Multiplayer Home) that automatically joins the busiest open compatible server with an installed map.
- **Vote-to-Kick:** Added majority lobby Vote-to-Kick (`>= active/2 + 1`, requiring 3+ players) with live `[SERVER]` chat notifications and a 60-second IP rejoin cooldown (`Message::VoteKick`, wire tag `18`).
- **Expanded Lobby Quick-Chat:** Expanded lobby quick-chat presets from 8 to 14 (`READY UP!`, `GG!`, `NICE SHOT!`, `REMATCH?`, `WAIT 1 MIN`, `SWITCH TEAMS?`, `FLAG!`, `ONE MORE!`, `HOLD ON`, `GOOD LUCK!`, `CHANGE MAP?`, `GULCH NEXT?`, `WATCH OUT!`, `THANKS!`) with a scrollable 2-column picker.
- **3-Tier Hitmarkers & Authentic Halo CE Audio:** Added 3-tier reticle hitmarkers (standard hit, shield break, crimson double-spoke kill) backed by authentic Halo CE retail audio (`ui/cursor`, `ShieldPopExt`, `ui/forward`), plus authentic Halo CE respawn and match countdown audio (`sound\sfx\ui\countdown_for_respawn` & `sound\sfx\ui\player_respawn`).
- **5 New Multiplayer Medals:** Added `FIRST STRIKE`, `HEADSHOT`, `STICKY`, `BACKSMACK`, and `SPLATTER` with 18×18 octagonal HUD badges, callout banners, and authentic Halo CE `ui/hill_move` chime across Local Practice and Online Multiplayer (kill-context flags packed in high nibble of `Shots::last_kind`, zero extra MTU bytes).
- **Visor Color Picker:** Added 6 selectable polarized visor tints (`GOLD`, `SILVER`, `CYAN`, `CRIMSON`, `EMERALD`, `COBALT`) in Player Profile for all 8 helmets (Stock Mark V + 7 custom helmets), rendered live in 3D Profile Preview and 3P gameplay, persisted in `PROFILE.BIN`, and synced over the wire (packed in high nibble of helmet byte, zero extra wire bytes).
- **Career Stats (`STATS.BIN`):** Added locally persisted player career tracking (`Kills`, `Deaths`, `K/D`, `Wins`, `Matches`, `Best Spree`, `Favorite Weapon`, and per-weapon kill breakdown) shown in Player Profile (compact bar + `[SQUARE]` full Career Stats screen).
- **Post-Match MVP Accolades:** Added server-computed unique match badges (`MVP`, `SHARPSHOOTER`, `DEMOLITION`, `ASSASSIN`, `ROADKILL`, `UNSTOPPABLE`, `SURVIVOR`, `PACIFIST`) displayed in the `AWARD` column of the Post-Game Carnage Report (`CarnageStats` wire tag `13`).
- Added hot-reloadable `--banlist <path>` IP blocklist support to `halo-server` (supports IPv4/IPv6, blank lines, and `#` comments; reloads automatically without restarting lobbies and immediately kicks newly banned connected clients).

### Improvements:
- Hardened Dedicated Server map voting and session-to-session rotation (`halo-server`, `halo-menu`): added a sliding 3-slot vote window across all 6 maps (`ActiveVote::new(&playlist, rotation_idx, now)`), held all-ready match launches while a map vote is open so early ready presses cannot bypass voting, pushed immediate `Snapshot` updates + `[SERVER] NEXT MAP: ...` chat announcements when a vote resolves, landed post-Carnage lobby focus directly on `Row::Vote` (snapping cleanly to `Row::Ready` once voting closes), displayed the live countdown & per-map vote counts (`VOTE 12S: GULCH:0 HANG:2 CHILL:0`) and `VOTED < MAP >` highlight in the Lobby UI, disabled idle lobby AFK kicks while waiting for players (`DEFAULT_LOBBY_AFK_MS = 0`), and skipped in-round AFK kicks during team bot-backfill or solo human-vs-bots play.
- Cleaned up the King of the Hill / Crazy King bottom-center HUD pill (`hud.rs`): removed the redundant `HILL Xs/Ys` prefix so Classic King shows only the live hill state (`NEUTRAL` / `CONTROLLED` / `CONTESTED` / `ENEMY HILL`) and Crazy King shows the live hill state plus the move timer (`STATUS  |  MOVE XXs`), matching stationary Classic King vs. moving Crazy King and `120`s FFA default win target across Local Practice and Online Multiplayer.
- Removed the duplicate torso from all nine chest options. Only the individual accessories attach to the stock Spartan.
- Slightly smoothed Warthog handling in `vehicle.rs` so it is easier to drive on the PSP analog nub: added directional counter-spin & straight-line yaw stabilization (`0.84` damp when exiting a turn or driving straight while keeping intentional turns and `[X]` handbrake powerslides snappy), gentle straight-line side-slip settle, a small `0.035 rad` straight-tracking deadzone, and slightly firmer front/rear tire lateral grip (`0.66` / `0.52`).
- **Authentic Halo CE King of the Hill Graphics & Dedicated CTF/KotH AI Bots:** Replaced the placeholder solid cylinder hill wall with Bungie's genuine retail Xbox `scenery\hilltop\bitmaps\hilltop` glowing golden Forerunner notched-shield & chevron holographic markers (`128×96` sprite cooked into `packs/ui/hud.hpak` with zero extra RAM/VRAM and procedural notched-shield fallback for older packs), tiled cleanly around every edge of the exact retail convex-hull polygon at `0.78 wu` height (re-run Setup to refresh `packs/ui/hud.hpak`). Added a shared objective AI tactical planner (`mp_objective_bot_plan`) for both Local Practice (`ai.rs`) and Online `--bot-backfill` (`multiplayer.rs`): CTF bots split attacker/defender roles, sprint home without detouring when carrying the flag, immediately touch-return dropped friendly flags, focus-fire & intercept enemy flag carriers, and escort friendly carriers; KotH bots push onto the active hill along navmesh while shooting on the move, stay anchored inside the hill polygon while fighting attackers, prioritize enemies inside the hill, and rotate immediately when the hill moves. Also moved `BIPED_POSE_CACHE` from `.data` to `.bss` in `models.rs` (`-70 KB` PRX disk size).
- **Authentic Retail Xbox First-Person CTF Flag Viewmodel (`weapons\flag\fp\fp`) & Dropped-Flag Parity:** Replaced the placeholder FP flag quads with Bungie's genuine retail Xbox `weapons\flag\fp\fp` brushed-steel flagpole & 38-node Cyborg armored left arm/hand (`wid = 8`, 1,852 tris, 5 `antr` clips including `ready` pull-up & `melee` bash, live team/armor color tinting, and clean Halo CE flag-carrier HUD hiding top-left weapon ammo & crosshair — re-run Setup to refresh `packs/ui/fp_weapons.hpak`). Hardened upright dropped-flag ground snapping (`24 wu` drop raycast + out-of-bounds auto-return), on-foot defender touch-return parity, pulsing ground drop-spot beacon ring, and live `[DROP Xs]` countdown seconds in the CTF HUD ticker.
- Hardened respawn & Join-in-Progress anti-spawn-trap scoring across Online Dedicated and Local Practice (`rated_safe` + `spawn_hazard_weight`): avoids active explosive projectiles (`FragGrenade`, `PlasmaGrenade`, `Rocket`, `FuelRod`), speeding/overlapping vehicles, and direct enemy line-of-sight on tight arenas (plus uses all 8 starts in Local Practice FFA/KotH).
- Added comprehensive Pre-Beta automated verification suite covering 165 ms RTT + 4% packet-loss combat/powerup/vehicle sync, 6-map × 6-player JIP/disconnect/bot-backfill rotation with MTU (`<= 1,200 B`) & tick-headroom (`~0.10 ms` avg, `< 0.6 ms` max vs `33 ms`) assertions, and all-6-map AI pathfinding (`wall_crossings == 0`, zero stalls, fair finite Rocket ammo).
- Added a 3-second pre-match countdown (`MATCH STARTS IN 3..2..1`) to Local Practice matching Online Multiplayer — freezes both the player and AI bots at spawn until `GO!` while playing the authentic Halo CE respawn countdown and spawn sounds.
- Tightened `halo-server` per-client lobby chat spam throttle from `800 ms` to `2000 ms` (1 message per 2 seconds).
- Updated `README.md` and `docs/HOW_TO_BUILD.md` for the simplified `--cook-only` + prebuilt `EBOOT.PBP` setup flow, Chill Out map requirement, PSP-2000/3000 (`ms0:`), PSP Go (`ef0:`), CategoryLite, and `--banlist` flag.
- Replaced a live VPS IP literal in `deploy/monitoring/test_halo_metrics_agent.py` with RFC 5737 documentation IP `198.51.100.10`.
---

## [ALPHA 1.1.0] — 2026-12-21
*Tag: `alpha-v1.1.0` | `SIMULATION_REVISION = 16` (breaking wire/sim cut)*

### Bug fixes:
- Dedicated servers retain the correct callsign on disconnect and clear map votes when a player leaves. No wire or simulation revision change.
- Dedicated matches now keep the final score if players leave the scoreboard or their result confirmations are lost. No wire or simulation revision change.
- Servers that miss a refresh stay visible but cannot be joined until they reply. Delayed replies no longer reopen full or locked rooms. No protocol change.
- Dedicated matches now wait for a clear respawn point. A mid-match join with no safe start returns to the lobby. Replacing a bot clears its vehicle assignment, idle timer and hit history. No wire format or simulation revision bump.
- Fixed asset, save, and config path resolution for **CategoryLite subfolders** (`CAT_*/HALO/`), **PSP Go `ef0:` internal storage**, renamed install folders, and **ARK-4 worker-thread CWD (`0x8002032C`)** via dynamic `EBOOT.PBP`-relative paths (`a9c0788`, `crates/halo-psp/src/paths.rs`).
- Fixed **Active Camo** HUD box glitch (`CAMO` text drawn after `end_hud_atlas()`), remote 3P stealth opacity (`18/255` alpha + hidden shield shell), enemy radar/reticle nametag hiding, and AI bot sightline stealth checks (`2441f47`).
- Fixed **M90 Shotgun** reload animation to match authentic Halo CE shell-by-shell reloading (`enter` → per-shell loop with `+1` ammo & SFX → `exit-full`/`exit-empty` pump, plus instant shoot-to-cancel) (`459fd7b`).
- Fixed **Player Profile 3D Spartan preview** not rendering by replacing broken `rust-psp` `sceGumLookAt` with a manual right-handed look-at matrix (`b201d01`).
- Fixed **Chill Out AI bot pathfinding** across multi-tier balconies and ramps (eliminated infinite sliver-node ping-pong oscillation, unlocked bidirectional Top Sniper ↔ Upper East and NE ramp traversal, prevented stacked-floor vertical stalls and cross-floor teammate shoving, and stopped bots from chasing unreachable teleporter-only pickups). No wire format change (bundled in `SIMULATION_REVISION = 16`).

### New features:
- **New Map — Chill Out (`chillout.map`, `mission_id = 13`):** 4th multiplayer map across Local Practice, Ad Hoc, Online Server Browser, Map Voting, and Setup Wizard — 25 retail Slayer starts, 28 retail pickups, all 3 one-way Covenant teleporters, Covenant interior lighting, and retail thumbnail (`4dd5b22`).
- **Lobby chat:** 8 quick presets + custom PSP OSK text with broadcast deduplication (`afbb399`).
- **International UTF-8 text & PSP PGF font rendering:** CJK, Hangul, Cyrillic, and Latin accents in chat, player profiles, and OSK (`dfb0264`, `crates/halo-psp/src/pgf_font.rs`).
- **Grafana Cloud Free monitoring stack:** lightweight collector (~14 MB RAM, outbound HTTPS push only), HDIR v1 UDP probes, host/Docker metrics, regional join/match stats, dashboard JSON, and alert rules live on `halo-us-east` & `halo-eu-west` (`deploy/monitoring/`, `deploy/ansible/roles/grafana_agent/`, uncommitted).
- **Spartan Helmet Customization (8 Helmets):** Added selectable helmets in **Player Profile** (`MARK V` stock Halo CE default + 7 custom low-poly Halo 3-inspired silhouettes: `MARK VI`, `RECON`, `EVA`, `ODST`, `CQB`, `SECURITY`, `SCOUT`) with live 3D Spartan preview, armor color CLUT tinting, active camo support, backwards-compatible `PROFILE.BIN` persistence (byte 19), and full multiplayer wire sync across Lobby/Arena/JIP (`PlayerProfile` 14-byte wire format; note: wire-breaking with `ALPHA 1.0.0`, keep bundled in `SIMULATION_REVISION` cut before deploy).
- **In-Game New Version Notifications:** Server Browser, Online Lobby, and post-match Lobby return now immediately check for new GitHub Releases via the server directory and display a non-intrusive `NEW VERSION <X> OUT!` (or `UPDATE REQUIRED`) banner without modifying or overwriting `EBOOT.PBP`.
- **Automated Release Pipeline (`tools/release.py` & `.github/workflows/release.yml`):** Guarded tag-driven release cutter, automated CI cross-builds (`EBOOT.PBP` + Linux server binaries + `SHA256SUMS.txt`), sanitized 3-section GitHub Release publishing, and optional Discord announcement webhook.

### Improvements:
- Calibrated **M90 Shotgun** ballistics to Halo CE specs: 15 pellets, 10° spread, 1-shot CQB at ~4–5 m, 2–3 shots at ~5–10 m, progressive falloff beyond (`3122d4a`).
- Hardened multiplayer server browser, Wi-Fi/DNS lifecycle, and dedicated server/directory resilience (`793623d`).
- Added explicit version-required notices (e.g., `ALPHA 1.0.1 REQUIRED`) across lobby UI and admission protocol (`afbb399`).
- Dropped redundant `US-EAST`/`EU-WEST` prefixes from server titles in Ansible config (pending deploy with `ALPHA 1.0.1`).
- Updated dedicated-server multiplayer UI wording so provided dedicated servers never refer to a player "host" (e.g., `CONTACTING SERVER`, `WAITING FOR SERVER REPLY`, `MATCH AUTO-STARTS WHEN READY`, `LEAVE SERVER?` / `DISCONNECT FROM THIS SERVER?`, `SERVER TIMED OUT`, `SERVER UNREACHABLE`), while keeping host terminology for player-hosted Ad Hoc / Relay custom rooms.
---

## [ALPHA 1.0.1] — 2026-12-21
*Tag: `alpha-v1.0.1` (`841b293`) | `SIMULATION_REVISION = 15` (breaking vs `ALPHA 1.0.0`)*

### Bug fixes:
- *(none separate from netcode hardening below)*

### New features:
- **CP-1:** M90 Shotgun + Active Camo and Overshield pickups in multiplayer (`76d2f70`).
- **CP-2 / CP-3:** Multiplayer blood effects, hitmarkers, 3-line weapon kill feed, medals, and announcer callouts (`e83db2c`).
- **CP-5:** Authoritative Blood Gulch Warthog & Ghost vehicles with compact `<=1200B` network sync (`2f98153`).
- **CP-6:** Live rotating 3D Spartan preview in Player Profile with real-time CLUT armor tint (`169866e`).
- **Hang 'Em High** lobby enabled on UDP `27402` with 3-map rotation (`d553e00`).
- One-command `install-tools.sh` for macOS, Linux, and WSL2 build prerequisites (`0069012`).

### Improvements:
- **CP-4:** Lag-compensation rewind widened to 200 ms with live RTT, 25s lobby auto-start, and 60s lobby AFK kick (`44b404a`).
- Clarified incompatible server status message as **`GAME UPDATE REQUIRED`** (`841b293`).

---

## [ALPHA 1.0.0] — 2026-12-20
*Tag: `alpha-v1.0.0` (`820f54e`) | `SIMULATION_REVISION = 14`*

### Bug fixes:
- Zeroed `PackPropModel` padding bytes so `props.hpak` cooks deterministically (`820f54e`).

### New features:
- Closed multiplayer beta baseline with `halo-server`, `halo-directory` (HDIR v1), Ansible provisioning (`site.yml` / `deploy.yml`), and multi-region lobbies (`halo-us-east`, `halo-eu-west`).
- Non-blocking PSP DNS resolution defaulting to `master.pocketce.win` with `master_cache.txt` fallback (`b7fbcf2`).
- Zero-dependency web setup GUI (`setup.sh` / `Setup Halo Handheld.command`) with auto-detection for Xbox `.map` extraction.
- Structured `[STATS]` event logging and `deploy/server_stats.py` summary tool (`145944c`).

### Improvements:
- Split Controls into Settings submenu and reordered Server Browser to #2 (`c4666de`).
- Added ARK-4/WPA2 system requirements and OS-specific install instructions (`59dd567`).
