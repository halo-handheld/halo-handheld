# halo-psp-port

Native `#![no_std]` Rust port of **Halo: Combat Evolved** for the **Sony PlayStation Portable (PSP-3000, `MEMSIZE=1` 64 MB mode)**. License: AGPL-3.0-only.

## Documentation

- [Host or join a dedicated Slayer match](docs/dedicated-server.md)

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
- **Multiplayer:** **Blood Gulch (`bloodgulch`)** and **Battle Creek (`beavercreek`)** with customizable Team Slayer / FFA bots, 8 CLUT armor colors, vehicles (Warthog, Ghost), Sniper `2X`/`10X`, Frag/Plasma grenades, and PSP Scoreboard.
- **Hardware / Testing:** Targeting **PSP-3000** (64 MB mode via `MEMSIZE=1`) at **30 FPS**. Hardware launch and mission completion still need confirmation. Historical performance figures describe individual runs.
