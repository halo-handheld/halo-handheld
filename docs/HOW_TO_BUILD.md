# Halo Handheld (PSP) — Install & Build Guide

To keep things 100% legal, **no Halo game files are included**. You must supply your own legal copy of the **original Xbox** version of *Halo: Combat Evolved* (`.iso` or **Xbox version 5** `.map` files — **PC maps will not work**). Everything happens privately on your own computer.

> [!TIP]
> **Already installed and updating?**
> Open the **[GitHub Releases](https://github.com/halo-handheld/halo-handheld/releases)** page, grab the newest Installer zip for your OS from the latest release, and re-run it — it updates `EBOOT.PBP`, `ERROR_CODES.txt`, and `packs/` automatically while keeping your saves, callsign, armor, stats, and controls untouched.

---

## What You Need
- **Console or Emulator:** **PSP-2000, PSP-3000, or PSP Go** (**64 MB RAM required** — PSP-1000 will not work), or **PPSSPP** with **Settings → System → PSP Model** set to **PSP-2000/3000**.
- **Custom Firmware (Real PSP):** **[ARK-4 / ARK-5](https://github.com/PSP-Archive/ARK-4)** recommended *(built-in WPA2 support)*.
- **Wi-Fi (Online Multiplayer on Real PSP):** **2.4 GHz** Wi-Fi passing **Network Settings → Infrastructure Mode → Test Connection** *(PSP cannot use 5 GHz)*.
- **Game Data:** Your own legal copy of **original Xbox *Halo: Combat Evolved*** (`.iso` or unpacked `maps/` folder — PC maps will not work).
- **Computer:** **Windows**, **Mac (Apple Silicon — M1/M2/M3/M4)**, or **Linux** — **no Rust, Python, WSL2, or `extract-xiso` needed!**

> [!NOTE]
> **Campaign is locked during testing — Multiplayer only** in current release builds on `main` *(single-player development continues on `campaign-dev`)*.

---

## Easy Setup (GUI Wizard — Recommended)

### Step 1: Download the Installer
Open the **[GitHub Releases](https://github.com/halo-handheld/halo-handheld/releases)** page and grab the one installer zip for your computer from the latest release:
- **Windows:** `halo-handheld-installer-<version>-windows-x64.zip`
- **Mac (M1/M2/M3/M4):** `halo-handheld-installer-<version>-macos-arm64.zip`
- **Linux:** `halo-handheld-installer-<version>-linux-x64.zip`

Unzip it anywhere. *(Includes `EBOOT.PBP` and the prebuilt `halo-cook` binary with direct `.iso` extraction — no coding tools required!)*

### Step 2: Run the Setup Wizard
This opens a simple setup page in your web browser *(with a **Show Instructions** toggle right at the top)*:
- **Windows:** Double-click **`Setup Halo Handheld.bat`**
- **Mac:** Double-click **`Setup Halo Handheld.command`** *(if macOS blocks it: right-click → **Open** → **Open** once)*
- **Linux:** Open a terminal in the unzipped folder and run `./setup-gui.sh`

### Step 3: Select Your Game & Install
1. Choose your original Xbox **`Halo.iso`** *(or unpacked **`maps/`** folder)*. *(Required MP maps: `ui.map`, `a30.map`, `beavercreek.map`, `bloodgulch.map`, `hangemhigh.map`, `chillout.map`, `wizard.map`, `damnation.map`.)*
2. Connect your PSP via USB (**Settings → USB Connection**) and pick it as the target *(or pick a folder to copy later)*.
3. Click **Build & Install** and wait about a minute until it finishes.

If you saved to a folder instead of directly to your PSP, copy the entire **`HALO`** folder into **`PSP/GAME/`** (`ms0:/PSP/GAME/HALO/` on PSP-2000/3000, `ef0:/PSP/GAME/HALO/` on PSP Go, CategoryLite subfolders work automatically, or PPSSPP's `PSP/GAME/HALO/`):

```text
PSP/GAME/HALO/
  EBOOT.PBP
  ERROR_CODES.txt
  packs/
    ui/  beavercreek/  bloodgulch/  hangemhigh/  chillout/  wizard/  damnation/
```

### Step 4: Play!
Safely eject your PSP, launch **Game → Memory Stick → Halo Handheld**, and open **Multiplayer → Server Browser**. Live servers load automatically!

### Advanced / Terminal Usage *(Optional)*
Run these inside the unzipped installer folder (or with the standalone `halo-standalone-cook-*` binary from **[GitHub Releases](https://github.com/halo-handheld/halo-handheld/releases)**):

```bash
./halo-cook --wizard --no-open                   # open manually (optional: --port 8080)
./halo-cook --extract-iso "/path/to/Halo.iso" --out "./maps"
./halo-cook "./maps/bloodgulch.map" --out "./packs/bloodgulch"
./setup.sh --maps "/path/to/maps" --mode mp      # full CLI setup (uses Python)
```
*(On Windows, use `halo-cook.exe` instead of `./halo-cook`.)*

### Need Help?
- Check **[docs/error-codes.md](error-codes.md)** *(also bundled as `ERROR_CODES.txt`)* or the **[Troubleshooting table](#troubleshooting-common-problems)** below.
- Still stuck? Open a **[GitHub Issue](https://github.com/halo-handheld/halo-handheld/issues/new)** with a screenshot, your **OS**, **PSP model & CFW** *(or PPSSPP version)*, and any **error code shown on screen (`E1xx`–`E4xx`)**.

### Want to Host Your Own Dedicated Server?
See **[docs/dedicated-server.md](dedicated-server.md#quick-start-host-your-own-dedicated-server)** for step-by-step LAN, port-forwarding, playlist, and server-browser instructions.

---

## Advanced: Build from Source (Developers Only)

If you want to compile `halo-cook` or `EBOOT.PBP` yourself from source (instead of using the prebuilt Release Setup zip), follow the full steps below.

### How this works (in plain English)

1. This repo is an open-source game engine written from scratch in Rust. We do **not** decompile or pirate Halo's original code.
2. You copy the `.map` files from **your own original Xbox Halo: Combat Evolved disc/backup**.
3. Our setup script (`./setup.sh`) does two things automatically:
   - Converts those `.map` files into small PSP-friendly pack files (`packs/`).
   - Builds the PSP game app (`EBOOT.PBP`).
4. You copy the finished `HALO` folder to your PSP or PPSSPP and play!

---

## System Requirements

### Hardware & Files
- **PSP Model:** **PSP-2000, PSP-3000, or PSP Go** (**64 MB RAM required** — original PSP-1000 only has 32 MB RAM and is not supported).
- **Or Emulator:** Free **PPSSPP** emulator with **Settings → System → PSP Model** set to **PSP-2000/3000**.
- **Game Data:** A legal copy of **original Xbox *Halo: Combat Evolved*** (**Xbox version 5** `.map` files — the PC version will **not** work).
- **Computer:** **macOS**, **Linux**, or **Windows 10/11** (using free **WSL2 Ubuntu**), with ~2 GB free disk space and ~15–20 minutes for first-time tool setup.

### Online Multiplayer Requirements (Real PSP)
- **Custom Firmware:** **ARK-4 / ARK-5** — https://github.com/PSP-Archive/ARK-4
- **WPA2 Patch Enabled:** Built directly into recent ARK-4 / ARK-5 builds — turn **WPA2** ON in **ARK CFW Settings** (or add `always, wpa2, on` to `SETTINGS.TXT` — see https://github.com/PSP-Archive/ARK-4).
- **Proven 2.4 GHz Wi-Fi / Router Connectivity:** Your PSP must already connect to a **2.4 GHz** Wi-Fi network (802.11b/g compatible, WPA2-PSK AES) and pass **XMB → Settings → Network Settings → Infrastructure Mode → Test Connection**. *(PSP hardware cannot see 5 GHz Wi-Fi.)*

---

## Step 1: Extract `.map` files from your legal Xbox ISO

Our setup tool needs the **extracted `.map` files** — not the raw single `.iso` / `.xiso` file itself. *(Good news: you can point the setup tool at either the main extracted game folder OR the `maps/` subfolder inside it — it finds `maps/` automatically!)*

### How to unpack your legal Xbox *Halo: Combat Evolved* ISO
Download the free, open-source tool **`extract-xiso`**:
- https://github.com/XboxDev/extract-xiso/releases

- **Windows (no terminal needed):** Unzip `extract-xiso.exe`, then **drag and drop your legal Xbox `Halo.iso` directly onto `extract-xiso.exe`**. A new folder will appear next to it with a `maps/` folder inside!
- **macOS / Linux / Windows WSL2:** Open Terminal and run:
  ```bash
  extract-xiso -x "/path/to/your/Halo.iso"
  ```
  *(On macOS you can drag and drop your `.iso` file into Terminal right after `extract-xiso -x ` so you don't have to type the path!)*

When it finishes, remember where that extracted folder is — you'll pick it in Step 3.

### Which `.map` files do you need?

**For Multiplayer only (recommended to start — faster & smaller, ~45 MB):**
- `ui.map`
- `a30.map` *(used to extract the retail Banshee for Blood Gulch)*
- `beavercreek.map` *(Battle Creek)*
- `bloodgulch.map` *(Blood Gulch)*
- `hangemhigh.map` *(Hang 'Em High)*
- `chillout.map` *(Chill Out)*
- `wizard.map` *(Wizard)*
- `damnation.map` *(Damnation)*

**If you also want the playable Campaign missions (~180 MB total), also include:**
- `a10.map` *(The Pillar of Autumn)*
- `a30.map` *(Halo)*
- `b30.map` *(The Silent Cartographer)*

> **Don't mix in PC maps.** PC / Gearbox *Halo CE* `.map` files are version 7 and won't work. If you accidentally use one, our setup script will catch it and tell you.

---

## Step 2: Install the free build tools (one time only)

Open your **Terminal** app:
- **macOS:** Press `Command + Space`, type `Terminal`, press Enter.
- **Linux / WSL2 (Ubuntu):** Open the **Terminal** or **Ubuntu** app.

*(Windows users who don't have WSL2 yet: open PowerShell as Administrator, run `wsl --install`, restart your PC, then open **Ubuntu** from the Start menu and continue below.)*

### Option A: One-Command Automatic Installer (Recommended!)
Download this project and run `./install-tools.sh` — it automatically installs your OS build tools, **Rust**, **`cargo-psp`**, and **PSPDEV** in one shot:
```bash
git clone https://github.com/halo-handheld/halo-handheld.git
cd halo-handheld
./install-tools.sh
```
*(If you downloaded the `.zip` instead of using `git`, unzip it, `cd` into the unzipped folder, and run `./install-tools.sh`. On macOS, if Apple's Command Line Tools popup appears, click Install, let it finish, and run `./install-tools.sh` once more.)*

Close and reopen your terminal when it finishes, then jump straight to **Step 3**!

### Option B: Manual Install (Step by Step)

#### A. Install basic tools
- **macOS:**
  ```bash
  xcode-select --install
  ```
- **Linux / WSL2 (Ubuntu):**
  ```bash
  sudo apt update && sudo apt install -y build-essential git python3 pkg-config curl
  ```

#### B. Install Rust
Run this command and press Enter when asked (accept the defaults):
```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```
Then **close and reopen your terminal** so Rust is ready to use.

#### C. Install `cargo-psp` (lets Rust build for PSP)
```bash
cargo install cargo-psp
```

#### D. Install PSPDEV (packages the game into `EBOOT.PBP`)
Follow the official PSPDEV instructions for your computer here:
- https://pspdev.github.io/installation.html

Make sure `pspdev/bin` is on your `PATH` (for example, on macOS/Linux if you installed it to `~/pspdev`, add this line to your `~/.zshrc` or `~/.bashrc`, then reopen your terminal):
```bash
export PSPDEV="$HOME/pspdev"
export PATH="$PSPDEV/bin:$PATH"
```

---

## Step 3: Download this project and run the setup script

Download/clone this repository:
```bash
git clone https://github.com/halo-handheld/halo-handheld.git
cd halo-handheld
```

Now run **either** the easy **GUI window** or the **Terminal script**:

- **Option 1 — GUI window (point & click, recommended for beginners):**
  - **macOS:** Double-click **`Setup Halo Handheld.command`** (or run `./setup-gui.sh` in Terminal).
  - **Linux / WSL2 (Ubuntu):** Run `./setup-gui.sh` (opens cleanly in your browser — no extra installs needed!).
- **Option 2 — Terminal script:**
  ```bash
  ./setup.sh
  ```

Both options will:
1. Check that all tools are installed (and tell you clearly if anything is missing).
2. Ask if you want **Multiplayer only** (option 1) or **Campaign + Multiplayer** (option 2).
3. Ask where your `maps` folder is.
   - *Tip:* On Mac/Linux, you can **drag and drop** your `maps` folder straight into the terminal window and press Enter!
4. Verify every `.map` file is a valid original Xbox version 5 map.
5. Convert the maps into PSP packs and build **`EBOOT.PBP`**.
6. Put everything ready to copy inside: **`dist/HALO/`**

If you prefer passing everything in one command (great for power users):
```bash
# Multiplayer only
./setup.sh --maps ~/halo-maps --mode mp

# Campaign + Multiplayer
./setup.sh --maps ~/halo-maps --mode all

# Just check tools and map files without building yet
./setup.sh --maps ~/halo-maps --check-only

# Optional: also pre-configure a server browser address
./setup.sh --maps ~/halo-maps --master HOST:27450

# Optional: copy directly to a connected PSP Memory Stick
./setup.sh --maps ~/halo-maps --copy-to "/Volumes/PSP"
```

---

## Step 4: Copy the game to your PSP or PPSSPP

When `./setup.sh` finishes, you will have a folder at **`dist/HALO/`** containing `EBOOT.PBP` and `packs/`.

### On a real PSP (2000 / 3000 / Go)
1. Connect your PSP to your computer with a USB cable (select **USB Connection** on the PSP).
2. Open the PSP drive and go to `PSP/GAME/`.
3. Copy the entire **`HALO`** folder into `PSP/GAME/` so it looks like:
   ```text
   PSP/GAME/HALO/EBOOT.PBP
   PSP/GAME/HALO/packs/...
   ```
4. Safely eject your PSP.
5. On your PSP, open **Game → Memory Stick → Halo Handheld**.

### On PPSSPP (emulator)
1. Open PPSSPP → **Settings → System → PSP Model**: choose **PSP-2000/3000** (64 MB RAM).
2. Copy the entire **`HALO`** folder into PPSSPP's `PSP/GAME/` folder:
   - **macOS:** `~/.config/ppsspp/PSP/GAME/HALO`
   - **Linux:** `~/.config/ppsspp/PSP/GAME/HALO`
   - **Windows:** `Documents\PPSSPP\PSP\GAME\HALO`
3. Launch **Halo Handheld** from PPSSPP's Games menu.

---

## Step 5 (Optional): Override the Server Browser Directory

Public servers are discovered automatically via the built-in default directory. Only create `master.txt` if you want to point at a **custom or self-hosted** directory:
1. Save a single line (`HOST:27450` or `IP:27450`) inside `PSP/GAME/HALO/master.txt` (or pass `--master HOST:27450` to `./setup.sh`).
2. In the game, open **Multiplayer → Server Browser**.

To turn discovery off completely, put `off` in `PSP/GAME/HALO/discovery.txt`.

---

## Troubleshooting (Common Problems)

| Problem | Easy Fix |
| :--- | :--- |
| **"this looks like a PC/Gearbox map (version 7)"** | You copied `.map` files from the PC game. Use the `.map` files from the **original Xbox** version of *Halo: Combat Evolved* (version 5). |
| **"MISSING: bloodgulch.map"** (or another map) | Make sure all required `.map` files are directly inside the folder you chose (not inside a subfolder). |
| **"cargo: command not found"** | Close and reopen your terminal after installing Rust. If it still says that, run `source "$HOME/.cargo/env"`. |
| **"mksfo / pack-pbp not found"** | PSPDEV isn't on your `PATH`. Make sure you installed PSPDEV and added `pspdev/bin` to your `PATH`, then reopen your terminal. |
| **Permission denied when running `./setup.sh`** | Run `chmod +x setup.sh tools/build-eboot.sh` and try `./setup.sh` again (or run `python3 tools/setup_game.py`). |
| **Game crashes on startup or runs out of memory** | You need a **PSP-2000/3000/Go** (64 MB RAM). Original PSP-1000 is not supported. On PPSSPP, set **PSP Model** to **PSP-2000/3000**. |
| **Server browser is empty on a real PSP** | Verify your PSP passes **Network Settings → Infrastructure Mode → Test Connection** on a **2.4 GHz** Wi-Fi network (with ARK-4/ARK-5 WPA2 enabled if needed), check any on-screen error code in [docs/error-codes.md](error-codes.md), and confirm you haven't set an invalid `master.txt` or `discovery.txt`. |
| **First build feels slow** | Totally normal! The first time Rust compiles everything, it takes a few minutes. Future builds are much faster. |

---

## Only want server map packs?

If you're only hosting a dedicated server and don't need `EBOOT.PBP`, you can skip installing `cargo-psp` and `PSPDEV` and just run:
```bash
./setup.sh --maps ~/halo-maps --packs-only --mode mp
```
That creates only `dist/HALO/packs/`, ready to mount into `halo-server`.
