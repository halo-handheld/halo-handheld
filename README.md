# Halo Handheld (PSP Port Engine)

A native Rust game engine and dedicated multiplayer server targeting the Sony PlayStation Portable (PSP-2000/3000/Go, 64 MB RAM mode), written from scratch to run **Halo: Combat Evolved** map data natively on PSP hardware.

| Server Lobby & Chat | Player Profile (8 Helmets) | Chill Out — M90 Shotgun |
| :---: | :---: | :---: |
| ![Server Lobby & Chat](docs/screenshots/server_lobby.png) | ![Player Profile](docs/screenshots/player_profile.png) | ![Chill Out — M90 Shotgun](docs/screenshots/chillout_shotgun.png) |

| Chill Out — Active Camo | Blood Gulch (MP & Vehicles) | Battle Creek (MP) |
| :---: | :---: | :---: |
| ![Chill Out — Active Camo](docs/screenshots/chillout_camo.png) | ![Blood Gulch](docs/screenshots/bloodgulch.png) | ![Battle Creek](docs/screenshots/battlecreek.png) |

*Native 480×272 PSP captures from `ALPHA 1.1.0` running on user-supplied original Xbox Halo CE map data. Also includes campaign support ([The Silent Cartographer screenshot](docs/screenshots/silent_cartographer.png)).*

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

## Quick Start (Build Your Own `EBOOT.PBP`)

> **Non-technical or first time?** Follow the full plain-English **[Beginner Build Guide](docs/HOW_TO_BUILD.md)**! Every tester builds their own `EBOOT.PBP` and map packs locally from their own legal copy of Xbox *Halo: Combat Evolved*.

### Step 1: Install Build Tools (One Time Only)

- **Windows 10 / 11 users first:** Open **PowerShell as Administrator**, run `wsl --install`, restart your PC, open **Ubuntu** from the Start menu, then run the single command below.

**macOS / Linux / Windows WSL2 Ubuntu (one command):**
```bash
git clone https://github.com/halo-handheld/ce-handheld.git
cd ce-handheld
./install-tools.sh
```
That automatically installs your OS build tools, **Rust**, **`cargo-psp`**, and **PSPDEV** (into `~/pspdev` and adds them to your `PATH`). Close and reopen your terminal once it finishes.

<details>
<summary>Manual installation steps (if you prefer running each command yourself)</summary>

#### macOS
```bash
xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
# Close and reopen Terminal, then run:
cargo install cargo-psp
```
Install **PSPDEV** from https://pspdev.github.io/installation.html and make sure `pspdev/bin` is on your `PATH`.

#### Linux (Ubuntu / Debian / WSL2)
```bash
sudo apt update && sudo apt install -y build-essential git python3 pkg-config curl
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
# Close and reopen Terminal, then run:
cargo install cargo-psp
```
Install **PSPDEV** from https://pspdev.github.io/installation.html and add `export PATH="$PSPDEV/bin:$PATH"` to your `~/.bashrc`.

</details>

### Step 2: Convert Your Maps & Generate `EBOOT.PBP`
Pick whichever you prefer — **GUI window** (point & click) or **Terminal**:

- **GUI (Easy window — macOS / Linux / WSL2):**
  ```bash
  ./setup-gui.sh
  ```
  *(On **macOS**, you can also double-click **`Setup Halo Handheld.command`**. Opens cleanly in your browser — zero extra installs!)*
- **Terminal:**
  ```bash
  ./setup.sh
  ```

Clone first if you're using GitHub:
```bash
git clone https://github.com/halo-handheld/ce-handheld.git
cd ce-handheld
```
Both tools ask for the folder containing your legal original Xbox Halo CE (v5) `.map` files, verify them, cook `packs/`, and compile `EBOOT.PBP` into **`dist/HALO/`**.
*(For multiplayer-only, pick option `1` — needs `ui.map`, `beavercreek.map`, `bloodgulch.map`, and `hangemhigh.map`.)*

### Step 3: Copy & Paste the Game onto Your PSP
1. Connect your PSP via USB (**XMB → Settings → USB Connection**).
2. Open your PSP's Memory Stick and go to **`PSP/GAME/`**.
3. Copy and paste the entire **`dist/HALO`** folder into **`PSP/GAME/`** so it looks like this:
   ```text
   PSP/
     GAME/
       HALO/
         EBOOT.PBP
         master.txt      <-- optional: put your server browser HOST:27450 here
         packs/
           ui/
           beavercreek/
           bloodgulch/
           hangemhigh/
   ```
4. Safely eject your PSP, then launch **Game → Memory Stick → Halo Handheld**.

*(On **PPSSPP**, copy the `HALO` folder to `~/.config/ppsspp/PSP/GAME/HALO` on macOS/Linux or `Documents\PPSSPP\PSP\GAME\HALO` on Windows.)*

### Developer Commands
- **Run Host Tests:** `cargo test --workspace --exclude halo-psp`
- **Build `EBOOT.PBP` only:** `./tools/build-eboot.sh`

### Optional: Build & Run Your Own Dedicated Server (`halo-server`) — *Not Needed to Play*
> **Players do NOT need this step!** You only need this if you want to **host your own online multiplayer server** (e.g., on a PC or cloud VPS). To play the game or join existing servers, stop after Step 1 (`./setup.sh`).

```bash
cargo build --release -p halo-server
./target/release/halo-server \
  --bind 0.0.0.0:27400 \
  --packs /path/to/your/packs \
  --map beavercreek \
  --max-players 6 \
  --limit 15 \
  --countdown-secs 5
```
**Server discovery is on by default.** Press **Triangle** in **Multiplayer → Dedicated Server** to browse. Add `--master HOST:27450 --name "EAST COAST" --region us-east` to register with your directory. No public host is bundled. See the [browser setup, test and rollback guide](docs/dedicated-server.md#server-browser).

Set `HALO_DISCOVERY=0` when building the game and host binaries to turn the feature off everywhere. For an existing build, put `off` in `PSP/GAME/HALO/discovery.txt` and start each server with `--no-discovery`. Direct IP remains available.

Optional flags:
- `--bot-backfill` — replace mid-match leavers with an AI bot (default: Halo 2/3 classic leave policy).
- `--mode team` — 3v3 Team Slayer (default: `ffa`).
- `--map bloodgulch` or `--map hangemhigh` — choose map.
- `--require-version ALPHA:1.0.0` — enforce minimum compatible client version.

---

## Documentation
- [docs/HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md) — Beginner-friendly step-by-step guide to building `EBOOT.PBP` and map packs from your own legal Xbox Halo CE copy
- [docs/multiplayer-next.md](docs/multiplayer-next.md) — Current MP status, Global Server Discovery (`halo-directory`) design, and roadmap
- [docs/public-server-hosting-plan.md](docs/public-server-hosting-plan.md) — Budget VPS deployment & security checklist
- [docs/dedicated-server.md](docs/dedicated-server.md) — Local LAN & dedicated server guide
