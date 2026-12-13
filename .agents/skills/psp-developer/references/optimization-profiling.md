# Optimization and profiling: find the wall before you push on it

A PSP frame is limited by one of three things: the main CPU, the GE, or the vblank wait (you are
already done and idle). Which one it is depends on the program, and the emulator cannot tell you.
Measure on the device first, then pick levers. Discipline for proving a change on hardware is in
[instrumentation.md](instrumentation.md).

Tags `[measured: PSP-3008, GEBENCH]`, `GESAMPV` and `MEMBENCH` refer to PSPBench v1.0
(https://github.com/SandstoneDev/PSPBench): one PSP-3008 (TA-095v2), firmware 6.61 with ARK, at 333/166 MHz unless
a number says "443" (ARK's "443" setting: CPU and Media Engine at ~454 MHz real). Raw logs and sources are in
that repository. `PROFV2`, `PROFGE`, `PROFK` and `CMPBENCH` are later PSPBench suites that ran on a PSP-1000 and a
PSP-3008 (firmware 6.61 with ARK, 333/166); their logs are in `results/` there.

## 1. Both walls happen: two measured cases

**Case A - GE / fill bound (a streaming 3D map engine).**
- GE time on hardware was tens of ms per frame, above 150 ms in dense, overdrawn scenes
  [measured: PSP-3000, streaming map engine]. The same frame showed ~13 us of GE time in PPSSPP and
  30-48 ms on the device [measured: PSP-3000, streaming map engine].
- The GE also pays per triangle, not only per pixel: ~0.455 us per triangle on props, from three
  scene points on one straight line [measured: PSP-3000, streaming map engine]. Triangle count, LOD
  and far-layer simplification move GE time too.
- Rendering the world to a smaller target and upscaling took GE time from 21.9 to ~13 ms and the
  frame rate from 24 to 27-30 fps [measured: PSP-3000, streaming map engine] (section 10).

**Case B - CPU / memory bound (a large recompiled game).**
- Scripted outdoor runs took 55-62 ms per frame. The GE was not the limit: real GE time 6.4 ms
  (interior) to 12.7 ms (outdoor route), CPU wait for the GE at the flip 0.7-1.0 ms
  [measured: PSP-3000, recompiled game].
- The CPU retired ~161 M instructions per second at CPI 2.6-2.9, about half of the busy cycles
  stalled on memory (~80 cycles per miss), and the profile was flat
  [measured: PSP-3000, recompiled game] (section 6).

| Part of the frame, ms | Driving | On foot |
|---|---|---|
| Whole frame | 61.9 | 55.7 |
| 3D back-end (native draw path) | 17.4 | 17.2 |
| Render-list walk (translated) | 14.1 | 13.3 |
| Game logic (translated) | 14.6 | 13.2 |
| Effects / HUD | 9.2 | 8.5 |
| Runtime / system | 4.1 | 2.7 |
| Streaming | 2.4 | 0.7 |

[measured: PSP-3000, recompiled game]. Floor with every visual cut and no traffic: 50.6 ms
(19.8 fps). Halving the population density saved 18.6 ms; one moving actor cost ~1 ms (logic,
animation, draw) [measured: PSP-3000, recompiled game]. The large remaining levers changed the game
(density, draw distance, detail), so they were offered to the user as options [practice].

Lesson: a homebrew renderer with simple logic tends to hit the GE; a big ported or translated code
base tends to hit the CPU. Do not assume either - measure [practice]. Since the GE could be measured
properly (frame replay, section 5), most ports profiled on hardware spent most of their frame on the
CPU: the streaming map engine of case A ~60 % CPU in a later 41 ms frame, another port CPU-bound on its full
map, a 2D port capped by vsync with the GE nearly idle [measured: PSP-3000/3008, several ports]; and a
synthetic GTA-like frame needs only 3.7 ms of GE time (section 10). The counter-example is real too: that
other port's small 1510-object map ran at frame = GE time + 2.7 ms [measured: PSP-3008, one port]. The
step-by-step audit that turns this into a verdict and a lever list is [port-self-audit.md](port-self-audit.md).

## 2. The emulator gives booleans, not costs

- PPSSPP's GE cost is close to zero, so a PPSSPP profile always looks CPU bound
  [measured: PSP-3000, streaming map engine, vs PPSSPP].
- Its CPU numbers were ~2.5x optimistic, and relative costs differ too: rewriting `sceGum*` calls as
  direct `sceGuSetMatrix` measured -67 % in the emulator and ~-10 % on hardware
  [measured: PSP-3000, streaming map engine].
- It has no cache model: a 13-20 KB native path called between pieces of game code cost 13.5 us per
  mesh in PPSSPP and 55 us on the device [measured: PSP-3000, recompiled game].
- Accessing the hardware counter registers crashes it [measured: PPSSPP, recompiled game].

Use PPSSPP for "does it run / render / crash"; take every number from the device
([instrumentation.md](instrumentation.md) section 1).

## 3. Frame model and the vsync trap

Split one frame (end of previous frame -> end of this one) into:
- `build`: update + display-list build, up to `sceGuFinish`;
- `ge_tail`: the `sceGuSync` wait. In immediate (direct) mode the GE runs while the CPU builds, so
  this is only the tail of the GE work; a shrinking tail can mean the CPU got slower [derived];
- `vbl`: vblank wait + swap.

Compare **work = frame - vsync wait**, never raw frame time. At 60 Hz with vsync, 37 ms and 45 ms of
work both show as a 50 ms frame [derived], so "turning X off didn't change the frame" proves
nothing. A conclusion "it's fill, not triangles" was once read off vsync-quantized frame times and
was wrong (the per-triangle cost in section 1 was found afterwards) [measured: PSP-3000, streaming map engine].

CPU load per frame: `1 - delta(idleClocks) / delta(frame)` from `sceKernelReferSystemStatus`
[public: pspsdk src/user/pspthreadman.h]; it works in user mode on a retail unit
[measured: PSP-3000, PC game client port].

## 4. Per-phase profiler with a bottleneck verdict

Instrument the frame into phases and log a summary each interval (dev build, rare flush):
- `collect` (cull / frustum / distance scan), `sort`, `req` (streaming requests), `draw` (list build
  + draw calls), `cpu_us` (whole CPU frame), `ge_us` (GE time, see section 5), streaming health
  (miss %, evictions per frame, hitch %).
- Print a verdict so the fix is obvious [practice]:
  - hitch % high -> STREAMING (prefetch radius, budget, coalesced reads);
  - `ge_us` dominant (device only) -> GE / FILL (draw distance, overdraw, screen coverage, triangles);
  - `draw` >> `collect` -> CPU-DRAW (fewer instances, precomputed matrices, fewer submeshes);
  - many culled but slow -> CPU-CULL (cull whole cells before instances);
  - else -> balanced.
- Headroom check: if `cpu_us + ge_us` is far under the budget (say 3 ms of 33 ms), you are vsync
  capped and the biggest phase is not a bottleneck. Spend the headroom instead [practice].
- At boot, log CPU / bus MHz (`scePowerGetCpuClockFrequency`, `scePowerGetBusClockFrequency`
  [public: pspsdk src/power/psppower.h]), free heap (`sceKernelMaxFreeMemSize`,
  `sceKernelTotalFreeMemSize` [public: pspsdk src/user/pspsysmem.h]) and the budgets you derived.

### Zones on the device

- Clock: `sceKernelGetSystemTimeLow` (1 us) [public: pspsdk src/user/pspthreadman.h]. It is a
  syscall: calling `sceKernelGetSystemTimeWide` 2-4 times per instance added whole milliseconds to
  the phase it measured [measured: PSP-3000, streaming map engine]. Time per phase or pass, never per
  instance.
- **Cheapest timestamp: `syscall 0x10` returns CP0 Count in user mode, in one instruction**
  [measured: PSP-1000 and PSP-3008, SCCOUNT] [derived: our firmware analysis of retail 6.61, interruptman]
  [public: uofw src/kd/interruptman/interruptman.c, the primary syscall table].
  - Syscall codes 0-63 go straight to the interrupt manager's primary table without a mode check; entry 0x10 is
    `mfc0 $v0, $9; eret`. Inline: `.set noreorder; syscall 0x10; nop`, declaring `$v1 $t4 $t7 $at` clobbered and
    taking the result from `$v0` (encoding 0x0000040C; never in a branch delay slot). Code 0x11 returns PRId
    (0x31040125 on both our consoles).
  - Cost: 94 CPU cycles per call, 282 ns at 333 MHz against 563 ns for `sceKernelGetSystemTimeLow`; 427 against
    813 ns at 222 MHz. One count per CPU cycle (exactly 160,000 over a 160,000-cycle `addu` chain); monotonic over
    100,000 calls.
  - **Count is busy CPU cycles, not wall time.** In idle the firmware lowers the CPU clock ratio (threadman's idle
    loop writes 0xBC200000 around `halt` and restores it [derived: our firmware analysis of retail 6.61,
    threadman]), so across a one-second `sceKernelDelayThread` Count advanced only 2.4-2.7 M. Use it for compute
    zones; time anything that waits (sleep, sync, I/O) with the system timer.
  - PPSSPP treats it as an HLE syscall: detect the emulator (`sceIoDevctl("kemulator:", 3, ...) >= 0`, see
    [build-toolchain.md](build-toolchain.md)) and skip it there.
- Integer microseconds only. Soft-float double timing in hooked calls, plus a fixed 1-in-16 sample
  that aliased with a repeating call pattern, inflated some per-call costs 100-1000x
  [measured: PSP-3000, recompiled game]. Sample short hot functions with a hashed 1-in-N choice,
  never a fixed stride.
- One clock per thread (or per coroutine) so switches do not leak time into the wrong zone; account
  per caller edge; count recursion once.
- Report the profiler's own cost in every run: 3.2-4.4 ms per frame for a full zone set
  [measured: PSP-3000, recompiled game]; a text overlay cost ~2.5 ms of CPU itself
  [measured: PSP-3000, PC game client port]. Give it its own zone, switch it off for clean numbers,
  keep profiling builds in their own A/B folder.
- Parse explicit fields from logs: a script that read a 50 Hz log as 60 Hz overstated fps by 20 %
  [measured: PSP-3000, recompiled game].

### Sampling profiler with threads (SandstoneProfiler v2)

`sprof2` in [SandstonePSPTools](https://github.com/SandstoneDev/SandstonePSPTools) (`profiler/sprof2.h`,
`sprof2.c`; usage in `docs/profiler_v2.md`, design and every validation run in `docs/PROFILER_V2_RESEARCH.md`) is a
user-mode prototype that records into RAM and writes a capture between frames [public: SandstonePSPTools docs]:
- frames with marked waits (GE sync, vblank, I/O, other) and a verdict per frame: IO if I/O waits take over 20 % of
  the frame; else, if the frame fits one vblank, "present" (vblank wait over 0.5 ms) or "balanced"; else GE if GE
  waits take over 20 %, else CPU;
- main-thread zones (~1.2 us each), counters, run clocks of registered threads (2.5 us per thread per frame);
- a VTimer sampler at a jittered period (+-25 %) that reads the running thread's shadow call stack, fed by
  `-finstrument-functions` on the files you choose (49 cycles per call pair; 14-27 us per sample, so 1 kHz costs
  ~2.5 % of the CPU) [measured: PSP-3008 and PSP-1000, PSPBench PROFCAL];
- optional `--wrap`s of the allocator and `sceIo*` calls for per-frame memory and Memory Stick counters, a spike
  trigger that freezes the recorder, and a calibration of its own costs at start-up, reported per frame;
- `tools/sprof2.py` on the PC: `summary` (per zone: calls, inclusive and self time per frame, median and p95, raw
  and minus the profiler's own cost), `funcs` (sampled hot functions from a `psp-nm -n` symbol file, each share with
  its 95 % error, folded stacks for flame graphs), `trace` (JSON for https://ui.perfetto.dev) and `compare`.

Validated on both models with PROFV2, a synthetic frame of known content [measured: PSP-1000 and PSP-3008, PSPBench
PROFV2]: the verdict was right in every frame of five scenarios (CPU, GE, present, pacing, I/O); sampled function
shares matched the zones around the same functions within ~0.5 points (physics 59.25-59.54 % sampled against 59.6 %);
memory and I/O counters were exact in every frame; the interleaved on/off A/B (+286 to +317 us per frame) fell
inside the profiler's own estimate range. What the validation taught, useful for any PSP profiler:
- **Count only on-CPU samples in the self-cost estimate.** Samples that land while the main thread waits for the GE
  or vblank cost idle time, not frame time; counting them put the estimate at 420-635 us against a measured +287 us
  ([instrumentation.md](instrumentation.md) section 7).
- **Run clocks are deltas since the last read** (`sceKernelReferThreadRunStatus`, idle from
  `sceKernelReferSystemStatus` [public: pspsdk src/user/pspthreadman.h]). Read only at frame end, the first frame
  after a pause (a capture save, a load, an A/B off block) carried everything since the previous read: 13.3 s of idle
  in one frame, and every thread share was 2-3x off. Fix: take a new baseline when a frame begins more than 2 ms
  after the last reading and when a thread registers, and leave the first frame and any frame after a gap out of
  the shares.
- **A VTimer sampler is pulled to the wakes of `sceKernelDelayThread` sleepers.** The timer and the sleep share the
  system timer, so the sample is taken at the wake, 40-60 us before the woken thread runs: 243 of 600 wakes on the
  PSP-1000 and 204 of 610 on the PSP-3008 had a sample in that window, where a uniform spread puts ~12. The sample
  reads main or "nobody", and the sleeping worker came out 1.3-1.7 points low. Wakes by the vblank and GE
  interrupts show no such cluster. Correction (default in `sprof2.py`, `--raw` turns it off): a "nobody" sample up
  to 100 us before the wake of a registered thread other than main goes to the waking thread. Fitted on the PSP-1000,
  confirmed on the PSP-3008's data: all shares within 0.5-0.6 points of the run clocks.
- **A zone's time includes higher-priority threads that preempt it**; samples and run clocks do not. With a worker
  above main, main's 4 ms "ai" zone read 7.09 ms. Read zone times next to the run clocks when other threads run.
- Keep each build's symbol file with its captures: one validation run printed correct shares under the wrong
  function names because the `.sym` on disk was from the next build.

## 5. Measuring GE time correctly

The GE runs concurrently with the CPU, so most obvious timers measure something else. There is no
hardware GE-load counter: the profiler block (section 6) counts CPU events, and uOFW's GE driver has
no such register [public: PSPTEK, PSP Profiler; uofw src/kd/ge].

- `sceGuSync` after `sceGuFinish` measures only the **tail**: in one engine 27 ms of tail against
  ~41 ms of GE execution [measured: PSP-3000, streaming map engine].
- **Time GE work with a baked list.** Build the display list once, call it, measure until `sceGuSync`
  returns. Rebuilding the list inside the timed region measures the CPU, not the GE
  [measured: PSP-3008, GEBENCH].
- **Signal / finish timestamps.** `sceGuSignal(mode, id)` plus `sceGuSetCallback(GU_CALLBACK_SIGNAL /
  GU_CALLBACK_FINISH, fn)` [public: pspsdk src/gu/pspgu.h]; the lower layer is `sceGeSetCallback`
  [public: pspsdk src/ge/pspge.h]. The callbacks run in interrupt context: store a timestamp, nothing
  else. **A SIGNAL fires when the command reader fetches it, not when the primitives before it are
  drawn; FINISH fires when drawing is done.** In a list SIGNAL -> 24 large quads -> SIGNAL -> FINISH
  the second signal arrived ~1.3 ms before the quads were finished, in two runs
  [measured: PSP-3008, GESAMPV]. So signal -> next signal is a *fetch* time and moves fill-heavy work
  into the next pass; only first signal -> FINISH is a GE time. (An earlier version of this file read
  a pass as max(CPU build, GE execution); that holds only for passes much longer than the reader's
  lead below.) Never call `sceGuSync` mid-list to "measure".
- **The command reader runs ~1.35 ms ahead of the pixels** (18-21 large quads), in two runs
  [measured: PSP-3008, GESAMPV]. Everything read from the GE's command side (`sceGeGetCmd`, the list
  address) says what was fetched, not what is being drawn. GE time per mesh taken from the vertex
  address was right for two vertex-limited meshes (58.0 % true, 57.2-58.5 % sampled) and wrong once
  fill-bound draws were in the mix (strips' share 36.3 % true, 99.6 % attributed)
  [measured: PSP-3008, GEBENCH and GESAMPV].
- **Serial replay (the reliable number).** Build one frame's list in a capture mode, then execute
  it with the CPU waiting, optionally split by drawing category. This gave the real GE times in
  case B [measured: PSP-3000, recompiled game]. Replaying the frame's own display lists once (GE
  context saved and restored, no CPU in the loop) read +0.15 to +0.91 points above ground truth in
  all nine test cases over two runs, e.g. CPU-starved 15.51 vs 15.36 %, fill-bound 47.07 vs 46.44 %,
  with or without a SIGNAL in the frame [measured: PSP-3008, GESAMPV]. Weak case: a frame made only
  of tiny draws, where replay may read up to ~25 % low [derived from GESAMPV].
- **Per-pass GE time: replay a fresh copy of the list, with the cut made in the copy.** A prefix replay runs the
  frame's lists from the start-of-frame GE context up to each pass marker (the `sceGuSignal` at the start of a pass,
  whose SIGNAL + END words become FINISH + END for that replay); pass i = prefix i - prefix i-1, and a second replay
  under a 1x1 scissor splits each pass into vertex and fill time. gesamp's pass replay does this
  [public: SandstonePSPTools docs/gesamp.md, "Pass replay"]. With copies it was within +-0.35 points of frame time
  of the truth in all 9 test frames on a PSP-3008, 1000 of 1000 stress probes clean on the PSP-3008 and the PSP-1000;
  the SIGNAL-timestamp method on the same frames was off by -44..-56 and +46..+56 points
  [measured: PSP-3008 and PSP-1000, PSPBench PROFGE].
  - **Do not patch the list in place and replay it** (unless you follow the cache rule below). A replay of a list
    whose words had just been patched in place ran nothing when the top-level list started on a 64-byte boundary,
    and ignored the cuts when it started 48 bytes into a line (+16 and +32 were fine); unpatched replays of the same list were right. At identical addresses both
    models failed in the same cell, so it follows the list's address and layout, not the model; even at a fixed
    address the copies never failed, while in place failed depending on what ran before
    [measured: PSP-3008 and PSP-1000, PROFGE]. The mechanism, found later: the patch went to RAM through the
    uncached mirror while a stale copy of its line sat in the D-cache, and `sceGeRestoreContext`'s write-back of the
    line at `radr - 4` put the old words back. In place is safe only with cached edits plus
    `sceKernelDcacheWritebackRange`, or with those lines invalidated before every restore; details and numbers in
    [real-hw-gotchas.md](real-hw-gotchas.md) section 1d.
  - The copy: put the cut and the other signals' NOP NOP into it, move libgu's `sceGuGetMemory` JUMPs (absolute
    addresses) into it, write it through the cache and write it back before the enqueue [public: SandstonePSPTools
    gesamp source and docs].
  - **Detect an empty replay by time**, not by image: an empty replay leaves the image and the context unchanged, and
    a stress test counted 1000 empty replays as ok. Fail any probe whose whole-frame replay is under 90 % of the
    frame's known GE time [measured: PSP-3008, PROFGE].
- **Polling `sceGeDrawSync(1)` measures the command reader, not the GE.** Peek mode; the state values
  are named COMPLETED / QUEUED / DRAWING / STALLING / PAUSED in [public: uofw include/ge_user.h],
  pspsdk names them differently in `PspGeListState`. On hardware it returns 2 while drawing and 0
  when done; PPSSPP returns 3 while busy and never "drawing" [measured: PSP-3008 vs PPSSPP, MEMBENCH;
  PSP-3000 vs PPSSPP, recompiled game], so the instrument looks plausible on one side and empty on the
  other.
  - **pspsdk programs never see STALLING.** The firmware keeps the stall address as the caller passed
    it but compares it with the GE's 29-bit list address; libgu passes the uncached form
    (`| 0x40000000`), so the two never match [public: uofw src/kd/ge/ge.c, stall.S]
    [measured: PSP-3008, GEBENCH]. A CPU-starved test read 100 % "drawing"; with the fix, 99.8 %
    waiting. Fix: link with `-Wl,--wrap=sceGeListUpdateStallAddr -Wl,--wrap=sceGeListEnQueue
    -Wl,--wrap=sceGeListEnQueueHead` and pass `stall & 0x1FFFFFFF` on to the `__real_` functions
    (PSPBench `gebench/stallfix.c`). The GE masks the address anyway, so drawing does not change.
  - That quirk fits an older result: a 1 ms poller in a recompiled game reported "drawing" 15-35 ms per
    frame and never saw a stall in 147,390 samples; its "drawing" equalled the time a list was open,
    while serial replay gave 6.4 ms (interior, sampler 15 ms) and 12.5-12.7 ms (route, sampler 28 ms)
    [measured: PSP-3000, recompiled game] [derived].
  - Even with the fix, polling is exact only when the GE is the bottleneck: idle 0 %, saturated
    99.9 %, 50 % duty 48.9-49.1 % (truth 50.8-50.9). When the CPU feeds the GE draw by draw it read
    0 % while the GE was 15-47 % busy (73 % in one mix): the reader waits for the CPU while the pixel
    unit still works. Heuristics on the command registers did not rescue it (93.6 % against a truth
    of 14.8 %) [measured: PSP-3008, GESAMPV].
  - Cost: one sample is ~23 us of CPU, mostly two context switches (the calls themselves 1.3-1.7 us).
    A sampler thread cannot wake faster than ~4.6 kHz, even with a 50 us delay; there it takes
    10.7 % of a CPU-bound loop, 2.2 % at 1 kHz; the GE's throughput does not change. Sample at 1 kHz
    from a thread above the main thread: one below it wakes only while main waits for the GE and
    reports 100 % [measured: PSP-3008, GESAMPV].
  - Treat any always-on GE busy figure as command-reader time until a serial replay agrees.
- Report the CPU's wait for the GE at the flip separately: 0.7-1.0 ms plus ~0.65 ms of mid-frame
  resyncs in case B [measured: PSP-3000, recompiled game]. An asynchronous flip with a presenter
  thread gave no gain there (+0.43 ms, 95 % interval -3.0..+2.6) [measured: PSP-3000, recompiled game].

```c
/* GE pass timing: signal + finish callbacks only store timestamps. */
#include <pspgu.h>
#include <pspthreadman.h>
#define MAX_PASS 16
static volatile unsigned int g_sig_t[MAX_PASS], g_fin_t;
static void on_signal(int id) { if (id < MAX_PASS) g_sig_t[id] = sceKernelGetSystemTimeLow(); }
static void on_finish(int id) { (void)id; g_fin_t = sceKernelGetSystemTimeLow(); }

void prof_ge_init(void) {
    sceGuSetCallback(GU_CALLBACK_SIGNAL, on_signal);
    sceGuSetCallback(GU_CALLBACK_FINISH, on_finish);
}
/* in the list, at the start of each pass: */
#define PROF_GE_PASS(id) sceGuSignal(GU_SIGNAL_NOWAIT, (id))
/* after the frame: ge_busy = g_fin_t - g_sig_t[0].
   pass i = g_sig_t[i+1] - g_sig_t[i] is a FETCH time (signals fire when read, ~1.35 ms ahead of
   the pixels): off by up to ~50 points of frame time against a pass replay. Use the markers as cut
   points for a replay of a copied list (above) when the per-pass split matters. */
```

## 6. Hardware performance counters

The Allegrex has a memory-mapped profiler block, seen at 0xBC400000 from kernel mode: PROFEN (enable) followed by system-clock and CPU-clock cycle counters, stall counters (total,
internal, memory, coprocessor, VFPU), sleep, bus access, uncached / cached load and store counts,
I-cache miss, D-cache miss, D-cache writeback, COP0 / FPU / VFPU instruction counts, and a local-bus
counter at +0x50 [public: PSPTEK, PSP Profiler]. PSPTEK lists a control register with a "make the
profiler accessible in user mode?" bit [public: PSPTEK, system control registers]; treat the block as
kernel-only.

pspsdk ships helpers: `pspDebugProfilerEnable / Disable / Clear / GetRegs / Print`
[public: pspsdk src/debug/pspdebug.h, src/debug/profiler.c]. Two cautions before using them:
- `pspDebugProfilerGetRegs` reads 21 words, offsets 0x00-0x50, into a 20-field structure (the last
  word overruns it), and the field names have no "total stall" entry, so from offset 0x0C on they are
  one word off PSPTEK's table [public: pspsdk src/debug/profiler.c vs PSPTEK].
- **Never touch 0xBC400050**, read or write: reading it killed the reading thread on a PSP-3000; words 0x00-0x4C
  were safe [measured: PSP-3000, homebrew test program]. So do not call `pspDebugProfilerGetRegs` as it is; read
  the 20 words 0x00-0x4C yourself. `pspDebugProfilerClear` writes 0 to 0x04-0x50, so it touches 0x50 too: do not
  call it either [public: pspsdk src/debug/profiler.c, PROFILER_REG_COUNT 21].

**The pspsdk order is right; PSPTEK's, shifted by one, is not** [measured: PSP-1000 and PSP-3008, PSPBench PROFK].
Ten workloads, each alone between two snapshots, 3 runs each, median minus an empty window: every workload moved its
pspsdk-order register by the expected count within 0.85 % (x1.0000-1.0085 on the PSP-1000, x1.0000-1.0083 on the
PSP-3008), and the cycle counters matched the measured clock. Kernel mode (custom firmware) throughout; the only
write is the enable word, restored at the end:

| word | offset | pspsdk name | measured behaviour |
|---|---|---|---|
| 0 | 0x00 | enable | 0 after a power cycle; write 1 to count, restore the old value at exit |
| 1, 2 | 0x04, 0x08 | systemck, cpuck | cycles at the core clock (19.0 M in 57.3 ms = 332 per us); **cpuck stops while the CPU sleeps** (2.8 per us in a 200 ms sleep), systemck does not |
| 3 | 0x0C | internal | stall cycles, mainly under cached stores (+3.5 M for 2 M stores) |
| 4 | 0x10 | memory | stall cycles under DDR misses, uncached access, I-misses and writebacks |
| 5, 6 | 0x14, 0x18 | copz, vfpu | stayed near zero in every workload |
| 7 | 0x1C | sleep | rises only while the CPU sleeps |
| 8 | 0x20 | bus_access | follows word 4 |
| 9, 10 | 0x24, 0x28 | uncached_load, uncached_store | x1.0003 / x1.0000 of 262,144 accesses |
| 11, 12 | 0x2C, 0x30 | cached_load, cached_store | x1.0004 / x1.0002 of 2,000,000 |
| 13 | 0x34 | i_miss | x1.0083-1.0085 of the expected misses (64 KB of straight-line code) |
| 14 | 0x38 | d_miss | x1.0011-1.0013 of 262,144 (a DDR pointer chase) |
| 15 | 0x3C | d_writeback | x1.0022-1.0023 (a dirty-line sweep) |
| 16 | 0x40 | cop0_inst | 1,122 per read pair: the kernel-call path itself |
| 17, 18 | 0x44, 0x48 | fpu_inst, vfpu_inst | x1.0000 of 2,000,000 `add.s` / `vadd.s` |
| 19 | 0x4C | local_bus | stayed near zero |

- Reading the 20 words through ARK's `kuKernelCall` costs ~128 us (127-132 us, both models); an empty
  `kuKernelCall` is 124 us [measured: PSP-1000 and PSP-3008, PSPBench PROFK; PSP-3008, MEBENCH], so the bridge is
  the cost, not the reads. Read per frame or per coarse zone; anything finer needs a kernel module with its own
  exports [practice].
  - Why the bridge is so slow: ARK's `kuKernelCall` calls `sctrlKernelSetUserLevel` twice per call, and each of
    those looks up a firmware function by NID and flushes the whole D- and I-cache [public: ARK-5 source,
    SystemControl/src/kubridge.c and sctrl.c]. So a call also disturbs the cache state of whatever you measure
    next. `kuKernelPeekw` is a bare kernel `lw` (cheaper; not measured by us). Never use it on GE registers
    (0xBD40xxxx): the firmware switches the GE register bus clock on around every access to them
    [public: uofw src/kd/ge/ge.c].
- Windows are differences of snapshots; nothing is cleared, so another reader of the block is not disturbed.
  The counters are 32-bit: cpuck wraps every ~12.9 s at 333 MHz [derived], so a difference taken mod 2^32 is right
  for any window shorter than that.
- PROFK's own first build powered a PSP-1000 off in its FPU workload. The cause was not the counters but an FPU
  register read before it was written ([real-hw-gotchas.md](real-hw-gotchas.md) section 6) [measured: PSP-1000,
  PROFK].

**The firmware has its own thread profiler, and it is off on retail consoles**
[derived: our firmware analysis of retail 6.61, threadman] [public: pspsdk src/user/pspthreadman.h; psplinkusb
`profmode`] [measured: PSP-1000 and PSP-3008, TPROF].
- It is enabled only at boot, by DIP-switch bits: 23 and 22 give a per-thread mode, 23 alone a global mode (both
  also set bits 8-9 of 0xBC000030). PSPLink's `profmode t` / `profmode g` set exactly these bits and rebooted.
- In per-thread mode each thread gets a 100-byte block (its control block's word at +60 points to it). On every
  thread switch the dispatcher saves the counter block into it and loads it back, 21 words **including 0x50**, and
  points CP0 control register 25 at it, so counting pauses during every exception except syscalls.
  `sceKernelReferThreadProfiler` / `sceKernelReferGlobalProfiler` return a pointer only in those modes.
- On a retail 6.61 console with ARK it is off: both calls return 0, control register 25 = 0, the +60 word = 0 and
  0xBC000030 = 0 (read-only kernel checks, main and second thread, before and after enabling the counters). So it
  does not distort counter windows taken as above. Turning it on with the DIP bits would make the firmware touch
  0x50 on every thread switch: do not.
- Practical recipe today: counter snapshots at zone edges, Count (`syscall 0x10`, section 4, "Zones on the
  device") inside compute zones, and the run clocks of your own thread from `sceKernelReferThreadRunStatus`
  (microseconds)
  [public: pspsdk src/user/pspthreadman.h] [practice].

Pattern that worked on hardware [measured: PSP-3000, recompiled game]:
- a kernel thread (in a kernel module; user code reaches it through a kernel call such as
  `kuKernelCall` [public: ARK-5 source, SystemControl kubridge]) wakes every 50 ms, reads words
  0x00-0x4C, adds 32-bit deltas into 64-bit sums;
- it sets PROFEN only if it was 0 and never resets the counters (another user of the block may be
  counting too);
- it writes a "step" breadcrumb before each register access, so a dead thread names the word that
  killed it;
- detect the emulator first and refuse (PPSSPP crashes on the block); stop the thread and restore
  PROFEN before the module unloads;
- each read through the kernel-call door cost ~65 us, so per-zone counter reads are for short
  diagnostic runs only.

Derived figures with the verified labels [derived]:
- busy cycles = cpuck (it stops while the CPU sleeps); memory-stall share = memory (word 4) / cpuck;
- there is no instruction counter and no "total stall" word: cpuck minus the stall words 3-6 estimates the
  instructions, which has not been validated against a known instruction count;
- D-cache hit ratio = 1 - d_miss / (cached_load + cached_store);
- I-cache: lines are 64 bytes = 16 instructions [public: PSP cache how-to], so straight-line code
  that misses on every line still shows a 0.9375 hit ratio. Judge against that, not 1.0.
- misses per 1000 instructions, memory-stall cycles per miss.

Measured in a large recompiled game, before PROFK settled the labels (re-derive with the table above before
relying on the split) [measured: PSP-3000, recompiled game]: CPI 2.65-2.9; ~50 % of
busy cycles in memory stall; ~80 cycles per miss; I-cache misses 11.7-14 per 1000 instructions,
D-cache misses 5.6-8; ~161 M instructions per second at 333 MHz. Verdict rule used: >= 35 % of busy
cycles in memory stall = MEMORY-BOUND; >= 60 % retiring = INSTRUCTION-BOUND; else mixed [practice].
For comparison, a pointer chase measured one D-cache miss to main RAM at 218 ns = 72 CPU cycles and
an L1 hit at 9.8 ns [measured: PSP-3008, MEMBENCH]; more in [memory-map.md](memory-map.md) section 8.

**Where a kernel timer handler finds the interrupted PC** (groundwork for a kernel PC sampler; kernel mode, custom
firmware; found read-only) [measured: PSP-1000 and PSP-3008, PSPBench PROFK, firmware 6.61]: in a kernel VTimer
handler, CP0 control register 14 points to the interrupted thread's saved context, one area per thread (a constant
per thread, so it also identifies the thread). Words of that context:

| word | content |
|---|---|
| 10 | FCR31 (0x00000E00 for every thread checked) |
| 13 | Status (user code 0x8613, kernel 0x8603) |
| 14 | EPC; equal to the handler's own `mfc0 $14` in all 256 samples |
| 16 | Cause (bit 31 = the interrupted instruction was in a branch delay slot) |
| 17-47 | r1-r31 (so `sp` = word 45, `ra` = word 47) |
| 48 and up | FPU registers |

With the main thread spinning in a loop at a known address, the EPC lay in the loop in 63-64 of 64 samples per phase
(the one miss was inside a syscall the loop calls); in a syscall loop the EPC was in kernel text. The offsets are
firmware-specific and undocumented: bounds-check every read against kernel RAM, and treat this as research, not a
finished sampler. The handler's own stack (one interrupt stack) holds neither value
[measured: PSP-1000 and PSP-3008, PROFK]. Design notes: SandstonePSPTools `docs/PROFILER_V2_KERNEL_WRITE_TABLE.md`.

pspsdk also has gprof support (`-pg`, `gprof_start/gprof_stop`, `psp-gprof` on the host)
[public: pspsdk src/prof/pspprof.h, src/samples/gprof]. It is a statistical whole-program view;
zones answer "where did this frame go" better [practice].

## 7. Instruction-cache-bound translated code

The CPU has a 16 KB instruction cache and a 16 KB data cache [public: PSPTEK, memory map]. A
translated or very large program touches megabytes of code per frame: ~4.8 MB of code entered per
frame in one recompiled game [measured: PSP-3000, recompiled game]. Most of it runs once or a few
times per frame, so the misses are capacity misses; no single function is above ~1 % and
hand-optimising the "hottest" one gains little [measured: PSP-3000, recompiled game].

Levers, with what they did on hardware [measured: PSP-3000, recompiled game]:

| Lever | Result |
|---|---|
| Function layout: never-run functions marked cold, hot call chains placed together (`-ffunction-sections` + a section ordering file) | -1.9 % frame time |
| Basic-block placement hints | +0.9 % (worse) |
| Base-register masking (fewer address-fix instructions per guest memory access) | -6 % |
| `-Os` instead of `-O2` | 41 % slower despite 34 % less code |
| Assorted gcc flags (`-freorder-blocks-algorithm=simple`, `-fno-move-loop-invariants`, no tree-PRE / GCSE) | slower |
| Code-generation rounds removing ~4.3 % / ~9 % of executed instructions | -1.6 ms / -5 ms per frame |
| A 13-20 KB native helper called between game-code pieces, deferred and batched | 30 -> 13.6 ms per frame |
| Moving audio mixing to the Media Engine | removes its main-core cost; the ME's uncached GE-word stores did not slow the main core (39.69 vs 39.61 ms) |
| Preparing the world's GE work (classification, state, binds, GE words) on the Media Engine | -3.2 ms per frame; lit/skinned GE records there too: +8 to +13 % FPS ([media-engine.md](media-engine.md)) |

- Host instruction counts are hypotheses: three levers that cut render-list calls by ~40 % on the
  host gave no measurable change on the PSP [measured: PSP-3000, recompiled game].
- An earlier "+11 ms main-core cost of Media Engine work" turned out to be hook work counted in
  another zone [measured: PSP-3000, recompiled game]. Check what a zone contains before blaming it.
- Prefer levers that remove code (fewer helper calls, fewer save/restores, branchless clamps) or
  replace whole API-level work, over tuning one function [practice].

## 8. CPU micro-levers

**Allegrex builtins** in pspdev gcc (listed from the compiler, gcc 4.3.5 and 15.2.0):
`__builtin_allegrex_min`, `_max`, `_clz`, `_clo`, `_ctz`, `_cto`, `_bitrev`, `_wsbh`, `_wsbw`,
`_seb`, `_seh`, `_rotr` (4.3.5 also `_rotl`), `_sqrt_s`, `_round_w_s`, `_trunc_w_s`, `_ceil_w_s`,
`_floor_w_s`, `_sync`, `_cache` [public: pspdev gcc, builtin list]. pspsdk itself uses
`__builtin_allegrex_wsbh/wsbw` for `htons/htonl` [public: pspsdk src/libcglue/netinet/in.h].
Branchless `min/max` suit clip clamps and AABB reductions in hot loops; taken branches and jumps
measure 3-4 cycles [public: vfpu-docs, inst cycles].

**FPU cost** [public: vfpu-docs, inst cycles, PSP-3000]: `add.s` / `mul.s` throughput ~1 cycle,
latency ~5; `div.s` ~31 cycles, `sqrt.s` ~30; integer `div` ~21. On the VFPU, `vrcp.s` / `vrsq.s`
issue in ~1 cycle with ~7 latency, while `vdiv.s` costs ~14 per element. Compute a reciprocal once
and multiply; interleave independent work to hide the 5-cycle latency [derived]. See
[vfpu-math.md](vfpu-math.md).

**Caches and coherency** [public: PSP cache how-to]: 64-byte lines; no snooping, so other bus
masters (GE, DMA, ME) see only what was written back. Functions: `sceKernelDcacheWritebackAll`,
`sceKernelDcacheWritebackInvalidateAll`, `sceKernelDcacheWritebackRange`,
`sceKernelDcacheWritebackInvalidateRange`, `sceKernelDcacheInvalidateRange`,
`sceKernelIcacheInvalidateRange` (after loading or patching code) [public: pspsdk src/user/psputils.h].
- Range writeback beats the whole-cache call for small ranges; above ~16 KB writing back everything
  is likely cheaper [public: PSP cache how-to].
- The uncached alias sets bit 30 of a user address (0x08800000 -> 0x48800000). Never let cached and
  uncached data share a 64-byte line: `memalign(64, ...)`, sizes rounded to 64, and
  writeback-invalidate before the first uncached access [public: PSP cache how-to].

**DMA copies.** `sceDmacMemcpy(dst, src, n)` and `sceDmacTryMemcpy` exist in pspsdk
[public: pspsdk src/dmac/pspdmac.h]. With no snooping, write back the source range before and
invalidate the destination after [derived from PSP cache how-to]. Measured: one DMAC call costs
~35-39 us including that cache work, so up to 16 KB a VFPU copy through the write buffer wins, and
from 64 KB `sceDmacMemcpy` wins on every route (RAM -> RAM 202 MB/s, VRAM -> RAM 469); libc `memcpy`
is the slowest real option (~100 MB/s RAM -> RAM) [measured: PSP-3008, MEMBENCH]. Table and
bus-contention numbers: [memory-map.md](memory-map.md) section 8.

## 9. Overclocking and the GE

This section used to say "overclocking does not move the GE". That is wrong for ARK's PLL overclock
on a PSP-3008: at ARK "443" (CPU ~454 MHz real, x1.370 by a timed loop) every GE test scaled
[measured: PSP-3008, GEBENCH]:
- work limited by vertices in main RAM exactly x1.370 (32.7 -> 44.8 M visible triangles/s);
- vertices in VRAM, fill and big textured scenes x1.38-1.40, i.e. a GE at ~228-230 MHz;
- the per-item costs of the GE cost model shrank by the same factor, so what is expensive stays
  expensive; read-back coverage matched the stock run, so the picture stayed correct.

The older result stands as measured, on other hardware: a CFW PLL overclock at ~460 MHz sped up
CPU-side work but not GE time [measured: PSP-3000, streaming map engine]. Why the two differ (board,
firmware, overclock method, or that engine's GE timer, see section 5) is Unknown. On any console the
getters keep reporting 333 under a firmware overclock and a later lower request is ignored, so
"333 vs 443" must be two runs with the clock measured in each (a calibrated loop)
[measured: PSP-3000, streaming map engine; PSP-3008, PSPBench]. Compare like with like: a 443 run set
against a different 333 launch (that test varied 32.7-34.3 M/s between launches) once made it look
x1.31 instead of x1.37 against the same day's launch [measured: PSP-3008, GEBENCH]. The overclock
is the player's setting; design for 333. Details: [overclocking.md](overclocking.md).

## 10. GE-side levers

### What the GE costs: measured throughput (PSP-3008)

Baked lists of triangle strips, best of 3, coverage read back after every test to prove the triangles
reached the screen; million triangles per second [measured: PSP-3008, GEBENCH]:

| test | 333 | ARK "443" |
|---|---|---|
| geometry only (all back-face culled), 6-byte s16 vertices in VRAM | 34.3 (other launches 33.9, 32.7) | 44.8 |
| culled / visible 2 px / visible 0.5 px, 6-byte vertices in RAM | 32.7 / 32.7 / 32.7 | 44.8 / 44.8 / 44.8 |
| visible 2 px, 6-byte vertices in VRAM | 22.7 | 31.4 |
| visible 0.5 px, 6-byte vertices in VRAM | 29.3 | 40.5 |
| 8-byte vertex (u8 UV + s16 position) + 32x32 T8 texture | 16.8 | 23.3 |
| 10-byte vertex (u8 UV + 5551 colour + s16 position) + texture, vertices in VRAM | 15.7 | 21.8 |
| the same, vertices in RAM | 20.5 | 28.0 |
| the same in VRAM + 32-bit framebuffer + depth test | 15.3 | 21.2 |
| 36-byte float vertex + texture / + one directional light | 10.5 / 10.6 | 14.5 / 14.7 |
| 10-byte vertex through a 16-bit index array | 7.9 | 11.0 |
| 8 / 32 / 128 px triangles | 16.0 / 6.75 / 2.73 | 22.2 / 9.40 / 3.78 |

256x256 texture (bigger than the 8 KB cache) with the 10-byte vertex, by placement: texture in VRAM +
vertices in RAM 14.6; both in VRAM 10.5; texture in RAM + vertices in VRAM 10.2; both in RAM 9.2.

- **Sony's figures are real.** Hot Chips 16 gave 35 M polygons/s geometry and 58 K Bezier patches/s
  (16x16) at 166 MHz [public: Hot Chips 16 PSP presentation, 2004]; measured 34.3 M/s (98 %), 32.7 M
  *visible* triangles/s and 55.7 K patches/s (96 %) [measured: PSP-3008, GEBENCH].
- **Vertices in main RAM, textures in VRAM.** Vertices in RAM beat VRAM by 44 % on tiny triangles; the
  best texture/vertex placement beat both-in-RAM by 58 %. The GE fetches vertices and texels over the
  same buses, so keep the two in different memories [measured: PSP-3008, GEBENCH] [derived].
- **Tiny triangles cost nothing extra**: with RAM vertices, culled, 2 px and 0.5 px all ran at exactly
  32.72 M/s; the limit is vertex fetch [measured: PSP-3008, GEBENCH].
- **Vertex size is speed**: 6-byte 22.7, 8-byte 16.8, 10-byte 15.7, 36-byte 10.5 M/s (VRAM
  vertices). Use s16/s8 positions and u8 UVs where the precision allows.
- **Indices halve the speed here** (7.9 vs 15.7 M/s, a case that was already slow); elsewhere indexed vertex
  fetch runs at 5 M verts/s from RAM and an indexed list is 19x slower than strips
  ([rendering.md](rendering.md) "Vertex formats"). A 32-bit framebuffer with depth cost 2.5 % on tiny
  triangles and 2 % on a fill-bound textured surface [measured: PSP-3008, GEBENCH].
- **Per vertex component** (u8 / u16 / f32 UV, colour formats, normals, skin weights, s8 vs s16 vs f32 positions,
  through mode): the full table is in [rendering.md](rendering.md) "Vertex formats" [measured: PSP-3008, GEBENCH].

GE cost model, visible 2 px triangles; lighting, skinning and morphing measured with vertices in VRAM
as the difference against a matching base [measured: PSP-3008, GEBENCH]:

| feature | cost at 333 |
|---|---|
| one draw call | ~0.2 us; strips of 2 / 8 / 32 / 240 triangles run at 7.1 / 18.4 / 30.3 / 32.7 M/s |
| 1 / 2 / 4 directional lights | +17 / +20 / +29 ns per vertex |
| 1 point or 1 spot light | +87 ns per vertex |
| skinning, 1 / 2 / 4 / 8 weights | +21 / +61 / +145 / +315 ns per vertex |
| morphing, 2 / 4 / 8 targets | +13 / +38 / +94 ns per vertex |
| model matrix upload before a draw | 0.10 us |
| texture rebind before a draw (small, cache-resident texture) | 0.22 us |
| 256-colour CLUT load + rebind | 1.03 us |
| Bezier patch, 16x16 tessellation | 55.7 K patches/s = 28.5 M triangles/s |
| Bezier patch, 4x4 tessellation | 399 K patches/s = 12.8 M triangles/s |

At ARK "443" every row was x1.37-1.39 faster (a draw call 0.16 us, a point light +64 ns, a CLUT load
0.74 us, Bezier 16x16 76.6 K patches/s). Practical rules [derived]: batch at least 32 triangles per
draw; prefer baked vertex colour or directional lights; keep skin weights at 2 or fewer; sort by CLUT.

### Big textured scenes: formats, mipmaps, binds, fill (PSP-3008)

Big textured triangles cover 87.8 % of the screen in whole layers of 128 px triangles; textures and
vertices in main RAM, bilinear, swizzled, 16-bit framebuffer unless a row says otherwise; every frame
read back with the expected coverage. Million pixels per second [measured: PSP-3008, GEBENCH]:

| texture (256x256 unless noted) | 333 | 443 |
|---|---|---|
| none (flat colour) | 514 | 712 |
| T8 32x32, 1 KB (fits the cache) | 510 | 706 |
| T4, 32 KB | 360 | 499 |
| T8, 64 KB | 270 | 375 |
| T8 in VRAM | 289 | 400 |
| 16-bit 5650, 128 KB | 89 | 124 |
| 32-bit 8888, 256 KB | 49 | 68 |
| 8888 in VRAM | 73 | 101 |
| DXT1, 32 KB (cannot be swizzled) | 43 | 59 |
| T8, linear (not swizzled) | 152 | 211 |
| 8888, linear | 17 | 24 |

Minification, T8 256x256 at 333, Mpix/s:

| texels per pixel | no mipmaps | with mipmaps |
|---|---|---|
| 1 | 270 | 143 (bilinear) / 206 (nearest) |
| 2 | 179 | 349 |
| 4 | 23 | 510 |
| 8 | 6 | 510 |

- **The 8 KB cache is not the problem; format and layout are.** A texture that fits costs nothing. A
  swizzled 256x256 T4/T8 costs 30-47 % of the fill rate, 16-bit 83 %, 32-bit 90 %, DXT1 92 %.
  Linear layout is 44 % (T8) to 65 % (8888) slower than swizzled. VRAM helps the fat texels most: T8
  +7 %, 8888 +50 %.
- **Mipmaps are mandatory for anything seen from a distance**: without them 4 texels per pixel is 22x
  slower and 8 texels 83x slower; with them a distant surface fills as fast as a flat colour.
- **At exactly 1 texel per pixel mipmapping cost 24 % (nearest) to 47 % (bilinear)**, even though only
  level 0 is used [measured: PSP-3008, GEBENCH]. The cause is binding more than one level (the cache is shared
  between the bound levels); a LOD bias of +0.5 recovers most of it (422 Mpix/s) at the price of blur. In a 3D
  view the console's AUTO level is already ~2.2 levels too coarse and the right global bias is negative (-2.2 at
  fovy 60, +2..6 % GE) [measured: PSP-3008, asset test program]. Details in [textures-uv.md](textures-uv.md) "Mipmaps".
- **Each texture bind costs ~7 us** (5 us at 443) with 128x128 T8 textures and 32 triangles per draw:
  one texture bound once 285 Mpix/s; the same texture rebound before every draw 191; 8 or 64 different
  textures in turn 191. libgu's `sceGuTexImage` flushes the texture cache, so the cost is the refill,
  not the number of textures [measured: PSP-3008, GEBENCH] [public: pspsdk src/gu/sceGuTexImage.c].
  Sort by texture and never rebind a texture that is already bound.
- **State**: 50 % blending and depth test + write were free here (270); fog cost 41 % (158); a 32-bit
  render target 2 % (265).
- **Triangle size** (T8 / no texture): 32 px 225 / 410, 128 px 270 / 514, 512 px 219 / 548, 2048 px
  184 / 416. **Peak flat fill is 548 Mpix/s** (760 at 443), 83 % of Sony's 664 Mpixel/s
  [public: Hot Chips 16]; very large triangles fill slower again.

**A GTA-like frame takes 3.7 ms of GE time** [measured: PSP-3008, GEBENCH]: 480x272, 30,144 triangles
(40 % back-facing and culled), 944 draws, overdraw 2.5, a ground of 2000 px triangles plus bands of 128,
32, 8 and 2 px triangles, 40 swizzled mipmapped 128x128 T8 textures, bilinear, depth test, fog, ~14 %
blended draws, 10-byte vertices in RAM (parameters in PSPBench `gebench/bigscene.c`):

| frame | 333 | 443 |
|---|---|---|
| textures in RAM | 3.66 ms | 2.65 ms |
| 32 of 40 textures in VRAM | 3.46 ms | 2.51 ms |
| no mipmaps | 4.78 ms | 3.45 ms |

That is 11 % of a 30 fps frame. At 333 such a game is limited by the CPU side (culling, list
building, animation, streaming) and by its texture choices, not by GE fill [derived]. The frame is
synthetic (no alpha-tested foliage, no extra passes, smaller and fewer textures than a real game): it
gives the order of magnitude and which choices matter, not a real game's frame time.

### Levers

These are GE levers. If the verdict is CPU-bound, start with the CPU levers instead: the `sceGum` matrix stack
(18 us per object), index arrays, texture rebinds, tiny draws, and moving vertex work to the GE (below and
[port-self-audit.md](port-self-audit.md) section 4).

**Fill / bandwidth** [practice unless tagged]:
1. Backface culling on, and a 16-bit framebuffer (5650 / 5551 / 4444 halve the bytes per pixel of
   8888 [derived]). Measured, the 32-bit target itself cost only 2-2.5 % textured and 11 % on untextured fill
   [measured: PSP-3008, GEBENCH]: choose 16-bit for the VRAM it saves; the texture format is the bigger lever
   (above).
2. Draw distance: fill scales with visible pixels; keep a coarse far layer and a short detail
   distance. Adaptive distance: shrink on eviction / miss / over budget, grow slowly when idle.
3. Front-to-back opaque order (a few coarse depth bands) lets the depth test reject overdraw.
4. Mipmaps with one global LOD bias = 5.68 - log2(f_px) (-2.2 at fovy 60): fewer texels fetched at distance, and
   sharp near surfaces, because the console's AUTO level is ~2.2 levels too coarse at bias 0
   (see [textures-uv.md](textures-uv.md); [measured: PSP-3008, asset test program]). Dropping mipmaps made the GTA-like
   frame above 31 % slower; on big textures seen at 1:1 (HUD, 2D) bind a single level, because a bound mip chain
   costs 46 % there [measured: PSP-3008, GEBENCH].
5. Fewer and smaller textures (lower resolution, 4/8-bit CLUT): halving texture resolution took a
   route's real GE time from 12.5-12.7 to 8.7 ms [measured: PSP-3000, recompiled game].
6. Sort by texture + palette and skip redundant binds / CLUT loads; state changes cost GE time,
   draw-call count much less so: a draw call ~0.2 us, a bind of a texture bigger than the cache ~7 us,
   a 256-colour CLUT load ~1 us [measured: PSP-3008, GEBENCH].
7. Post-processing passes cost real GE time: 1.27 ms per frame for two full-screen passes
   [measured: PSP-3000, recompiled game].

**Vertices.** The GE also pays per triangle (section 1). Strips cut the vertex count 2-3x against a
triangle list [derived]. Treat an index buffer as an offline tool only (deduplicate, then convert to
strips): drawn through a 16-bit index array strips ran at half the speed in one test, and an indexed list
was 19x slower than strips in another [measured: PSP-3008, GEBENCH]. PPSSPP's host-GPU back-ends have their own vertex caching, so a
strip-vs-indexed A/B is meaningless in the emulator [practice]. Keep vertices in main RAM and small
(s16 positions, u8 UVs), see above.

**Render small, upscale (dynamic resolution)** when the GE time on hardware sits above ~12-15 ms
with a GE verdict [measured: PSP-3000, streaming map engine]:
- render the world to a smaller target (432x244, 400x226, 352x200), stretch it to the framebuffer,
  draw HUD / menus at native resolution;
- blit in vertical strips (~32 px wide): the GE reads textures through an 8 KB texture cache
  [public: PPSSPP GE docs, texture cache], and one 480-wide sprite thrashes it;
- do the upscale in its own list after the world list finished; sampling a target written in the
  same list flickered intermittently on hardware and rendered fine in PPSSPP
  [measured: PSP-3000, streaming map engine];
- drive the level with an EMA of GE time (e.g. >15 ms -> down a level, <10.5 ms -> up) with wide
  hysteresis and ~10 s cooldowns; a tight controller visibly ladders up and down;
- verify the wall first: when frames were vsync capped or CPU bound, an -89 % fill cut moved
  nothing, and the feature waited until the GE really was the wall [measured: PSP-3000, streaming map engine];
- if lowering resolution stops helping, the floor is vertex cost: fewer, bigger triangles.

**Move per-vertex CPU work to the GE (and when not to)** [measured: PSP-3000, streaming map engine]:
- A per-vertex CPU relight (sun + sheen over every body vertex, even every 3rd frame) cost ~5 ms per
  frame. GE lighting (normals in the vertex, `sceGuAmbient` + one directional light + up to 3 point
  lights, baked vertex colour kept as the material) replaced it: 1.3 ms + 5 ms spikes -> 0.34 ms. It
  also removed a flicker caused by the CPU rewriting vertices the GE was reading.
- GE skinning (`sceGuBoneMatrix`, up to 8 bones per draw, `GU_WEIGHTS(n)` [public: pspsdk src/gu/pspgu.h])
  took one hero character from 3080 us to 428 us (7.2x). For a crowd with animation LOD it lost:
  14 bone clusters x 8 characters = 112 draws, 4.9 ms against 2.0 ms for cached CPU-skinned vertices.
  GE skinning wins for one hot instance; crowds win with vertex caching and animation LOD.
- Bone-matrix upload: a row-vector, row-major CPU convention and the GE's convention need the same
  bytes. `memcpy`; an element transpose made limbs splay outward.
- **CPU vs VFPU vs GE per 1000 vertices** at 333, CPU us (scalar / VFPU) against the GE path (CPU us + GE us)
  [measured: PSP-3008, PSPBench GEBENCH offload suite]:

  | job | scalar CPU | VFPU | GE path |
  |---|---|---|---|
  | transform | 428 | 229 | 1.9 + 32 |
  | 4-bone skin | 1143 | 569 | 2.3 + 188 |
  | 4 lights | 2570 | 1018 | 2.5 + 272 |
  | "character" (4 bones + light + transform) | 1978 | 844 | 2.6 + 261 |

  The VFPU halves the CPU cost; the GE removes it and spends 3-8x less time itself. Rebuilding a 1024-vertex mesh
  every frame cost 434 us of CPU against 0.81 us for calling its prebuilt list (x534). In a CPU-bound port the GE
  is the idle unit: give it skinning, lighting and transform, and cache the *final* GE data, not decoded source
  data (a cache of decoded data hit 91-99.97 % in one RenderWare port and gained 1.6 %, because the vertex write
  and list build still ran every frame) [measured: PSP-3008, RenderWare port]. The GE skins at most 8 bones per
  draw: split meshes with bigger skeletons into triangle groups of 8 or fewer bones when you build the cached
  block [public: pspsdk src/gu/pspgu.h] [practice].

**Dead ends others paid for** [practice]:
- texture atlases to dodge the lack of multitexturing: break UV tiling, duplicate texels;
- single buffering to save VRAM: tearing;
- static-batching instanced world geometry into merged buffers: large RAM cost, little GE gain.
  Bind the material once and loop instances with `sceGuSetMatrix` + `sceGuDrawArray` instead.

## 11. Recipe: profiler and session log on day one

Build these before the first optimisation, not after [practice]:

- **CPU zones**: a scoped `PROF_SCOPE("name")` on the 1 us clock, self / inclusive / calls per frame,
  main thread, bounded depth. Per phase, never per instance.
- **GE passes**: section 5 (pass replay of copied lists; signal + finish timestamps only for the frame total).
- **Counters per frame**: draw calls, triangles (strips with degenerate joins counted), vertices,
  texture binds, card reads, heap (`mallinfo().uordblks`, `sceKernelMaxFreeMemSize`).
- **Capture**: a button combo records N frames (300 frames ~480 KB) into a RAM buffer allocated on
  demand, then writes one file in one write and closes it (FAT commits the size on close); nothing
  touches the card during capture [measured: PSP-3000, PC game client port]. Convert on the PC to
  Chrome trace JSON (CPU, GE, frame tracks + counters) for Perfetto, plus percentiles and a zone
  table.
- **Periodic text summary** in the log every few seconds, short lines.
- **A/B switches**: button combos or config keys that turn a suspect subsystem off or to a simpler
  mode, so a tester can produce comparable numbers without a rebuild.

**Session log rules** (next to the EBOOT, truncated each run):
- one descriptor opened once on the main thread; threads created later may lack a working directory,
  so use an absolute path [measured: PSP-3000, PC game client port];
- header: build number, compiler, console model, 32/64 MB, firmware, CPU / bus MHz, free heap. The
  build number proves which EBOOT ran (see [instrumentation.md](instrumentation.md));
- one event per line, `[sec.ms] L TAG: key=value`, fixed tag list, English, so everything greps;
- buffered; flush from the main thread only (~2 ms per card write [measured: PSP-3000, PC game client port]);
  error lines flush at once; synchronous mode during boot, off before the main loop;
- no per-frame info lines: periodic summaries and capped event logs (`if (++n <= 60)`); every
  feature logs its load result and its refusals so one card log explains a run;
- the tail is lost on a hard crash, so the last line is not where it died; the console may stamp
  files with an old date, so find the log by name, not by date.

**Trace discipline** [practice unless tagged]:
- never flush mid-frame; on buffer overflow drop new events and set a flag;
- logging can be the bottleneck: 3307 log writes cost 42 s of a 340 s run, as much as the whole
  streaming system [measured: PSP-3000, streaming map engine]; details and the fix in
  [instrumentation.md](instrumentation.md) section 7;
- dump only at a frame boundary, after draining worker queues and a short settle;
- single-writer main-thread event queue needs no locks; worker threads get their own buffers;
- a static trace buffer in .bss is cheaper than heap;
- subsystems initialised before the logger lose their output silently: buffer early messages;
- cross-check a new tracer against the old counters on its first run.

## 12. Method

One change per measurement, same reproducible path (scripted input or autopilot), same metric, on
the device, against a control and a control-again ([instrumentation.md](instrumentation.md)
section 12). When a fix does not move the metric, the wall was elsewhere: re-read the verdict. Many
"perf" problems are correctness: a freeze is a hardware hazard, a slow load is usually file opens
rather than bytes, a 30 fps stutter is a hitch (a main-thread free or flush), not steady-state cost
[practice].

## Sources

- pspsdk: https://github.com/pspdev/pspsdk (`src/gu/pspgu.h`, `src/ge/pspge.h`, `src/debug/pspdebug.h`,
  `src/debug/profiler.c`, `src/dmac/pspdmac.h`, `src/user/psputils.h`, `src/user/pspthreadman.h`,
  `src/user/pspsysmem.h`, `src/power/psppower.h`, `src/prof/pspprof.h`, `src/samples/gprof`,
  `src/libcglue/netinet/in.h`)
- pspdev gcc (builtin list taken from the compiler): https://github.com/pspdev
- uofw, `include/ge_user.h`, `src/kd/ge/ge.c`, `src/kd/ge/stall.S`, `src/kd/interruptman/interruptman.c`:
  https://github.com/uofw/uofw
- psplinkusb (`profmode` in `psplink/psplink_shell.c`): https://github.com/pspdev/psplinkusb
- PSPBench v1.0 and later suites (GEBENCH incl. the vertex-format and offload suites, GESAMPV, MEMBENCH,
  MEBENCH; report, raw logs in `results/`, sources, `gebench/stallfix.c`, `gebench/bigscene.c`,
  `gebench/clock.c`): https://github.com/SandstoneDev/PSPBench
- Hot Chips 16 PSP presentation (2004), performance slide:
  https://old.hotchips.org/wp-content/uploads/hc_archives/hc16/3_Tue/8_HC16_Sess8_Pres1_bw.pdf
- PSPTEK (PSP Profiler, memory map, system control registers): http://daifukkat.su/docs/psptek/
- PSP cache how-to (uofw upspd mirror; also in yapspd): hitmen.c02.at/files/yapspd/
- vfpu-docs, instruction cycle tables measured on a PSP-3000: https://pspdev.github.io/vfpu-docs/
- PPSSPP GE documentation (texture cache): https://www.ppsspp.org/docs/psp-hardware/gpu/
- ARK-5 source (SystemControl kubridge, `kuKernelCall`; `sctrlKernelSetUserLevel` in `SystemControl/src/sctrl.c`):
  https://github.com/PSP-Arkfive/ARK-5
- SandstonePSPTools (`profiler/sprof2.*`, `tools/sprof2.py`, gesamp and its pass replay; `docs/profiler_v2.md`,
  `docs/PROFILER_V2_RESEARCH.md`, `docs/PROFILER_V2_KERNEL_WRITE_TABLE.md`, `docs/gesamp.md`):
  https://github.com/SandstoneDev/SandstonePSPTools
- PSPBench PROFCAL, PROFV2, PROFGE, PROFK (sources, captures, symbol files and logs in `results/`):
  https://github.com/SandstoneDev/PSPBench
