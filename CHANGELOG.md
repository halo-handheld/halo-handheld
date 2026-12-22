# Changelog — Halo Handheld (`halo-psp-port`)

Persistent cache of changes across version increments. Keep new work under **`## [Unreleased]`** using these exact sections:

- `### Bug fixes:`
- `### New features:`
- `### Improvements:`

Roll `## [Unreleased]` into a stamped version section whenever cutting a release with `python3 tools/bump_version.py`.
For **Discord / public announcements**, use the same 3-section template and omit all Ansible, deployment, monitoring/Grafana, VPS hostnames/IPs, internal paths, and other sensitive/infra-only info.

---

## [Unreleased]

### Bug fixes:

### New features:
- Added hot-reloadable `--banlist <path>` IP blocklist support to `halo-server` (supports IPv4/IPv6, blank lines, and `#` comments; reloads automatically without restarting lobbies and immediately kicks newly banned connected clients). No wire or simulation revision change.

### Improvements:
- Tightened `halo-server` per-client lobby chat spam throttle from `800 ms` to `2000 ms` (1 message per 2 seconds). No wire or simulation revision change.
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
