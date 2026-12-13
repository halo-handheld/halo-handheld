# Real-hardware gotchas: fine on PPSSPP, freezes on the PSP

The PSP's CPU runs ahead of the GE and has a real write-back data cache; PPSSPP couples CPU and GE much more
tightly, has no cache model, allows more memory and more open files, and ignores most bad accesses. So a build can be
clean in the emulator and hard-freeze on the console. Use PPSSPP for yes/no questions (boots, renders, no crash
line); take every time, memory and stability verdict from hardware [measured: PSP-3000, recompiled game].

**Signature of a hardware hazard (not a logic bug):** frame rate was fine, then a clean hard freeze mid-action; the
log stops cleanly with no miss / evict / out-of-memory line and the caches well under budget. That pattern points at
a GE / cache / memory-stick race first. Check this list in order.

Related: GE detail in [rendering.md](rendering.md), memory layout and partitions in [memory-map.md](memory-map.md),
card I/O in [file-io-memory-stick.md](file-io-memory-stick.md), exit and power-offs in
[power-exit-sleep.md](power-exit-sleep.md).

## 1. CPU writes into memory the GE may still be reading

### 1a. VRAM as a texture cache
Copying texels into a VRAM slot while the GE may still be sampling that slot for the previous frame is a
read/write hazard -> freeze. Either do not cache textures in VRAM, or double-buffer the slots and wait for the GE
(`sceGuSync` / a GE signal) before reusing one. A streaming map engine measured no frame-rate loss after dropping its
VRAM texture cache, so the win was not worth the hazard [measured: PSP-3000, streaming map engine].

### 1b. Vertex buffers reached by pointer
`sceGuDrawArray` stores a pointer in the display list, not a copy, and the GE runs the list later
[public: pspsdk src/gu/sceGuDrawArray.c]. A CPU-skinning path that writes every instance into one shared static
buffer makes every instance in the frame draw with the last instance's pose - on hardware only, because PPSSPP runs
lists nearly synchronously. Seen twice in one port (all remote players playing one animation; one actor drawn with
another's mesh) [measured: PSP-3000, large 3D game port].
Rule: a buffer referenced by a list lives until the GE has executed that frame and is never shared between
instances. Fixes: per-instance buffers, per-slot pose caches, or GE hardware skinning (bone matrices travel in the
list by value).

### 1c. GE state leaks between passes
GE registers persist across `sceGuStart`; a new list does not reset them [practice]. A pass that left a fixed-factor
blend enabled showed only a tint in PPSSPP and froze the GE on the console when the object came back on screen
[measured: PSP-3000, large 3D game port]. Every block that touches blend / alpha test / cull / texture scale restores
the neutral state at its end; draw the 2D HUD in its own list with a full state reset at its start. Details:
[rendering.md](rendering.md).

### 1d. A display list edited in place and replayed after `sceGeRestoreContext`
Replaying a list you edited in place can silently run the old words. To restore RADR1/RADR2, `sceGeRestoreContext`
does a cached read-modify-write of the word at `radr - 4` in the old list: it writes a CALL there, writes the line
back, runs it, writes the old word back and writes the line back again [derived: our firmware analysis of retail
6.61, ge.prx]. If that 64-byte line sits in the CPU D-cache with **stale** contents (you edited the list through the
uncached mirror `| 0x40000000` after the line had been cached; the driver's own previous `RestoreContext` is enough
to cache it), the write-back puts the old line back into RAM and erases every edit in that line.
- Measured over 3 runs: stale line and the edit in that line, 0 of 348 replays correct (the edit erased 564 times);
  edit outside the line, or no stale line, all correct [measured: PSP-3008, GEIP]. The PSP-1000 gives the same
  result (1 of 348 correct, 563 erased): the effect does not depend on the model [measured: PSP-1000, GEIP]. An
  earlier GEIP variant that wrote back and invalidated the buffers before each cell passed everything on both.
- **Rule: never mix cached and uncached access to one display-list line.** Two safe ways, both 72/72 on hardware
  [measured: PSP-1000 and PSP-3008, GEIP]:
  (a) edit through the cached pointer, then `sceKernelDcacheWritebackRange`;
  (b) before every `sceGeRestoreContext`, `sceKernelDcacheInvalidateRange` the lines holding `ctx[+12] - 4` and
  `ctx[+16] - 4` (RADR1/RADR2 in the saved `SceGeContext`), and only if the CPU never wrote those lines through the
  cache, or the invalidate throws that data away.
  Replaying a **copy** at a different address is the simplest safe default: the saved context points into the
  original, not into the copy. Per-pass GE timing by replay: [optimization-profiling.md](optimization-profiling.md).
- PPSSPP has no D-cache, so it always shows the edit working.
- The GE driver does no write-back of its own on `sceGeListEnQueue` [public: uofw src/kd/ge/ge.c]. The CALL you may
  see in the GE's command shadow after a restore (0x0A802C08 in our runs) is a GE register, not RAM: the word in
  RAM read back as the original command in every replay [measured: PSP-1000, GEIP].

## 2. Cache coherency: write back, barrier, publish the pointer last

A loader thread that fills a buffer the GE or another thread will read:

```c
sceKernelDcacheWritebackRange(buf, nbytes);   /* push dirty lines to RAM */
__sync_synchronize();                          /* full barrier */
res->ptr = buf;                                /* publish LAST */
```

Without it the GE reads stale lines -> garbage geometry or textures, or a freeze. "Publish the pointer last, after
write-back and barrier" is the rule for every producer/consumer hand-off [practice]. The reverse direction (GE or DMA
wrote, CPU reads) needs `sceKernelDcacheInvalidateRange` before the read, on a range aligned to the 64-byte cache
line so no neighbouring data shares an invalidated line [public: pspsdk src/user/psputils.h; PSP cache how-to (uofw
upspd mirror)].

## 3. Heap and partition hazards

### 3a. Heap-lock contention between threads
`malloc` / `memalign` / `free` share one heap lock. A worker mid-allocation and the main thread freeing at the same
moment -> the main thread blocks -> visible stall. Do all streaming allocation and free on the worker; the main thread
only reads published pointers and marks slots for the worker to free. See
[streaming-architecture.md](streaming-architecture.md) (deferred free) [measured: PSP-3000, streaming map engine].

### 3b. newlib's `__malloc_lock` hooks must be recursive
newlib re-enters `__malloc_lock` from the same thread on some paths (seen: `free` merging into the top chunk, then the
trim path locks again). A plain binary semaphore behind the hooks deadlocks that thread inside an innocent `free()`,
and every other thread at its next allocation. The trigger depends on heap layout: dormant for many builds, then a
deterministic hang at the same frame after an unrelated boot-time allocation moved the top chunk
[measured: PSP-3000, large 3D game port]. Holder + depth lock:

```c
static SceUID sema = -1;               /* created at boot: sceKernelCreateSema("heap", 0, 1, 1, NULL) */
static volatile int holder, depth;
void __malloc_lock(struct _reent *r) {
    if (sema < 0) return;
    int me = sceKernelGetThreadId();
    if (holder == me) { ++depth; return; }      /* re-entry from the same thread */
    sceKernelWaitSema(sema, 1, 0); holder = me; depth = 1;
}
void __malloc_unlock(struct _reent *r) {
    if (sema < 0) return;
    if (--depth > 0) return;
    holder = 0; sceKernelSignalSema(sema, 1);
}
```

How it was found: a scripted route + a heartbeat watchdog naming the stuck phase + lock-holder tags printed by the
watchdog. `holder == the waiting thread's own id` is the proof of a self-deadlock.

### 3c. Fragmentation near the RAM ceiling
Big per-chunk `memalign`s of varying sizes fragment the heap; a large contiguous request fails with enough total free
memory. Keep real headroom, show free / largest block in the debug HUD, prefer per-chunk arenas that free whole
blocks [measured: PSP-3000, streaming map engine].

### 3d. A "take everything" heap starves the user partition
Sizing the newlib heap to all free memory leaves the user partition near zero. `malloc` and
`sceKernelTotalFreeMemSize` still look healthy, while everything allocated outside newlib fails or hangs: thread
stacks, file-open buffers, `sceKernelAllocPartitionMemory`. Signature: a 1 MB `memalign` succeeds and the next `fopen`
of a 30 KB file wedges [measured: PSP-3000, streaming map engine]. The same on another model: with
`PSP_HEAP_SIZE_KB(-1)` (1 KB left outside the heap) `fgets` returned nothing and `fread` hung
[measured: PSP-3008, an engine]; `-4096` fixed it on that project's older pspsdk, where `-N` meant all free memory
minus N KB. On modern pspsdk (libcglue) any negative size keeps only `PSP_HEAP_THRESHOLD_SIZE_KB` (default 512 KB)
outside the heap [public: pspsdk src/libcglue/glue.c], so write both `PSP_HEAP_SIZE_KB(-4096)` and
`PSP_HEAP_THRESHOLD_SIZE_KB(4096)` (right on either) [public: pspsdk src/user/pspmoduleinfo.h] and log the
partition figure next to the heap figure.

### 3e. Thread stacks come from the partition, not the heap
`sceKernelCreateThread` takes the stack from the user partition. Threads created during boot live; threads created
later fail with `0x80020190` (`SCE_KERNEL_ERROR_NO_MEMORY`, [public: pspsdk src/user/pspkerror.h]) while the log shows
megabytes of free heap. Shrinking the stack does not help when the remainder is ~16 KB. Fix: reserve partition memory
at the top of boot and hand it out through a create-thread wrapper. Before taking that remainder, find out who already
lives on it: a first fix reserved 200 KB and starved the streaming threads (no world on screen)
[measured: PSP-3000, large 3D game port]. Every failure branch of an I/O or audio path must log.
Details: [memory-map.md](memory-map.md).

### 3f. PPSSPP gives more memory than the device
Same EBOOT, 64 MB mode: ~47.9 MB free in PPSSPP vs ~42.8 MB on the console [measured: PSP-3000, PC game client port];
another port saw ~5,120 KB more in the emulator [measured: PSP-3000, recompiled game]. Budget from hardware logs; on
the emulator, allocate a ballast block at boot so its heap matches the device.

### 3g. GCC removes "is there room?" probes
`p = malloc(n); if (p) free(p);` has no visible effect and may be deleted, so the probe always says yes. One port's
streamer never refused a job and died of out-of-memory at world entry [measured: PSP-3000, PC game client port]. Write
`void *volatile p = malloc(n); if (p) { ((volatile char *)p)[0] = 0; free(p); }`.

### 3h. A partition-5 allocation hangs every system dialog
User mode is allowed to call `sceKernelAllocPartitionMemory(5, ...)` (the volatile partition), and the call succeeds.
Afterwards every `sceUtility` dialog (message box, on-screen keyboard, save data) hangs in its init state until the
program exits: `InitStart` returns 0, the status stays 1, and an abort returns 0x80110001. A probe that frees the
block at once is enough. Proven by bisection: the unchanged PSPSDK message-dialog sample shows its dialog; the same
sample plus one partition-5 alloc/free probe never does [measured: PSP-3008, MEMMAP]. PPSSPP does not show it.
Reach that memory only through `sceKernelVolatileMemLock` / `TryLock`, and release that lock before any dialog
([memory-map.md](memory-map.md) section 6).

## 4. Thread priorities

The scheduler is strict priority and a **lower number is a higher priority** [public: pspsdk src/user/pspthreadman.h].
A worker parked below everything starves exactly when it matters (a collision loader fell to ~0.1 MB/s while the main
thread ran 50 ms frames) [measured: PSP-3000, large 3D game port]. The exit/HOME callback thread must sit above the
game thread or HOME does nothing while the game thread spins. See
[streaming-architecture.md](streaming-architecture.md) for loader priorities and boosts.

## 5. Memory-stick writes during play

A per-frame `fflush`, a profiler CSV append or a screenshot dump to the card, while assets stream from the same card,
stalls or freezes. One in-frame log write took 107 ms [measured: PSP-3000, recompiled game]; over a 340 s run logging
cost 42.2 s (worst single write 1.58 s) against 44.8 s for the whole streaming system
[measured: PSP-3000, large 3D game port]. Gate runtime file I/O behind a debug flag, buffer the log and commit it from
another thread. The open-file limit (~8-9 extra handles on the device, 60 in PPSSPP) is a separate freeze source.
Both in [file-io-memory-stick.md](file-io-memory-stick.md).

## 6. Things PPSSPP tolerates that fault on the device

- **Out-of-bounds accesses.** PPSSPP can ignore bad memory accesses; the device faults. Treat any OOB as a real bug
  and test memory-touching changes on hardware [public: PPSSPP source, "IgnoreBadMemAccess" setting]. An engine ran
  600 frames in PPSSPP and crashed at once on a PSP-3008; unaligned stores, which fault on the real CPU, also pass in
  the emulator [measured: PSP-3008, PSPBench]. Writes past the end of VRAM do not fault on the device either: they
  wrap to its start ([memory-map.md](memory-map.md) section 2).
- **Hand-written VFPU asm.** PPSSPP does not model Allegrex pipeline hazards or a register held live across two
  separate `__asm__` blocks; a VFPU skin blend rendered identically in the emulator and distorted on the console, and
  measured no gain anyway [measured: PSP-3000, large 3D game port]. Prefer the vetted libraries (`libpspgum_vfpu`,
  `libpspmath`). Threads that touch the VFPU need `PSP_THREAD_ATTR_VFPU` [public: pspsdk src/user/pspthreadman.h].
  See [vfpu-math.md](vfpu-math.md).
- **Reading an FPU register before writing it traps, and can power the console off.** The firmware starts threads with
  FCR31 = 0x00000E00 (traps enabled for invalid operation, divide-by-zero and overflow) and with the FPU registers
  holding the signalling NaN 0x7F800001 (the saved thread context shows this for the main and the idle thread).
  Hand-written code that accumulated into `$f0..$f7` without writing them first raised an invalid-operation trap on
  its first `add.s`, and a PSP-1000 switched itself off: no freeze, no crash screen. The same program with every FPU
  and VFPU register written before use and the trap enables cleared ran clean
  [measured: PSP-1000 and PSP-3008, PSPBench PROFK]. PPSSPP reports the same FCR31 but never traps
  [measured: PPSSPP, same program]. Compiled C writes its registers before reading them, so the measured risk is
  inline or hand-written asm; whether a float divide-by-zero or overflow in compiled code also traps under these
  enables was not tested. Fix: write every register before use; optionally, at the start of a thread that does
  float maths, clear the enables and causes and set flush-to-zero:
  `cfc1 f, $31; f = (f & ~0x0003FF80) | (1 << 24); ctc1 f, $31` (FCR31 then reads 0x01000000)
  [measured: PSP-1000 and PSP-3008, PROFK; derived from the MIPS FCSR layout].
  - Interrupt handlers run with CU1/CU2 off and FCR31 = 0: do not use the FPU or the VFPU in a VTimer or alarm
    handler [public: uofw src/kd/interruptman/start.S; not checked on 6.61].
  - `NaN * NaN` sets Invalid in FCR31 [public: pspautotests tests/cpu/fpu, expected output recorded on hardware].
    Whether a *quiet* NaN operand traps under FCR31 = 0x00000E00 is not yet measured by us, so the rule stands:
    write every FPU register and clear the trap enables before FPU code.
  - The VFPU ignores FCR31: it always rounds to nearest and flushes denormals to zero
    [public: pspautotests tests/cpu/vfpu/fcr31]; see [vfpu-math.md](vfpu-math.md).
- **Large triangles.** A triangle too large on screen can vanish intermittently while the camera turns, on hardware
  and not in some emulator backends; pre-split world geometry and change tessellation and the near plane together.
  Separately, edges spanning more than ~2730 px in projected Y draw extra pixels
  [measured by the PPSSPP team on a PSP]. Both in [rendering.md](rendering.md).
- **Upper VRAM on the Slim.** PSP-2000/3000 have 4 MiB of eDRAM but the system enables 2 MiB; a kernel helper can
  call `sceGeEdramSetSize` [public: uofw include/ge_kernel.h]. PPSSPP loads the helper and returns a positive UID
  anyway, and maps the upper 2 MiB as a mirror of the lower half. Detect by probe: trust only
  `sceGeEdramGetSize()` reporting 4 MiB after the call; gate every upper-half use on it; keep framebuffers in the
  lower 2 MiB; load the helper once at boot before GE init, never on a live scene
  [measured: PSP-3000, streaming map engine]. Calling an unresolved import (helper absent) crashes.

## 7. Crash catchers and the firmware's own exceptions

A catcher installed as a priority exception handler sees more than your crashes [measured: PSP-3000, PC game client
port]:

- **The firmware's own `break`.** On fw 6.6x a `break 0` inside kernel code, in a context that is not yours, fired at
  boot and at world entry. Passing it down the handler chain killed the console at boot (log cut, no report). Park
  that context silently (interrupts on, spin) and draw nothing: the game runs on.
- **Lazy FPU/VFPU enabling.** A thread's first FPU (or VFPU) instruction raises exception 11 "coprocessor unusable"
  [public: uofw include/exceptionman.h] with Cause.CE = 1 (VFPU: 2); the firmware handles it by enabling the
  coprocessor. A handler at priority 0 must chain CE = 1/2 to the firmware and report only CE = 0. Otherwise every
  new thread "crashes" and stays parked (sound thread dead, crash screen flashing at boot).
- Copies of a catcher drift between projects; before reuse, diff it against the newest copy and take both fixes.
  For symbols prefer `psp-addr2line -f -C -e <unstripped .elf>` over a map-file lookup (a map lacks many local
  symbols and named the neighbour function) [measured: PSP-3000, PC game client port]. See
  [debug-tools.md](debug-tools.md).

## 8. A hang that looks like a power-off

With nothing calling `scePowerTick` in the frame loop, only pad input resets the auto-sleep / auto-off timers; a
wedged main thread stops feeding them and the console later switches itself off. "Black screen, then it powered off"
reads as two faults and is one [measured: PSP-3000, streaming map engine]. Call
`scePowerTick(PSP_POWER_TICK_ALL)` once per frame (user mode, `-lpsppower`) [public: pspsdk src/power/psppower.h]; it
prevents nothing, it stops the hang from disguising itself. A kernel-mode hang (interrupts off, a wait without
timeout) is a different case: the watchdog ends it with a real power cut - see [power-exit-sleep.md](power-exit-sleep.md).

## 9. Debug screen and emulator display quirks

- **`pspDebugScreenInitEx` clears its whole target buffer on every call** [public: pspsdk src/debug/scr_printf.c].
  Calling it per frame to retarget the HUD erases the frame you just rendered. Call it once at start; per frame use
  only `pspDebugScreenSetBase(front_buffer)` and `pspDebugScreenSetXY`.
- **PPSSPP backend quirk.** On some PC installs one hardware backend (D3D11) drew nothing for a homebrew GE stream and
  did not composite CPU writes to VRAM (HUD invisible), while the software renderer was correct
  [measured: PPSSPP, homebrew test program]. If PPSSPP shows nothing, switch renderer before suspecting your list.
- **Format checks against default data check nothing.** Vertex colour is `0xAABBGGRR` (R in the low byte)
  [public: pspsdk src/gu/pspgu.h, GU_ABGR]; a baker that packed RGBA the other way hid for years because every
  checked model was all-white, and white reads the same both ways [measured: PSP-3000, large 3D game port].

## The discipline

- Validate on hardware after every milestone, not at the end. Keep a dev-only per-second diagnostic log so a freeze
  shows the last state.
- When PPSSPP and hardware disagree, trust hardware and walk this list in order.
- A test program waits for a button before it exits; never exit automatically (see
  [power-exit-sleep.md](power-exit-sleep.md)).
- Method: [instrumentation.md](instrumentation.md).

## Sources

- pspsdk (https://github.com/pspdev/pspsdk): `src/power/psppower.h`, `src/user/pspmoduleinfo.h`,
  `src/user/pspkerror.h`, `src/user/pspthreadman.h`, `src/user/psputils.h`, `src/gu/pspgu.h`,
  `src/gu/sceGuDrawArray.c`, `src/debug/scr_printf.c`
- uofw (https://github.com/uofw/uofw): `include/exceptionman.h`, `include/ge_kernel.h`, `src/kd/ge/ge.c`,
  `src/kd/interruptman/start.S`
- pspautotests (expected outputs recorded on hardware): https://github.com/hrydgard/pspautotests (`tests/cpu/fpu`,
  `tests/cpu/vfpu/fcr31`)
- PSP cache how-to (2005), uofw upspd mirror
- PPSSPP (https://github.com/hrydgard/ppsspp) and its GE hardware notes (https://www.ppsspp.org/docs/psp-hardware/gpu/)
- PSPBench v1.0, report and observations; PROFK (FPU state of a new thread, `profk/README.md`, `results/profk/`):
  https://github.com/SandstoneDev/PSPBench
