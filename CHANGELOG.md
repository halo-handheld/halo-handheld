# Changelog — Halo Handheld (`halo-psp-port`)

Persistent cache of changes across version increments. Keep new work under **`## [Unreleased]`** using these exact sections:

- `### Bug fixes:`
- `### New features:`
- `### Improvements:`

Roll `## [Unreleased]` into a stamped version section whenever cutting a release with `python3 tools/bump_version.py`.
For **Discord / public announcements**, use the same 3-section template and omit all Ansible, deployment, monitoring/Grafana, VPS hostnames/IPs, internal paths, and other sensitive/infra-only info.

---

## [Unreleased]
*Target next cut: `ALPHA 1.2.0` (`SIMULATION_REVISION = 18`, breaking wire/sim cut — staged locally for playtesting, not yet tagged or published)*

### Bug fixes:
- Fixed Banshee texture/material, articulated canopy & rudder animations, glows, and wingtip after-trails across Local Practice and Online Multiplayer (zero wire changes; re-cook `bloodgulch` via Setup to refresh `shared.hpak` for full 4-part articulation & baked `banshee multi` finish — backwards-compatible with older packs): enforced `sceGuTexScale(32.0, 32.0)` on near-clipped vehicle paths (`draw_model_clipped` / `draw_model_clipped_basis`), baked retail `banshee multi` metallic violet sheen + cyan/magenta self-illumination into the 256×256 Banshee texture with Covenant purple environment-map reflection, split `vehicles\banshee\banshee` into all 4 retail articulated nodes (`frame hull`, `frame cab` smoothly closing `-26.5°` over 22 frames when piloted and opening when parked, and `frame left/right rudder` pivoting `±30°` synced via `steer_angle`), tucked the pilot snugly inside the closed cockpit, and added additive wingtip pod glows, front wing lights, under-hull antigravity exhaust bloom + plasma wisps, moving canopy beacon, and continuous twin luminous wingtip contrail ribbons.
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
- **Main Menu Splash Banner (`Open Multiplayer Beta!`):** Added a Minecraft-inspired tilted, rhythmically pulsing Halo-aesthetic splash banner beside the `HALO HANDHELD` title logo using Bungie's `ui\large_ui` (Handel Gothic) font with a metallic MJOLNIR Visor Gold vertical gradient, periodic specular sheen sweep, breathing additive energy-shield aura, and deep-cobalt drop shadow (zero wire or pack changes), and centered the main menu panel beneath the logo so all rows fit cleanly inside the glass frame.
- **Heavy Vehicles on Blood Gulch — Banshee & M808B Scorpion Tank (Wave 4):** Expanded Blood Gulch to all 8 retail MP vehicles (2 Warthogs, 2 Ghosts, 2 Scorpions, 2 Banshees) across Local Practice and Online Multiplayer — genuine retail Xbox `scorpion_mp` (3-pass articulated hull, 360° turret, and elevating 90mm cannon, 4-corner terrain conforming, `[R]` 90mm explosive shell with 3.5s reload, `[L]` coaxial 7.62mm MG, and 2 tread passenger seats) and genuine retail Xbox `banshee` (3D flight, boost surge, hover air-brake stall, aerodynamic bank roll, twin wingtip plasma cannons, `[L]` emerald Fuel Rod Mortar, and anti-ceiling clamp) packed cleanly inside `<= 1,200 B` 6-player `ArenaSnapshot`s (`1,198 B` worst-case; requires `a30.map` alongside `bloodgulch.map` when cooking).
- **Objective Modes — Capture the Flag & King of the Hill (All 6 MP Maps):** Added full CTF (`3`/`5`/`10` captures, retail Xbox `scnr.netgame_flags` Red/Blue bases, pickup/carry/authentic Halo CE 2-hit front & 1-hit backsmack flag melee/weapon-swap drop/30s auto-return, upright floor-snapped drops, friendly touch return, 3D waving cloth flag poles & genuine retail Xbox first-person flag rig) and King of the Hill (`60`/`120`/`180` secs, retail hill zones across all 6 maps, 60s moving hill rotations, uncontested/contested scoring, 3D glowing perimeter hill wall) across Local Practice, Ad Hoc, Online Server Browser, `halo-server --mode ctf|koth`, AI objective pathfinding, 3D-projected HUD waypoints, authentic Bungie CTF/KotH HUD badges, and all 12 retail Xbox Jeff Steitzer announcer voice clips — packed cleanly inside `<= 1,200 B` 6-player `ArenaSnapshot`s (`1,192 B` worst-case).
- **Preset Slayer Variants (`CLASSIC`, `SHOTTY SNIPERS`, `ROCKETS`, `PISTOLS ONLY`, `SWAT`):** Added 4 curated Slayer variants alongside Classic across Local Practice, Ad Hoc Match Rules, Online Server Browser, Lobby Top Bar, and `halo-server --variant` (wire-packed cleanly in the high nibble of `Rules` byte `1` and `directory::Info` byte `20`, zero extra wire bytes). Includes authentic starting loadouts, stripped weapon pickups for preset variants, and SWAT zero-shield / zero-radar / zero-grenade 1-shot headshot rules.
- **New Maps — Wizard (`wizard.map`, `mission_id = 14`) & Damnation (`damnation.map`, `mission_id = 15`):** Expanded multiplayer rotation from 4 → 6 maps across Local Practice, Ad Hoc, Online Server Browser, Map Voting, and Setup Wizard — Wizard includes all 16 retail Slayer starts, all 4 retail symmetrical teleporters, and retail `mp_map_grafix` thumbnail; Damnation includes all 30 retail Slayer starts, both retail Lower↔Top teleporters, 26 retail pickups, multi-tier AI pathing, and retail thumbnail (`Message::Hello` grows from 38 → 46 bytes for 6 map digests).
- Player Options groups Callsign, Player Stats and Customize Armor. Multiplayer profiles now support independent slim shoulder pads, three additional helmets and two accent colors. Custom chest plates are disabled. The preview zooms in while editing armor. Existing profiles keep their original gear. Clients and servers need matching revision 18 builds.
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
- Removed the duplicate torso from all nine experimental chest options. Only the individual accessories attach to the stock Spartan. Chest customization remains disabled by default.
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
