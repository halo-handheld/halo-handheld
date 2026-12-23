# Halo Handheld (PSP Port Engine)

A native Rust game engine and dedicated multiplayer server targeting the Sony PlayStation Portable (PSP-2000/3000/Go, 64 MB RAM mode), written from scratch to run **Halo: Combat Evolved** map data natively on PSP hardware.

| Server Lobby & Chat | Player Profile (11 Helmets) | Chill Out — M90 Shotgun |
| :---: | :---: | :---: |
| ![Server Lobby & Chat](docs/screenshots/server_lobby.png) | ![Player Profile](docs/screenshots/player_profile.png) | ![Chill Out — M90 Shotgun](docs/screenshots/chillout_shotgun.png) |

| Chill Out — Active Camo | Blood Gulch (MP & Vehicles) | Battle Creek (MP) |
| :---: | :---: | :---: |
| ![Chill Out — Active Camo](docs/screenshots/chillout_camo.png) | ![Blood Gulch](docs/screenshots/bloodgulch.png) | ![Battle Creek](docs/screenshots/battlecreek.png) |

*Native 480×272 PSP captures running on user-supplied original Xbox Halo CE map data. Also includes campaign support ([The Silent Cartographer screenshot](docs/screenshots/silent_cartographer.png)).*

### Multiplayer Highlights
- **6 Classic Maps:** Blood Gulch, Battle Creek, Hang 'Em High, Chill Out, Wizard, and Damnation
- **4 Modes + 5 Slayer Variants:** FFA Slayer, Team Slayer, Capture the Flag (retail 1P flag rig), King of the Hill (60s moving hills), plus *Classic, Shotty Snipers, Rockets, Pistols Only,* and *SWAT*
- **Full Classic Sandbox:** All **8 retail Xbox Halo CE weapons** + all **4 MP vehicles** (8 Blood Gulch spawns: 2× Warthog, 2× Ghost, 2× Banshee, 2× M808B Scorpion)
- **Dedicated Servers, Bots & Ad Hoc:** Up to 6 players online (JIP, Quick Join, map voting, live ping, Vote-to-Kick, auto-reconnecting discovery), offline 1v1 Ad Hoc, and Local Practice vs. AI bots
- **Customization & Chat:** 11 helmets, left/right shoulders, 6 visors, 8 colors, 2 accents, 8 emblems, live 3D Spartan preview, Career Stats, MVP accolades, 10 medals, and **UTF-8 chat** (14 lobby + 6 in-match presets + custom typing)

---

## Legal Disclaimer & Game Assets Policy

**This repository contains NO Halo: Combat Evolved game assets.**

- **No copyrighted assets are included or distributed.** Retail `.map` files, cooked `.hpak` packs, textures, 3D models, animations, scripts, audio, music, fonts, and game data are strictly excluded from version control and releases.
- **Bring Your Own Legal Copy:** To build playable game packs (`packs/`) or run a dedicated server, **you must supply your own legally obtained copy of original Xbox Halo: Combat Evolved** (version 5 `.map` files) and convert the assets locally using the included setup script / `halo-cook` tool.
- **No Affiliation / Trademark Notice:** This is an independent, non-commercial fan engineering project. It is **not** affiliated with, endorsed by, or sponsored by Microsoft Corporation, Xbox Game Studios, 343 Industries / Halo Studios, or Bungie, Inc. *Halo* and *Halo: Combat Evolved* are registered trademarks of Microsoft Corporation.
- **Source License:** Engine and tooling source code is licensed under `AGPL-3.0-only` (see `Cargo.toml`).

---

## Repository Structure

| Crate | Purpose |
| :--- | :--- |
| `crates/halo-psp` | Native PSP client (`EBOOT.PBP`, GU rendering, audio, Wi-Fi/Ad Hoc) |
| `crates/halo-sim` | Deterministic 30 Hz game simulation (campaign, AI, vehicles, MP) |
| `crates/halo-net` | Wire protocol (`SIMULATION_REVISION`), lobby, versioning, ping, JIP |
| `crates/halo-server` | Authoritative headless dedicated server (2–6 players, FFA / Team Slayer) |
| `crates/halo-relay` | Legacy 1v1 UDP relay |
| `crates/halo-menu` | Shared 480×272 menu, lobby, and profile state machine |
| `crates/halo-cook` | Local asset cooker (converts user-supplied `.map` files → `.hpak` packs) |
| `crates/halo-tags` | Tag definitions & `.map` reader |
| `crates/pack-format` | Zero-allocation `#![no_std]` `.hpak` binary format parser |
| `crates/psp-math` / `halo-prof` / `halo-trace` | PSP math helpers, profiling, and tracing |

---

## System Requirements

### Hardware / Emulator
- **PSP Model:** **PSP-2000, PSP-3000, or PSP Go** (**64 MB RAM required** — original PSP-1000 has 32 MB RAM and is not supported).
- **Or Emulator:** **PPSSPP** with **Settings → System → PSP Model** set to **PSP-2000/3000**.
- **Game Files:** Your own legally obtained **original Xbox *Halo: Combat Evolved* (version 5)** `.map` files.

### Online Multiplayer Requirements (Real PSP)
- **Custom Firmware:** **ARK-4** — https://github.com/PSP-Archive/ARK-4
- **WPA2 Patch Enabled:** Required to connect to modern routers. Recent ARK-4 builds include the WPA2 patch built in (enable **WPA2** in **ARK-4 CFW Settings**, or add `always, wpa2, on` to `SETTINGS.TXT` — see https://github.com/PSP-Archive/ARK-4).
- **Proven Wi-Fi / Router Connectivity:** Your PSP must connect to a **2.4 GHz** Wi-Fi network (802.11b/g compatible, WPA2-PSK AES) and pass **XMB → Settings → Network Settings → Infrastructure Mode → Test Connection** before launching the game. *(Original PSP hardware cannot see 5 GHz Wi-Fi.)*

---

## Quick Start — Play in 3 Steps (No Coding Tools Required)

> **Every player builds their own `packs/` locally** from their own legal copy of original Xbox *Halo: Combat Evolved* (**v5** `.map` files or `.iso`). For detailed troubleshooting or building from source, see **[docs/HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md)**.

### 1. Download the Installer Zip
Grab the **one** installer zip for your OS from the **GitHub Releases** page and unzip it:
- **Windows:** `halo-handheld-installer-<ver>-windows-x64.zip`
- **Mac (Apple Silicon):** `halo-handheld-installer-<ver>-macos-arm64.zip`
- **Linux:** `halo-handheld-installer-<ver>-linux-x64.zip`

*(Everything is bundled inside — no Rust, Python, `extract-xiso`, `cargo-psp`, PSPDEV, or WSL2 needed.)*

### 2. Run the Installer Wizard & Pick Your Xbox Game
- **Windows:** Double-click **`Setup Halo Handheld.bat`**
- **macOS:** Double-click **`Setup Halo Handheld.command`** *(if macOS blocks it: right-click → **Open** → **Open** once)*
- **Linux:** Run `./setup-gui.sh`

This opens a browser setup page (with a **Show Instructions** toggle right at the top). Pick your original Xbox **`Halo.iso`** directly *(or an unpacked **`maps/`** folder)*, choose your USB-connected PSP *(or a folder)*, and click **Build & Install**.

*(Required MP maps: `ui.map`, `a30.map`, `beavercreek.map`, `bloodgulch.map`, `hangemhigh.map`, `chillout.map`, `wizard.map`, `damnation.map`.)*

### 3. Copy `HALO/` to Your PSP & Play
If you chose a folder instead of installing directly to your USB-connected PSP, copy the entire **`HALO`** folder into **`PSP/GAME/`**:
- **PSP-2000 / PSP-3000:** `ms0:/PSP/GAME/HALO/`
- **PSP Go:** `ef0:/PSP/GAME/HALO/`
- **CategoryLite users:** Subfolders like `PSP/GAME/CAT_Homebrew/HALO/` work automatically.
- **PPSSPP:** `~/.config/ppsspp/PSP/GAME/HALO` (macOS/Linux) or `Documents\PPSSPP\PSP\GAME\HALO` (Windows).

```text
PSP/GAME/HALO/
  EBOOT.PBP
  ERROR_CODES.txt
  packs/
    ui/  beavercreek/  bloodgulch/  hangemhigh/  chillout/  wizard/  damnation/
```

Launch **Game → Memory Stick → Halo Handheld**, then open **Multiplayer → Dedicated Server → Server Browser** (`[TRIANGLE]`).

> **Updating later?** Download the newest **Installer zip** for your OS and re-run it — it refreshes **`EBOOT.PBP`**, **`ERROR_CODES.txt`**, and **`packs/`** automatically while keeping your saves, armor, stats, and controls untouched.

### Advanced / Terminal Usage *(Optional)*
```bash
./halo-cook --wizard --no-open                   # open manually (optional: --port 8080)
./halo-cook --extract-iso "/path/to/Halo.iso" --out "./maps"
./halo-cook "./maps/bloodgulch.map" --out "./packs/bloodgulch"
./setup.sh --maps "/path/to/maps" --mode mp      # full CLI setup (uses Python)
```
*(On Windows, use `halo-cook.exe` instead of `./halo-cook`.)*

---

## Host Your Own Dedicated Server *(Optional — Not Needed to Play)*

Want to run a private room for friends or a public community lobby? Build `halo-server` with Rust (`cargo build --release -p halo-server`) and point it at your cooked `packs/` folder (generated by Setup or `./setup.sh --maps ~/halo-maps --packs-only --mode mp`):

```bash
./target/release/halo-server \
  --bind 0.0.0.0:27400 \
  --packs /path/to/packs \
  --rotation beavercreek,bloodgulch,hangemhigh,chillout,wizard,damnation \
  --mode ffa \
  --variant classic \
  --max-players 6 \
  --limit 25 \
  --countdown-secs 5
```

- **Private / Direct IP only:** Add `--no-discovery`, forward **UDP `27400`**, and have friends enter your IP/port under **Multiplayer → Dedicated Server**.
- **Public Server Browser:** Add `--master master.pocketce.win:27450 --name "MY SERVER" --region us-east` (or host your own `halo-directory`).
- **Modes & Variants:** `--mode ffa|team|ctf|koth`, `--variant classic|shotty-snipers|rockets|pistols|swat`, `--bot-backfill`, `--banlist /path/to/banlist.txt`, `--require-version ALPHA:1.2.0`.

Full walkthrough, flag table, example playlists, and LAN/VPS tips: **[docs/dedicated-server.md](docs/dedicated-server.md)**.

### Developer Commands
- **Run Host Tests:** `cargo test --locked`
- **Build `EBOOT.PBP` from source:** `./tools/build-eboot.sh` *(see [docs/HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md#advanced-build-from-source-developers-only))*
- **Disable discovery at build time:** `HALO_DISCOVERY=0` (or put `off` in `PSP/GAME/HALO/discovery.txt` and pass `--no-discovery`)

---

## Documentation
- [docs/HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md) — Simplified Setup guide, Updating guide, troubleshooting, and Build-from-Source instructions
- [docs/dedicated-server.md](docs/dedicated-server.md) — Host your own dedicated server (LAN, port forwarding, flags, playlists, browser & testing)
- [docs/beta-release-plan.html](docs/beta-release-plan.html) — Canonical Beta Multiplayer Prep Guide (`ALPHA 2.1.0`, default lobbies & voting, spike durability, `70f1752` audit baseline, all 5 P1 stability checks)
- [docs/public-server-hosting-plan.md](docs/public-server-hosting-plan.md) — Budget VPS deployment & security checklist
