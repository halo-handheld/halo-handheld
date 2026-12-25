# Halo Handheld PSP · Multiplayer Next Phases & Global Server Discovery Plan

> **Baseline on `main` (`84f7038`, frozen `ALPHA 1.0.0`, `SIMULATION_REVISION = 14`)**
> Companion to [dedicated-online-plan.md](dedicated-online-plan.md) and [public-server-hosting-plan.md](public-server-hosting-plan.md).

---

## Multiplayer goals and release plan

**Goal.** Players on PSP and PPSSPP can find a server, play a bot-free 1v1 or a six-player match, review the results, vote on the next map and keep playing together without reconnecting. Preserve the feel of Halo CE combat and aim for a stable 30 FPS on physical PSP hardware.

**Current checkpoint.** **Phase 3A code complete (`MP-3A.01`–`MP-3A.05`) & deployed to Linode (`41dffe2`)** with 3-map `--rotation` playlists on both lobbies. **Phase 6** (emblem selector/preview in `profile.bin` + `Start → Quick Chat` presets) is implemented and unit-tested. `MP-3A.06` (repeated rematches on physical PSP hardware) remains pending. Next code phase: **Phase 3C** (combat/vehicle parity) or **Phase 5** (CTF/KotH/Oddball).

1. **Phase 3A — Lobbies and rematches.** Add team switching and balancing for 1v1, 2v2 and 3v3. Then add a post-game carnage report, keep players and teams together across map changes, introduce voting with automatic rotation, and warn idle players before freeing their seats. Test repeated rematches on PSP and PPSSPP.
2. **Phase 3B — Directory domain and DNS.** Before the first public build, configure a stable directory hostname. Test a hosting move without replacing the EBOOT, cached fallback during DNS outages, manual IP entry and the discovery off switch.
3. **Phase 3C — Combat and vehicles.** Check hit registration, pickups, grenades and spawn safety under real network delays. Synchronize Warthogs and Ghosts on Blood Gulch, including passengers, damage and late joins.
4. **Phase 4 — Public release.** Add server protections, monitoring and moderation. Require a clean 72-hour test with physical PSPs on separate networks before public distribution.
5. **Phase 5 — Three new modes.** Start with Capture the Flag on Blood Gulch, then King of the Hill and Oddball. Evaluate additional maps separately.
6. **Phase 6 — Profiles and communication.** Expand existing callsigns and armor colors with emblem selection and previews. Put preset Quick Chat messages under Start → Quick Chat so gameplay controls stay unchanged.

**Later.** Password-protected servers, lowest-ping Quick Join, custom games, friends lists and recent players.

**Outside this plan.** Warm-up mode and cross-platform development for other handhelds.

**Working approach.** Keep each checkpoint small enough to test, document and commit independently. Record what passed in PPSSPP and what still needs physical PSP testing.

## 1. What Is Already Shipped on `main`

- **Dual Native Networking (Zero `atpro.prx` / Full 64 MB RAM):**
  - Offline 1v1 PSP ↔ PSP **Ad Hoc** (`HOST AD HOC` / `JOIN AD HOC`)
  - Online 2–6 player authoritative headless **`halo-server`** (FFA Slayer & 3v3 Team Slayer across **Battle Creek**, **Blood Gulch**, and **Hang 'Em High**)
- **Netcode & Combat Parity:**
  - 30 Hz authoritative server simulation, 15 Hz `<= 1,200 B` UDP snapshots, client-side prediction & reconciliation, remote interpolation, automatic latency lead recovery, and server-side hit rewind up to 133 ms
- **Lobby, Identity, Versioning & Mid-Match Polish:**
  - **5-second pre-load lobby countdown** (`--countdown-secs 5`), staying open in discovery and cancelling immediately if a player joins, unreadies, or leaves
  - **Frozen `ALPHA 1.0.0` version stamp** on Main Menu + protocol-gated `Message::RejectVersion` telling outdated clients the exact required version (`OUT OF DATE - UPDATE TO ALPHA 1.0.1`)
  - **Color-coded live per-player ping** (`XXms` Green `<= 80 ms`, Yellow `81–160 ms`, Red `> 160 ms`, cyan `BOT`, `LEFT`) on `HOLD SELECT` scoreboard
  - **Option C mid-match leave handling**: Halo 2/3 classic default (continue as long as 2+ FFA humans or both teams have 1+ player) + optional `--bot-backfill` (navmesh-guided AI Spartan takes over until a human joins) + live HUD notices (`<NAME> LEFT THE GAME`, `<NAME> LEFT - BOT JOINED`, `<NAME> JOINED THE GAME`)
  - **Full Join-in-Progress (JIP)**: rooms stay open until within 2 kills of score limit; late joiners load independently without pausing active players and spawn straight into open or bot-backfilled seats with live mid-match roster/callsign sync
  - **Player Profile**: custom callsign and default FFA armor color reflected across lobbies, 3D head nametags, kill feed, and scoreboards

---

## 2. Real-Hardware Field Note (Hotspot & Guest Wi-Fi Behavior)

From real PSP `mp_trace.txt` testing on iPhone Personal Hotspot (`198.51.100.4` → Mac `198.51.100.3:27400`):
- **Why hotspot laptop-hosting can be fickle:** iOS frequently sleeps/throttles direct client-to-client UDP between two devices on the same Personal Hotspot (and reassigns DHCP IPs when the phone locks). Additionally, `inet apctl already GotIp (warm reuse)` can hold onto a stale hotspot association across network drops.
- **Why moving `halo-server` to a public VPS fixes local Wi-Fi headaches:** When the server sits on a public IPv4 address, PSPs only open **outbound internet UDP** connections (never LAN client-to-client). **Guest 2.4 GHz Wi-Fi Wi-Fi works cleanly** (client isolation only blocks LAN-to-LAN), and phone hotspots are much more reliable outbound.

---

## 3. Global Server Discovery Architecture (`halo-directory`)

### Current implementation

[Run the browser locally or disable discovery](dedicated-server.md#server-browser). Discovery is enabled by default. No public directory is hardcoded. The portable UDP client uses bounded storage. A single list packet holds 16 servers in 574 bytes. Query and probe requests are padded so a response fits within the size of the request.

### Three-Tier Discovery Flow

```text
  [halo-server: US-EAST]  ── 15s UDP heartbeat ──┐
  [halo-server: EU-WEST]  ── 15s UDP heartbeat ──┼──► [halo-directory] (Master Server)
  [halo-server: Baremetal] ─ 15s UDP heartbeat ──┘       master.yourdomain.com:27450
                                                               ▲
                                               1. UDP Query    │ (returns live server list + regions)
                                                               │
                                                      [PSP / PPSSPP]
                                                       │          │
                   2. Direct UDP ProbePing (per row) ──┘          └── 2b. LAN Broadcast (255.255.255.255:27400)
                      (live ms: 28ms, 74ms, 118ms)                        (auto-discovers local Mac/PC servers!)
```

### Server Self-Registration (Cloud VPS, Baremetal, or Cloud VPN)
Use `--master` to register a game server. Replace the example hostname with your own directory address.

```bash
./target/release/halo-server \
  --bind 0.0.0.0:27400 \
  --name "NYC SLAYER #1" \
  --region us-east \
  --map beavercreek \
  --max-players 6 \
  --master master.yourdomain.com:27450
```

- The directory records the source IPv4 address and port. A new 64-bit challenge must be answered from that endpoint for each registration. The directory never accepts a client-supplied address override.
- Heartbeats run every 15 seconds and verified listings expire after 45 seconds. A direct probe updates availability, map, mode, players, version and simulation revision before selection. The server uses the same opening rules as the room list.
- The PSP reads an IPv4 endpoint from `master.txt`. A server can resolve its configured directory hostname at startup. Public hosting, client DNS and listing access controls remain future work.

### 480×272 PSP Server Browser UI

```text
SERVER BROWSER
SERVER             REGION   MAP            PLR   PING MS
> EAST COAST       US-EAST  BATTLE CREEK   0/6        25
  PACIFIC TEAM     US-WEST  BLOOD GULCH    0/6        25
  EURO CLASSIC     EU-WEST  HANG EM HIGH   0/6    UPDATE

ALL             SLAYER          [X] JOIN LOBBY
[TRIANGLE] FILTER    [R] FAVORITE    [SQUARE] REFRESH
[SELECT] DIRECT IP   [O] BACK           127.0.0.1:27401
```

- The PSP sends a 43-byte UDP probe to each listed server. Round-trip time is green up to 80 ms, yellow up to 160 ms and red above that.
- A newer required version or an incompatible simulation revision shows `UPDATE` and prevents selection.
- Select returns to the existing IP, port and Wi-Fi profile editor.

### Budget Hosting Cost
- **`halo-directory` costs \$0 extra:** It uses ~10 KB RAM and <0.1% CPU — run it as a second `systemd` service right alongside your first `halo-server` on the same **\$4–\$5/month VPS** (Akamai Nanode 1 GB Newark, Hetzner, DigitalOcean, or Oracle Always Free). One 1-vCPU / 1 GB VM can host `halo-directory` plus 3–4 concurrent 6-player `halo-server` rooms.
- **Domain:** ~\$10/year (Cloudflare Registrar / Porkbun) or **\$0** via DuckDNS during Alpha.

---

## 4. Phased Implementation Roadmap

### Phase 1 · Cloud VPS Pilot & Wi-Fi Reconnect Resilience
- [x] **Warm Wi-Fi stale-link recovery** reconnects once on the same profile if a reused link fails during discovery. [Repeatable PPSSPP check](dedicated-server.md#check-discovery-recovery) covers recovery and stale room expiry. Physical PSP verification remains open.
- [ ] **Linux x86-64 release build & packaging** of `halo-server` + `systemd` unit + UFW firewall (UDP `27400` only) on a \$5/month `us-east` VPS (see [public-server-hosting-plan.md](public-server-hosting-plan.md)).
- [ ] **Real-hardware cross-network soak:** Test PSP #1 on Guest 2.4 GHz Wi-Fi + PSP #2 on phone hotspot + PPSSPP on Mac in live 3-player matches (verify 30 FPS, hit-reg, pings, JIP, rematch, and reboot recovery).

### Phase 2 · Global Server Discovery (`halo-directory` + Server Browser)
- [x] Shared `HDIR` protocol and portable scan state in `crates/halo-net`.
- [x] `halo-directory` binary in the `halo-server` package with bounded listings, endpoint challenges and expiry.
- [x] Game server registration, direct probes, LAN replies, names and regions. Build and runtime switches preserve Direct IP.
- [x] PSP browser with live ping, version and map checks, favorites, region filter and Direct IP fallback.
- [x] Local PPSSPP check with three regions and a fourth direct-only server. Run `python3 tools/dev.py pair directory-check`.
- [ ] Test real PSP LAN broadcast and cross-network play. Decide on registration controls before public rollout. Track the directory domain and client DNS in [Phase 3B](#phase-3b-directory-domain-and-dns).

### Phase 3 · Online Arena Gameplay Completeness
- [x] **Real player callsigns in MP kill feed & personal kill/death banners** (fixed in `crates/halo-psp/src/hud.rs` & `crates/halo-sim/src/multiplayer/network.rs` — replaces hardcoded `Master Chief` / `Host` / `Guest` / bot names with actual Player Profile callsigns across Local Practice, Ad Hoc, and Dedicated Arena).
### Phase 3A · Lobbies and rematches

- [x] **MP-3A.01 · Lobby counts.** Show the server's ready count in dedicated lobbies and the Red and Blue player counts in Team Slayer. Verify with `python3 tools/dev.py pair server-check --team --port 27418` after `pair build`.
- [ ] **MP-3A.01 · Team switching.** Add Switch Team to the Team Slayer lobby. Show the resulting teams before ready-up, prevent overfilled teams, and test 1v1, 2v2 and 3v3. Keep a two-person match playable without bots.
- [ ] **MP-3A.02 · Post-game report.** Show the winner, team totals, kills and deaths. Add assists and accuracy once the server can supply reliable counts. Check that each player sees the same final scores.
- [ ] **MP-3A.03 · Keep the group together through map changes.** Extend the existing return-to-lobby flow. Keep connected players, callsigns and team choices when the next map loads. Reset scores and readiness. Verify a full round on Battle Creek followed by Blood Gulch without returning to the browser. If a map is missing, keep the group in the lobby and offer a compatible map.
- [ ] **MP-3A.04 · Map voting.** Offer installed maps with thumbnails and a replay choice. Use the server rotation when nobody votes or a vote ties. Test a player leaving mid-vote.
- [ ] **MP-3A.05 · Idle seats.** Warn idle players before releasing a seat after roughly 90 seconds of inactivity. Exclude loading and post-game screens.
- [ ] **MP-3A.06 · PSP playtest.** Run the full report, vote, load and rematch sequence on PSP and PPSSPP. Check memory use and frame pacing across repeated map changes.

### Phase 3B Directory domain and DNS

**Required before the first public multiplayer build.** Private tests can continue with numeric IPv4 addresses. Players should be able to find the directory after a hosting move without installing another EBOOT or editing a file.

- [ ] **3B.1 · Choose the domain.** Register a domain or use one already owned. Point a stable hostname such as `master.example.com` at the directory’s public IPv4 address with a DNS A record. Document the owner, renewal and rollback steps. The example is a placeholder.
- [ ] **3B.2 · Add portable resolution.** Keep hostname, port, timeout and retry logic in `halo-net`. Implement non-blocking resolution on PSP and test it in PPSSPP. Keep navigation and cancellation responsive while DNS is slow.
- [ ] **3B.3 · Configure discovery.** Ship the chosen hostname and UDP port `27450` as the default. Let `master.txt` override it with a hostname or numeric IPv4 and port. Preserve Direct IP and LAN discovery during DNS outages. With discovery disabled, hide the browser and send no discovery DNS queries or probes.
- [ ] **3B.4 · Handle outages and moves.** Respect DNS TTLs. Cache the last verified directory address per hostname and port for a bounded fallback period. Retry DNS after expiry and after a failed connection. Have long-running game servers re-resolve `--master` so heartbeats follow a directory move.
- [ ] **3B.5 · Prove migration and rollback.** On a physical PSP and PPSSPP on separate networks, start with no `master.txt`, discover a laptop-hosted game, confirm a live ping and join. Move the DNS record to a second directory, wait for the TTL to expire and repeat with the same clients and running game server. Switch back and verify recovery. Test a cold DNS failure, cached fallback, expired cache, manual override and discovery off. Record results before Phase 4 sign-off.

### Phase 3C · Combat and vehicles

- [ ] Check hit registration, weapon pickups, grenade timing, respawns and spawn safety under latency and packet loss.
- [ ] Synchronize Warthogs and Ghosts on Blood Gulch. Test seat changes, passengers, damage and late joins while keeping snapshots within 1,200 bytes.

### Phase 4 · Public Launch Security, Ops & Beta (`BETA 1.0.0`) Release Plan

#### Release Gates (Required Before Cutting `BETA 1.0.0` & Flipping Repo Public)
- [ ] **Public Repo & Legal Hygiene Audit (Before Flipping Repo Public):**
  - [x] Double-check entire git history has **zero** retail Halo `.map` / `.hpak` / `.hbnk` assets or retail textures/audio (verified across all 340 paths; largest blob is `crates/halo-sim/src/lib.rs`, 654 KB).
  - [x] Double-check current tree & git history for leaked tokens, SSH keys, or ignored secrets (`secrets.yml`, `inventory.ini`, `host_vars/` absent; zero real tokens). Replaced remaining live IP literal in `test_halo_metrics_agent.py` with `198.51.100.10`. *(Note: `<US_EAST_IP>` appears in 5 older commits if you wish to filter history before going public.)*
  - [x] Update public `README.md` / `docs/HOW_TO_BUILD.md` for legal local map cooking (including simplified `--cook-only` + prebuilt `EBOOT.PBP` flow, Chill Out, `ms0:` / `ef0:` / CategoryLite, and PPSSPP).
  - [ ] Flip `halo-handheld/halo-handheld` public once ready (explicit maintainer action).
- [x] **Lightweight Public-Lobby Anti-Abuse:**
  - [x] **Chat spam throttle:** Tightened per-client lobby chat cooldown from `800 ms` to `2000 ms` (`CHAT_COOLDOWN_MS`) in `halo-server`.
  - [x] **Basic IP blocklist / kick:** Added hot-reloadable `--banlist <path>` file support in `halo-server` (auto-reloads on mtime/size change every 1s, drops packets from banned IPs, and immediately disconnects newly banned connected clients).
- [ ] **Verify Stable Directory Hostname (`DEFAULT_MASTER_HOST`) & Map Rotations:**
  - [x] Confirmed `DEFAULT_MASTER_HOST` (`master.pocketce.win`) resolves live (`<US_EAST_IP>`), answers HDIR `Query` (7 servers listed) & `VersionQuery` (`ALPHA 1.1.0`), and `browser.rs` implements cold-DNS + `master_cache.txt` fallback cleanly. *(Final physical-PSP cold-DNS check remains part of hardware soak test.)*
  - [x] **Chill Out** (`chillout`) confirmed in live Ansible server map rotations (`group_vars/all.yml` + `host_vars/halo-eu-west.yml`) across all 3 rotations.
- [x] **Operator Monitoring & Release Pipeline:**
  - Grafana Cloud Free metrics + alerts live across US-EAST & EU-WEST, `halo-directory` challenge auth + per-IP rate limiting, guarded `tools/release.py`, tag-triggered `.github/workflows/release.yml`, and notify-only in-game `NEW VERSION` banners (Server Browser, Lobby, and Post-Match Lobby Return).
- [ ] **Real-PSP Multi-Round & 48–72h Soak Test (`MP-3A.06`):**
  - Play 5+ back-to-back matches across map rotations (`Battle Creek → Blood Gulch → Hang 'Em High → Chill Out`), JIP, Warthogs/Ghosts, and custom helmets on physical PSPs across separate networks; verify clean 48–72h server uptime in Grafana with zero leaks/restarts.

#### `BETA 1.0.0` Feature & Content Master Scope (Waves 1–4)

##### Wave 1 · Quality of Life + Addiction / Juice (`ALPHA 1.2.0` — Staged Locally for Playtest)
- [x] **Quick Join** — One-button join into the busiest open compatible server (`[L]` in Server Browser, `[SQUARE]` on Multiplayer Home).
- [x] **Vote-to-Kick** — Majority lobby vote (`>= active/2 + 1`, 3+ players) + 60s IP rejoin cooldown + live `[SERVER]` chat broadcast, complementing `--banlist`.
- [x] **Expanded Lobby Quick-Chat** — Expanded from 8 → 14 presets (`GG!`, `NICE SHOT!`, `FLAG!`, `REMATCH?`, `WAIT 1 MIN`, `SWITCH TEAMS?`, etc.) with scrollable 2-column picker.
- [x] **3-Tier Hitmarkers + Authentic Halo CE Audio** — Standard hit / shield-break / crimson double-spoke kill reticle ticks backed by authentic Halo CE sounds (`ui/cursor`, `ShieldPopExt`, `ui/forward`), plus authentic Halo CE respawn & match countdown audio (`sound\sfx\ui\countdown_for_respawn` & `sound\sfx\ui\player_respawn`).
- [x] **5 New Medals** — `FIRST STRIKE`, `HEADSHOT`, `STICKY`, `BACKSMACK`, `SPLATTER` (18×18 octagonal HUD badges, banners, authentic `ui/hill_move` chime across Local Practice & Online MP).
- [x] **Visor Color Picker** — 6 selectable polarized visor tints (`GOLD`, `SILVER`, `CYAN`, `CRIMSON`, `EMERALD`, `COBALT`) in Player Profile across all 8 helmets (live 3D Preview + 3P gameplay + `PROFILE.BIN` + wire sync).
- [x] **Career Stats (`STATS.BIN`)** — Locally persisted Kills, Deaths, K/D, Wins, Matches, Best Spree, Favorite Weapon, and per-weapon kill breakdown in Player Profile (compact bar + `[SQUARE]` full Career Stats view).
- [x] **Post-Match MVP Accolades** — Unique carnage badges (`MVP`, `SHARPSHOOTER`, `DEMOLITION`, `ASSASSIN`, `ROADKILL`, `UNSTOPPABLE`, `SURVIVOR`, `PACIFIST`) displayed on the Post-Game Carnage Report.

##### Wave 2 · Maps & Mode Variety
- [x] **New Map — Wizard (`wizard.map`)** — 5th multiplayer map (tight symmetrical arena + 4 corner teleporters) across Local Practice, Ad Hoc, Online Server Browser, Map Voting, and Setup Wizard.
- [x] **New Map — Damnation (`damnation.map`)** — 6th multiplayer map (multi-tier Covenant shrine, expands rotation from 4 → 6 maps).
- [x] **Preset Slayer Variants** — `SHOTTY SNIPERS`, `ROCKETS`, `PISTOLS ONLY`, `SWAT` (server-side `--variant` loadout presets, stripped weapon pickups, SWAT zero-shield/zero-radar/1-shot headshot rules, and Local Practice / Lobby / Server Browser labels).

##### Wave 3 · Objective Modes
- [x] **Capture the Flag (All 6 MP Maps incl. Blood Gulch)** — Retail Xbox `scnr.netgame_flags` Red/Blue bases, flag pickup, 1-hit flag melee bash, drop/30s auto-return, friendly return, 3D waving flag poles + 1P flag viewmodel, 3D HUD waypoints & carrier prompt, team capture scoring, AI objective pathing, `halo-server --mode ctf`, and authentic Halo CE Jeff Steitzer CTF announcer callouts.
- [x] **King of the Hill (All 6 MP Maps)** — Retail hill zones across all 6 maps, uncontested scoring, contested pause, 60s moving hill rotations, 3D glowing perimeter hill wall, 3D HUD hill waypoint/ticker/scoreboard, AI hill pathing, `halo-server --mode koth`, and authentic Halo CE Jeff Steitzer KotH announcer callouts.

##### Wave 4 · Heavy Vehicles (Blood Gulch)
- [x] **Banshee (`banshee`)** — Genuine retail Xbox Banshee (cooked automatically from sibling `a30.map`), authoritative 3D flight physics, hover stall, boost surge, aerodynamic bank roll, twin wingtip plasma cannons + Fuel Rod Mortar secondary (`[L]`), anti-ceiling clamp, and `<= 1,200 B` 8-vehicle network sync on Blood Gulch.
- [x] **Scorpion Tank (`scorpion`)** — Genuine retail Xbox `scorpion_mp` with 3-pass articulated hull / 360° turret / elevating 90mm cannon, authoritative tread drive, 4-corner terrain conforming, `[R]` 90mm shell (3.5s reload) + `[L]` coaxial 7.62mm MG, 2 passenger tread seats, and `<= 1,200 B` (`1,198 B` worst-case) network sync on Blood Gulch.

#### Pre-Beta Reliability, Performance & Gameplay Hardening (Must-Haves)
- [x] **High-RTT & Packet-Loss Combat Verification (100–180 ms RTT, 2–5% loss):** Automated 4-player 165 ms RTT + 4% packet-loss stress test verified (`pre_beta_high_rtt_and_packet_loss_combat_pickups_and_vehicles_parity`: Shotgun/Rocket/Grenade/FuelRod combat, Active Camo/Overshield, Scorpion/Banshee seat sync, `wall_crossings == 0`, zero phantom hits or decode failures).
- [x] **Mid-Match JIP, Disconnect & Multi-Round Rematch Stability:** Automated 6-map × 6-player rotation verified (`pre_beta_six_map_multi_round_jip_disconnect_bot_backfill_mtu_and_tick_headroom` across Battle Creek, Blood Gulch CTF, Hang 'Em High KotH, Chill Out Shotty Snipers, Wizard SWAT, Damnation Rockets with JIP, disconnects, and bot-backfill handoffs — zero ghost seats or decode failures).
- [ ] **Real-PSP Wi-Fi Reconnect & Cold-DNS Fallback:** Prove stale-link recovery, hotspot/router reconnects, and `master_cache.txt` fallback on physical PSP hardware *(physical-PSP maintainer gate)*.
- [x] **Snapshot MTU (`<= 1,200 B`) & Server Tick Headroom:** Verified worst-case 6-player + 8-vehicle + CTF/KotH snapshot = `1,198 B <= 1,200 B` (`714 B` typical 6P live), with server tick time averaging `0.10 ms` (`0.59 ms` max vs `33 ms` budget — 56× headroom).
- [ ] **Real PSP-3000 6-Player 30 FPS Frame Pacing:** Profile Blood Gulch & Chill Out with 6 Spartans (modular helmets + shoulders) + vehicles + explosions on real hardware (`<= 33.3 ms` CPU/GE, zero mid-frame VRAM stalls) *(physical-PSP maintainer gate; `port_audit.py` reports 0 findings and `bloodgulch/props.hpak` shrank by 863 KB after deduplicating static vehicles)*.
- [x] **Map-Reload Memory, VRAM & File-Handle Hygiene:** Audited all `sceIoOpen`/`sceIoClose` paths (`<= 3` simultaneous handles vs ~9-handle PSP ceiling), verified fixed-slab VRAM/RAM resets across reloads (`reload_mission_audio` closes old stream fds, `clear_vram_pins`, `release_owned_prop_slab`), and closed `FCR31` trap safety on all 6 PSP user threads (`main`, `stream`, `audio_mix`, `audio_io`, `dns_worker`, `adhoc_worker`).
- [x] **Spawn Safety & Anti-Spawn-Trap:** Upgraded Online (`rated_safe`) & Local Practice respawn scoring with `spawn_hazard_weight` avoiding active grenades/rockets/fuel rods, speeding/overlapping vehicles, and unobstructed enemy LOS (`<= 14 wu`), plus all 8 starts in Local FFA/KotH — verified in `pre_beta_spawn_safety_avoids_grenades_speeding_vehicles_and_enemy_los`.
- [x] **Local vs Online Combat, Pickup & Vehicle Sync Parity:** Verified Active Camo/Overshield timers & visuals, Shotgun/Rocket/Sniper hit-reg, grenade stick/splash, and Warthog/Ghost/Banshee/Scorpion boarding, firing, rollover, and respawn parity across all 51 `halo-sim` multiplayer tests.
- [x] **AI Pathfinding & Zero-Wall-Clip Sanity:** Verified across ALL 6 cooked MP maps (`pre_beta_all_six_mp_maps_ai_pathfinding_zero_wall_clip_and_finite_ammo` + 6-map server backfill): `wall_crossings == 0`, zero ledge/ramp stalls, and fair finite-ammo bot reloads/sidearm swaps.

#### Release Sequence
1. **Closed Alpha (`ALPHA 1.1.0` → `ALPHA 1.2.0`):** Playtest `ALPHA 1.2.0` (`SIMULATION_REVISION = 17`) locally on PPSSPP/PSP (Wave 1 QoL + Juice + authentic Halo CE audio), then tag/publish & deploy to US/EU servers once verified.
2. **Beta Content & Hardening (Waves 2–4 + Remaining Gates):** Implement Wizard + Damnation, Slayer Presets, CTF/KotH, and Banshee/Scorpion as desired for `BETA 1.0.0`, and complete the 48–72h real-PSP soak test (`MP-3A.06`).
3. **Public Beta (`BETA 1.0.0`):** Flip `halo-handheld/halo-handheld` public, cut `beta-v1.0.0` via `python3 tools/release.py BETA 1.0.0 --breaking`, push tags (`git push origin main --tags`) so CI publishes the official GitHub Release + Discord announcement, and open servers publicly.

### Phase 5 · Post-Launch Modes & Maps
Limit the next expansion to three objective modes, each with a separate playtest.

1. **Capture the Flag** on Blood Gulch. Verify flag pickup, drops, returns and team scoring.
2. **King of the Hill.** Verify uncontested scoring, contested time and hill changes.
3. **Oddball.** Verify carrier time, drops, recovery and late joins.

- [ ] **Additional maps.** Evaluate Sidewinder, Chill Out, Wizard and Damnation separately from the mode work.

### Phase 6 · Profiles and communication

- [ ] **Expand Player Profile.** Preserve existing callsigns and FFA colors. Add an emblem picker and preview, show the emblem in the lobby and post-game report, and keep team colors readable. Test existing saves and older clients.
- [ ] **Quick Chat proposal.** Open Start → Quick Chat. Use the D-pad within that menu to highlight a preset, X to send and resume, and Circle to cancel. Keep gameplay bindings intact. Send tactical messages to teammates and offer social messages in FFA. Test accidental inputs on return to play, message cooldowns and the 480×272 layout. Online play continues while the menu is open.

### Deferred · No release date

Password-protected servers, lowest-ping Quick Join, custom games and saved presets, friends lists and recent players remain outside the current release plan.
