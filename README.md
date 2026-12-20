# Halo Handheld (PSP Port Engine)

A native Rust game engine and dedicated multiplayer server targeting the Sony PlayStation Portable (PSP-2000/3000/Go, 64 MB RAM mode), written from scratch to run **Halo: Combat Evolved** map data natively on PSP hardware.

| Blood Gulch (MP) | Battle Creek (MP) | The Silent Cartographer (Campaign) |
| :---: | :---: | :---: |
| ![Blood Gulch](docs/screenshots/bloodgulch.png) | ![Battle Creek](docs/screenshots/battlecreek.png) | ![The Silent Cartographer](docs/screenshots/silent_cartographer.png) |

*Native 480×272 PSP captures running on user-supplied original Xbox Halo CE map data.*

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

## Quick Start

> **New here or non-technical?** Read the simple step-by-step **[Beginner Build Guide](docs/HOW_TO_BUILD.md)** and run **`./setup.sh`**! It checks your tools, verifies your legal original Xbox Halo CE `.map` files, converts them for PSP, and builds `EBOOT.PBP` into `dist/HALO/` automatically.

### 1. Easy All-in-One Setup (Recommended)
```bash
./setup.sh
```
This builds `halo-cook`, converts your own legal original Xbox Halo CE (version 5) `.map` files into `dist/HALO/packs/`, builds `EBOOT.PBP`, and (on macOS) even offers to copy it straight to your PSP.
See [docs/HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md) for simple instructions, Windows (WSL2) steps, and troubleshooting.

### 2. Run Host Tests
```bash
cargo test --workspace --exclude halo-psp
```

### 3. Build PSP Client (`EBOOT.PBP`)
Requires `pspdev` / `rust-psp` (`cargo-psp`):
```bash
./tools/build-eboot.sh
```

### 4. Build & Run Dedicated Server (`halo-server`) — *Optional, Not Needed to Play*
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
