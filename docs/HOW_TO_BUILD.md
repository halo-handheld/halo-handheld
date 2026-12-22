# How to Build Halo Handheld for PSP (Beginner Guide)

This guide walks you through turning **your own legal copy of Halo: Combat Evolved (original Xbox)** into a playable PSP game folder (`HALO/`).

No coding experience is needed. Just copy and paste the commands one step at a time.

> **Important Legal Note:** This project does **not** include, link to, or download any Halo game files. You must own a legal copy of the **original Xbox** version of *Halo: Combat Evolved*. Everything happens privately on your own computer.

---

## How this works (in plain English)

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
- **Custom Firmware:** **ARK-4** — https://github.com/PSP-Archive/ARK-4
- **WPA2 Patch Enabled:** Built directly into recent ARK-4 builds — turn **WPA2** ON in **ARK-4 CFW Settings** (or add `always, wpa2, on` to `SETTINGS.TXT` — see https://github.com/PSP-Archive/ARK-4).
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

**For Multiplayer only (recommended to start — faster & smaller, ~35 MB):**
- `ui.map`
- `beavercreek.map` *(Battle Creek)*
- `bloodgulch.map` *(Blood Gulch)*
- `hangemhigh.map` *(Hang 'Em High)*
- `chillout.map` *(Chill Out)*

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
git clone https://github.com/halo-handheld/ce-handheld.git
cd ce-handheld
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
git clone https://github.com/halo-handheld/ce-handheld.git
cd ce-handheld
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

## Step 5 (Optional): Online Multiplayer Server Browser

To browse online lobbies without typing IP addresses:
1. Ask the server host for their directory address (format: `HOST:27450`).
2. Save that single line inside a plain text file named `master.txt` inside `PSP/GAME/HALO/` (or pass `--master HOST:27450` to `./setup.sh`).
3. In the game, go to **Multiplayer → Dedicated Server**.

*(No public server IP is hardcoded into the open-source repository.)*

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
| **Server browser is empty on a real PSP** | Check that `PSP/GAME/HALO/master.txt` has the right address and that your PSP is connected to a **2.4 GHz** Wi-Fi network (original PSP hardware cannot see 5 GHz Wi-Fi). |
| **First build feels slow** | Totally normal! The first time Rust compiles everything, it takes a few minutes. Future builds are much faster. |

---

## Only want server map packs?

If you're only hosting a dedicated server and don't need `EBOOT.PBP`, you can skip installing `cargo-psp` and `PSPDEV` and just run:
```bash
./setup.sh --maps ~/halo-maps --packs-only --mode mp
```
That creates only `dist/HALO/packs/`, ready to mount into `halo-server`.
