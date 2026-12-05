# halo-psp-port

PSP port workspace. Plan: `~/Desktop/halo-psp-plan/PLAN.md`. License: AGPL-3.0-only.

## Setup

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # rustup
cargo install --locked --git https://github.com/overdrivenpotato/rust-psp \
  --rev 0aeb0b54fff77497959fc62ac4e433d382dd11d9 cargo-psp
```

`rust-toolchain.toml` pins the nightly; rustup installs it on first build.

## Build

```sh
cd crates/halo-psp && cargo psp --release
```

Output: `target/mipsel-sony-psp/release/EBOOT.PBP`. Copy it to `ms0:/PSP/GAME/HALO/` on a
custom-firmware PSP, or open it in PPSSPP.

## Active Scope

- **Levels:** Focusing on the first two campaign missions for now — **The Pillar of Autumn (`a10.map`)** and **Halo (`a30.map`)** (with `b30a` used for Phase 1 outdoor stress testing; other 8 missions deferred).
- **Hardware / Testing:** Targeting **PSP-3000** (64 MB mode via `MEMSIZE=1`), developing and verifying count gates in **PPSSPP** first.
