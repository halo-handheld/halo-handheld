# halo-psp-port

Native `#![no_std]` Rust port of **Halo: Combat Evolved** for the **Sony PlayStation Portable (PSP-3000, `MEMSIZE=1` 64 MB mode)**. License: AGPL-3.0-only.

## Dedicated multiplayer quick start

Run these commands from the **repository root**, the folder containing `Cargo.toml` and `tools/`. The server hosts one **1v1 Slayer** match with no bots. Both players join as clients. Use a trusted local network.

### First-time setup

For PPSSPP on macOS, complete [Setup](#setup) and check the local settings in [tools/dev.py](tools/dev.py). Set `MAPS_DIR` to the folder containing the original `.map` files, `HALO_DIR` to the installed game folder containing `packs/`, and `PPSSPP` to the emulator executable.

Run this once and again when the maps change. It prepares two private game copies under `target/ppsspp-pair/`.

```sh
python3 tools/dev.py pair prepare
```

If you only need the standalone server and already have matching cooked packs, skip preparation and use `--packs` below.

### Choose how to launch

| Players | Command |
| --- | --- |
| Two PPSSPP windows on one Mac | `python3 tools/dev.py pair dedicated` |
| Two local windows with simulated 50 ms and 200 ms round trips and 2% packet loss | `python3 tools/dev.py pair dedicated --rtt-ms 50 200 --loss-pct 2` |
| One PPSSPP window and a second device on the same Wi-Fi | `python3 tools/dev.py pair server-lan` |
| Two external devices, server only | `python3 tools/dev.py server --bind 192.168.1.42:27400` |

For **server only**, replace `192.168.1.42` with the host computer's LAN IPv4 address. The default UDP port is `27400`. Without `--bind`, the standalone server accepts connections only from the same computer. To use existing packs, append `--packs ./packs` and replace `./packs` with the directory containing the map folders.

Battle Creek (`beavercreek`) is the default. Append `--map bloodgulch` or `--map hangemhigh` to any launch command to change maps. The standalone server also accepts `--limit 15`, `--limit 25` or `--limit 50`.

### Join a match

1. Use the same game build and map packs on both devices. Open **Multiplayer → Dedicated Server**.
2. The launcher fills in the address for its PPSSPP windows. On another device, use **Up/Down** to highlight **Server IP** or **Port** and press **X** to open the PSP keyboard. Enter the values printed by `server-lan` and follow the keyboard’s **Finish** prompt.
3. Press **X** on **Save and Find Match**, select **SLAYER01**, then choose **Ready** on both devices to start the countdown.

**Multiplayer → Player Profile → Player Name** uses the same PSP keyboard. Press **X** to edit up to 12 characters. Letters are saved in uppercase.

See the [dedicated server guide](docs/dedicated-server.md) for controls, reconnecting and troubleshooting. The [first-to-15 test](docs/dedicated-server.md#play-through-a-complete-first-to-15-test) runs a scripted Battle Creek match in two PPSSPP windows, checks the final score and starts a rematch.

## Documentation

- [Public multiplayer and 24/7 hosting plan](docs/public-server-hosting-plan.md)
- [Cutscene motion, hangar staging and the Halo horizon](docs/cutscene-motion.md)
- [Campaign update, installation, crash tracing and replay results](docs/mission-update.md)
- [PSP launch investigation, hardware test and performance plan](docs/mission-launch-and-parity.md)
- [The Pillar of Autumn and Halo mission audit](docs/a10-a30-parity.md)

- [`PROJECT_SUMMARY.md`](PROJECT_SUMMARY.md) — Complete summary of architecture, metrics, milestones, subsystems, and verification status
- [`PROJECT_CONTEXT.md`](PROJECT_CONTEXT.md) — Deep technical context, porting findings, difficulties, and proven solutions
- [`MISSION_PORTING_PLAN.md`](MISSION_PORTING_PLAN.md) — Default 7-phase + 4-gate blueprint for porting missions to 1:1 Halo CE parity
- [`AGENTS.md`](AGENTS.md) — Always-on parity, visual stability, thermal, and real PSP-3000 hardware rules

## Setup

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # rustup
cargo install --locked --git https://github.com/overdrivenpotato/rust-psp \
  --rev 0aeb0b54fff77497959fc62ac4e433d382dd11d9 cargo-psp
```

`rust-toolchain.toml` pins the nightly; rustup installs it on first build.

## Build & Test

```sh
python3 tools/dev.py test      # Run host workspace tests
python3 tools/dev.py build     # Build stripped MEMSIZE=1 EBOOT.PBP (CARGO_BUILD_JOBS=1)
python3 tools/dev.py sync-psp  # Sync EBOOT.PBP & cooked packs to /Volumes/PSP
```

Output: `target/mipsel-sony-psp/release/EBOOT.PBP` (staged to `~/.config/ppsspp/PSP/GAME/HALO/EBOOT.PBP`). Copy it with `packs/` to `ms0:/PSP/GAME/HALO/` on a custom-firmware PSP-3000, or run in PPSSPP.

## Active Scope

- **Campaign Missions:** **The Pillar of Autumn (`a10`)**, **Halo (`a30`)**, and **The Silent Cartographer (`b30`)** (remaining missions `a50`–`d40` next via `MISSION_PORTING_PLAN.md`).
- **Dedicated multiplayer** supports 1v1 Slayer on Battle Creek, Blood Gulch and Hang 'Em High.
- **Local multiplayer:** **Blood Gulch (`bloodgulch`)** and **Battle Creek (`beavercreek`)** with customizable Team Slayer / FFA bots, 8 CLUT armor colors, vehicles (Warthog, Ghost), Sniper `2X`/`10X`, Frag/Plasma grenades, and PSP Scoreboard.
- **Hardware / Testing:** Targeting **PSP-3000** (64 MB mode via `MEMSIZE=1`) at **30 FPS**. Hardware launch and mission completion still need confirmation. Historical performance figures describe individual runs.
