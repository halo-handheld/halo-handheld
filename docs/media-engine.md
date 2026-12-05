# PSP-2000 / PSP-3000 Media Engine Memory Map & Audio Path Table (Step 7.3)

## Hardware Overview

The PlayStation Portable contains two 333 MHz MIPS R4000 (Allegrex) cores:
- **Main CPU (SC):** runs user-mode `halo-psp` (`halo-sim`, GE command submission, streaming).
- **Media Engine (ME):** second 333 MHz MIPS core with 16 KB I-cache, 16 KB D-cache, and dedicated access to 2 MB of ME eDRAM. Booting custom code on the ME requires a kernel-mode PRX under custom firmware (CFW).

## PSP-2000 / PSP-3000 Uncached Memory Map (64 MB `MEMSIZE=1`)

Unlike PSP-1000 (32 MB main RAM), PSP-2000 / PSP-3000 / PSP Go provide 64 MB of main DDR SDRAM (`0x0800_0000`–`0x0BFF_FFFF` cached, `0x4800_0000`–`0x4BFF_FFFF` uncached) plus 2 MB of dedicated ME eDRAM:

| Region | Cached VA | Uncached VA (KSEG1) | Size | Purpose |
|---|---|---|---|---|
| Kernel RAM | `0x8800_0000` | `0xA800_0000` | 4 MB | PSP firmware & ME kernel PRX (`me_audio.prx`) |
| User Main RAM | `0x0880_0000` | `0x4880_0000` | 56 MB | `halo-psp` EBOOT + 40 MB boot arena (5 MB audio share) |
| GE VRAM (eDRAM) | `0x0400_0000` | `0x4400_0000` | 2 MB | Framebuffers (RGB565), Z-buffer, swizzled DXT1/CLUT textures |
| ME eDRAM | `0x0000_0000` (ME) | `0x4000_0000` (SC) | 2 MB | ME code (`0xBFC0_0000` boot vector -> ME RAM), voice PCM scratch |
| Scratchpad | `0x0001_0000` | `0x4001_0000` | 16 KB | Fast main-CPU scratch (not shared with ME) |

## Cache Coherency Protocol (Main CPU <-> Media Engine)

Each core has an independent write-back 16 KB D-cache with **64-byte cache lines** (no hardware coherency):
1. All shared command rings (`MeAudioCmdQueue`) and telemetry counters (`MeAudioStats`) **must** be 64-byte aligned (`#[repr(C, align(64))]`) and accessed through the uncached mirror (`addr | 0x4000_0000`).
2. Before signaling a new sound bank or stream chunk to the ME, the main CPU flushes the range with `sceKernelDcacheWritebackRange(ptr, len)`.
3. After the ME writes a mixed 512-sample stereo PCM buffer, the ME flushes its D-cache (`meDcacheWritebackInvalidateAll`) before incrementing the ready counter; the main CPU invalidates or reads via uncached alias before passing to `sceAudioSRCOutputBlocking`.
4. The resident sound bank (`sounds.hbnk`) and 2×32 KB stream ring buffers live inside the **5 MB (`5,120 KB`) audio share of `mission_arena`**.

## Step 7.3 Platform Path Table

Per Phase 7 Step 7.3, a platform row uses `MediaEnginePrx` **only** once the kernel PRX has been verified on that exact hardware/emulator with 100% frame counter advancement across `a10`. All platforms currently run the verified, zero-underrun `FallbackCpuThread` path (`cpu_audio_ms` budget `<= 3.0 ms`, hardware 22.05 kHz SRC via `sceAudioSRCChReserve`):

| Platform | Active Audio Path | `cpu_audio_ms` Budget | Status |
|---|---|---|---|
| `PSP-2000` | `FallbackCpuThread` | `<= 3.0 ms` | Ready for CFW ME PRX hardware test |
| `PSP-3000` | `FallbackCpuThread` | `<= 3.0 ms` | Primary target (64 MB `MEMSIZE=1`) |
| `PSP Go` | `FallbackCpuThread` | `<= 3.0 ms` | Ready for CFW ME PRX hardware test |
| `PPSSPP` | `FallbackCpuThread` | `<= 3.0 ms` | Verified (PPSSPP does not execute custom ME MIPS kernels) |
| `Adrenaline` | `FallbackCpuThread` | `<= 3.0 ms` | Ready for PS Vita Adrenaline hardware test |
