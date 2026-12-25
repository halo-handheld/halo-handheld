# Halo Handheld (PSP Port Engine)

A native Rust game engine and dedicated multiplayer server targeting the Sony PlayStation Portable (PSP-2000/3000/Go, 64 MB RAM mode), written from scratch to run **Halo: Combat Evolved** map data natively on PSP hardware.

**[Download Latest Release](https://github.com/halo-handheld/halo-handheld/releases/latest)** · **[Join the Discord](https://discord.pocketce.win/)** · **[Host a Server](docs/dedicated-server.md)** · **[License (AGPL-3.0-only)](LICENSE)** · **[Security](SECURITY.md)**

<table align="center">
  <tr>
    <td><img src="docs/screenshots/server_lobby.png" alt="Server Lobby & Chat" /></td>
    <td><img src="docs/screenshots/player_profile.png" alt="Player Profile" /></td>
    <td><img src="docs/screenshots/chillout_shotgun.png" alt="Chill Out — M90 Shotgun" /></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/chillout_camo.png" alt="Chill Out — Active Camo" /></td>
    <td><img src="docs/screenshots/bloodgulch.png" alt="Blood Gulch" /></td>
    <td><img src="docs/screenshots/battlecreek.png" alt="Battle Creek" /></td>
  </tr>
</table>

*Native 480×272 PSP captures running on user-supplied original Xbox Halo CE map data. Single-player campaign is currently locked during multiplayer testing ([The Silent Cartographer dev screenshot](docs/screenshots/silent_cartographer.png); active development continues on the `campaign-dev` branch).*

### Multiplayer Highlights
- **6 Classic Maps:** Blood Gulch, Battle Creek, Hang 'Em High, Chill Out, Wizard, and Damnation
- **4 Modes + 5 Slayer Variants:** FFA Slayer, Team Slayer, Capture the Flag (retail 1P flag rig), King of the Hill (60s moving hills), plus *Classic, Shotty Snipers, Rockets, Pistols Only,* and *SWAT*
- **Full Classic Sandbox:** All **8 retail Xbox Halo CE weapons** + all **4 MP vehicles** (8 Blood Gulch spawns: 2× Warthog, 2× Ghost, 2× Banshee, 2× M808B Scorpion)
- **Dedicated Servers, Warmup, Bots & Ad Hoc:** Up to 6 players online (Warmup Arena, JIP, Quick Join, password-protected private lobbies, death spectating, map voting, live ping, Vote-to-Kick, auto-reconnecting discovery), offline 1v1 Ad Hoc, and Local Practice vs. AI bots
- **Customization & Chat:** 11 helmets, left/right shoulders, 6 visors, 8 colors, 2 accents, 8 emblems, 4-char Service Tags, live 3D Spartan preview, Career Stats, MVP accolades, 10 medals, and **UTF-8 chat** (14 lobby + 6 in-match presets + custom typing)

---

## Legal Disclaimer & Game Assets Policy

**This repository contains NO Halo: Combat Evolved game assets.**

- **No copyrighted assets are included or distributed.** Retail `.map` files, cooked `.hpak` packs, textures, 3D models, animations, scripts, audio, music, fonts, and game data are strictly excluded from version control and releases.
- **Bring Your Own Legal Copy:** To keep things 100% legal, you must supply your own legally obtained copy of **original Xbox *Halo: Combat Evolved*** (`.iso` or version 5 `.map` files — PC / Gearbox maps will **not** work) and convert the assets locally using the bundled Setup Wizard / `halo-cook` tool.
- **No Affiliation / Trademark Notice:** This is an independent, non-commercial fan engineering project. It is **not** affiliated with, endorsed by, or sponsored by Microsoft Corporation, Xbox Game Studios, 343 Industries / Halo Studios, or Bungie, Inc. *Halo* and *Halo: Combat Evolved* are registered trademarks of Microsoft Corporation.
- **Source License:** Engine and tooling source code is licensed under `AGPL-3.0-only` (see [LICENSE](LICENSE) and [Cargo.toml](Cargo.toml)).

---

## Halo Handheld (PSP) — Install Guide

To keep things 100% legal, **no Halo game files are included**. You supply your own legal copy of **original Xbox *Halo: Combat Evolved*** (`.iso` or unpacked `.map` files — **PC maps will not work**). Everything is extracted and cooked locally on your own machine.

> [!TIP]
> **Already installed and updating?**
> Open **[Releases](https://github.com/halo-handheld/ce-handheld/releases)**, grab the newest Installer zip for your OS from the latest release, and re-run it — it updates `EBOOT.PBP`, `ERROR_CODES.txt`, and `packs/` automatically. Your saves, callsign, armor, stats, and controls stay untouched.

### What You Need
- **Console or Emulator:** **PSP-2000, PSP-3000, or PSP Go** (**64 MB RAM required** — original PSP-1000 has 32 MB RAM and will not work), or **PPSSPP** with **Settings → System → PSP Model** set to **PSP-2000/3000**.
- **Custom Firmware (Real PSP):** **[ARK-4 / ARK-5](https://github.com/PSP-Archive/ARK-4)** recommended *(includes built-in WPA2 support; enable **WPA2** in ARK CFW Settings or add `always, wpa2, on` to `SETTINGS.TXT`)*.
- **Wi-Fi (Online Multiplayer on Real PSP):** **2.4 GHz** Wi-Fi (802.11b/g compatible, WPA2-PSK AES) passing **XMB → Settings → Network Settings → Infrastructure Mode → Test Connection** *(original PSP hardware cannot see 5 GHz Wi-Fi)*.
- **Game Data:** Your own legal copy of **original Xbox *Halo: Combat Evolved*** (`.iso` or unpacked `maps/` folder — PC maps will not work).
- **Computer:** **Windows**, **Mac (Apple Silicon — M1/M2/M3/M4)**, or **Linux** — **no Rust, Python, WSL2, or `extract-xiso` needed** for the prebuilt Installer.

> [!NOTE]
> **Campaign is locked during testing — Multiplayer only** in current release builds on `main` *(single-player development continues on the `campaign-dev` branch)*.

### Easy Setup (GUI Wizard — Recommended)

#### Step 1: Download the Installer
Open the **[GitHub Releases](https://github.com/halo-handheld/ce-handheld/releases)** page *(or click **Releases** in the right sidebar)* and download the one installer zip for your OS from the latest release:

| OS | Release Asset |
| :--- | :--- |
| **Windows** | `halo-handheld-installer-<version>-windows-x64.zip` |
| **Mac (M1/M2/M3/M4)** | `halo-handheld-installer-<version>-macos-arm64.zip` |
| **Linux** | `halo-handheld-installer-<version>-linux-x64.zip` |

Unzip it anywhere. *(Everything is bundled inside — including `EBOOT.PBP` and the prebuilt `halo-cook` binary with direct `.iso` extraction.)*

#### Step 2: Run the Setup Wizard
Launch the script for your OS to open the local setup wizard in your web browser *(includes a **Show Instructions** toggle at the top)*:
- **Windows:** Double-click **`Setup Halo Handheld.bat`**
- **Mac:** Double-click **`Setup Halo Handheld.command`** *(if macOS Gatekeeper blocks it: right-click → **Open** → **Open** once)*
- **Linux:** Open a terminal in the unzipped folder and run `./setup-gui.sh`

#### Step 3: Select Your Game & Install
1. Choose your original Xbox **`Halo.iso`** *(or an unpacked **`maps/`** folder)*.
   - *Required MP maps:* `ui.map`, `a30.map`, `beavercreek.map`, `bloodgulch.map`, `hangemhigh.map`, `chillout.map`, `wizard.map`, `damnation.map`.
2. Connect your PSP via USB (**Settings → USB Connection**) and pick it as the target *(or pick a local folder to copy later)*.
3. Click **Build & Install** and wait about a minute until it finishes.

If you saved to a folder instead of directly to your PSP, copy the entire **`HALO`** folder into **`PSP/GAME/`**:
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

#### Step 4: Play!
Safely eject your PSP, launch **Game → Memory Stick → Halo Handheld**, and open **Multiplayer → Server Browser**. Live servers load automatically!

### Advanced / Terminal Usage *(Optional)*
Run these inside the unzipped installer folder, with the standalone **`halo-standalone-cook-*`** binary from **[GitHub Releases](https://github.com/halo-handheld/ce-handheld/releases)**, or from a local clone of this repository:

```bash
# Start the browser wizard without auto-opening a tab (optional: --port 8080)
./halo-cook --wizard --no-open

# Extract Xbox maps from an .iso directly
./halo-cook --extract-iso "/path/to/Halo.iso" --out "./maps"

# Cook one map into packs
./halo-cook "./maps/bloodgulch.map" --out "./packs/bloodgulch"

# Full CLI setup (uses Python)
./setup.sh --maps "/path/to/maps" --mode mp
```
*(On Windows, use `halo-cook.exe` instead of `./halo-cook`. To compile `EBOOT.PBP` or `halo-cook` from source, see **[docs/HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md#advanced-build-from-source-developers-only)**.)*

### Need Help?
- **Error codes (`E1xx`–`E4xx`):** Check **[docs/error-codes.md](docs/error-codes.md)** *(also bundled as `PSP/GAME/HALO/ERROR_CODES.txt`)* and the **[Troubleshooting table](docs/HOW_TO_BUILD.md#troubleshooting-common-problems)**.
- **Still stuck?** Open a **[GitHub Issue](https://github.com/halo-handheld/ce-handheld/issues/new)** with a screenshot, your **OS**, **PSP model & CFW** *(or PPSSPP version)*, and any **error code shown on screen (`E1xx`–`E4xx`)**.

---

## Host Your Own Dedicated Server *(Optional — Not Needed to Play)*

Want to run a private room for friends or a public community lobby? Build `halo-server` with Rust (`cargo build --release -p halo-server`) — or grab `halo-server-*-linux-amd64.tar.gz` from **[Releases](https://github.com/halo-handheld/ce-handheld/releases)** — and point it at your cooked `packs/` folder (generated by the Setup Wizard or `./setup.sh --maps ~/halo-maps --packs-only --mode mp`):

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

- **Private / Direct IP only:** Add `--no-discovery`, forward **UDP `27400`**, and have friends press **`[SELECT]`** inside **Multiplayer → Server Browser** to enter your IP/port.
- **Public Server Browser:** Add `--master master.pocketce.win:27450 --name "MY SERVER" --region us-east` (or host your own `halo-directory`).
- **Modes & Variants:** `--mode ffa|team|ctf|koth`, `--variant classic|shotty-snipers|rockets|pistols|swat`, `--bot-backfill`, `--banlist /path/to/banlist.txt`, `--require-version ALPHA:2.1.0`.

Full walkthrough, flag table, example playlists, and LAN/VPS tips: **[docs/dedicated-server.md](docs/dedicated-server.md)**.

---

## Repository Structure

| Crate | Purpose |
| :--- | :--- |
| `crates/halo-psp` | Native PSP client (`EBOOT.PBP`, GU rendering, audio, Wi-Fi/Ad Hoc) |
| `crates/halo-sim` | Deterministic 30 Hz game simulation (campaign, AI, vehicles, MP) |
| `crates/halo-net` | Wire protocol (`SIMULATION_REVISION`), lobby, versioning, ping, JIP |
| `crates/halo-server` | Authoritative headless dedicated server (2–6 players, FFA / Team / CTF / KotH) |
| `crates/halo-relay` | Legacy 1v1 UDP relay |
| `crates/halo-menu` | Shared 480×272 menu, lobby, and profile state machine |
| `crates/halo-cook` | Local asset cooker & setup wizard (converts user-supplied `.iso`/`.map` → `.hpak` packs) |
| `crates/halo-tags` | Tag definitions & `.map` reader |
| `crates/pack-format` | Zero-allocation `#![no_std]` `.hpak` binary format parser |
| `crates/psp-math` / `halo-prof` / `halo-trace` | PSP math helpers, profiling, and tracing |

### Developer Commands
- **Run Host Tests:** `cargo test --locked`
- **Build `EBOOT.PBP` from source:** `./tools/build-eboot.sh` *(see [docs/HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md#advanced-build-from-source-developers-only))*
- **Disable discovery at build time:** `HALO_DISCOVERY=0` (or put `off` in `PSP/GAME/HALO/discovery.txt` and pass `--no-discovery`)

---

## Documentation
- [docs/HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md) — Install Guide, Updating, Troubleshooting, and Build-from-Source instructions
- [docs/error-codes.md](docs/error-codes.md) — Complete `E1xx`–`E4xx` multiplayer & pack error code reference
- [docs/dedicated-server.md](docs/dedicated-server.md) — Host your own dedicated server (LAN, port forwarding, flags, playlists, browser & testing)
- [docs/beta-release-plan.html](docs/beta-release-plan.html) — Canonical Beta Multiplayer Prep Guide (`ALPHA 2.1.0`, default lobbies & voting, spike durability, `70f1752` audit baseline, all 5 P1 stability checks)
- [docs/public-server-hosting-plan.md](docs/public-server-hosting-plan.md) — Budget VPS deployment & security checklist
