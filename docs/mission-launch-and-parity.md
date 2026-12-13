# PSP campaign launch, fidelity and performance plan

See the [campaign update](mission-update.md) for the subsequent loader and AI changes, checkpoint compatibility and new replay results. The findings below describe the earlier build.

**12 December 2026 · PSP-3000 · Xbox v5 build 01.10.12.2276 · Rust port**

**First release blocker** — The player can choose a mission and reaches difficulty selection. Confirm whether the failure occurs while drawing that screen, during the load started by confirmation, or on the first rendered scene. A frozen difficulty image can persist while the engine is already loading the level. Keep the last known runnable build and its packs together until a replacement passes the same route on hardware.

This is the execution order for [the project playbook](../MISSION_PORTING_PLAN.md). Apply its phases 0–6 within each mission. The [context notes](../PROJECT_CONTEXT.md) and older Desktop plan describe several earlier builds. Use the live code and artifacts as the baseline. Review started at `d4a0e81`. The prior work landed on main in `f809190` and `e2565c6`. Sections 1–2 describe the starting point. See section 3 for the changes and results. Paths below are relative to the repo. Source line numbers refer to the reviewed snapshots and may move.

## 1. What the evidence supports

- The December 10 staged emulator EBOOT and initial release output matched at SHA-256 `bcbc78e45181af35aa4ccfec4ef54d21846ad6c7fea87cb6e8708e73bdd5737c`. Neither the console build nor its files have been matched to this hash. The PSP card was absent. The older real-device logs found locally identify `SIERRA3`, a different program. Exclude those from this diagnosis.
- The installed campaign comprises `a10`, `a30`, `b30` (IDs 0, 1, 3). The third visible row skips ID 2. `b30` has two installed BSPs despite the older tracker saying planned. Local Rev 2 map headers for those three levels and the UI agree on build 01.10.12.2276.
- The SandstoneDev [PSP skill](https://github.com/SandstoneDev/psp-developer) matches the project copy aside from Git metadata files. Its source scanner reported no findings because its extension list omits Rust. The review below is manual. This project uses the pinned rust-psp toolchain and PPSSPPSDL. The separate PSPDEV C toolchain, PSPLink and atracdenc were absent and are unnecessary for these checks.
- The original emulator configuration allowed invalid memory accesses. Run strict checks in a separate profile. Keep the crash investigation separate from frame timing. Neither emulator stability nor a checkpoint hash demonstrates hardware safety.

### Launch path and test boundaries

1. `halo-menu/src/lib.rs` under `crates/` maps installed rows to campaign IDs. Choosing a row sets the pending ID and enters DifficultySelect. Four difficulties and Back are distinct. `halo-psp/src/menu_ui.rs` draws the title, shield and three lines of text from already loaded data. Merely moving the cursor should never read a mission.
2. Before this patch, confirmation immediately set the menu's active ID, closed the menu and emitted `StartMission`. In `halo-psp/src/main.rs`, that action schedules BSP 0, plays a UI sound and stops the title music. The engine skips the simulation tick and enters `pending_mission_load`. It waits for prior GE work, reads BSP, uploads textures, replaces shared models and audio, resets the world and loads props, scripts and encounters. It can draw the world on this same iteration, before the first new script tick.
3. The next iteration can run opening scripts, start streamed audio and request a different BSP. Distinguish first list submitted, first list completed, first buffer presented, first script tick and first streaming switch. Keep the loading screen responsive until the initial view and required data are ready.
4. Tests in [difficulty_launch.rs](../crates/halo-menu/tests/difficulty_launch.rs) cover the menu-to-action boundary. Run `python3 tools/dev.py test difficulty_launch`. The host suite excludes `halo-psp`. For emulator menu replay use a private copy of the staged directory, neutral stick, `test_menu.flag`, `harness.inp` and `test_cutscene.flag` to retain the opening. Repeat without capture and with manual input. `record_video` forces per-frame sync, `automated_run` changes checkpoint and mission progression, and automated playback without the cutscene flag skips cinematics. Never use those runs to sign off normal play.

### Size checks from dev.py inspect

KiB, rounded to 0.1. Shared, props, scripts and bank columns refer to individual resident buffers. The script-audio file is streamed. Its file size cannot be added to the resident arena.

| Map | BSP 0 | Largest BSP | Shared | Props | Scripts | Sound bank |
|---|---:|---:|---:|---:|---:|---:|
| a10 | 5,798.6 | 6,550.1 (#5) | 2,396.6 | 8,836.9 | 903.9 | 433.5 |
| a30 | 5,479.2 | 5,479.2 (#0) | 3,097.2 | 6,113.7 | 439.6 | 437.1 |
| b30 | 6,395.4 | 6,395.4 (#0) | 2,734.1 | 6,333.3 | 249.9 | 437.0 |
| Full profile limits | 7,168 | 7,168 | 3,200 | 9,216 | 960 | 640 |

These files fit individually in the December 12 full profile. The closest shared margin is 102.8 KiB on a30. The closest scripts margin is 56.1 KiB on a10. The tightest intermediate-profile BSP margin is 105.9 KiB for a10 #5. A healthy local copy cannot rule out a partial card copy, a failed allocation or a bad header. On confirmation, the five main reads alone total roughly 17.9, 15.2 and 15.8 MiB respectively. A delay with the old screen still visible is plausible. Measure elapsed time and last completed read before classifying a hang.

## 2. P0 crash isolation and fixes

### Instrument before changing more variables

The working tree gained `perf/boot_trace.txt` during review. Check the actual EBOOT hash before expecting it. The original staged build predates these edits. A trace ends at the last successful write, which might precede the fault. Preserve it before restarting the app. Trace only diagnostic builds. Use short closed records at boundaries, an in-memory ring during play and an on-screen stage code if the card cannot write. Include build ID, boot profile, mission, difficulty, slot, load generation and a monotonic timestamp.

| Last observation | What it establishes | Narrowing experiment |
|---|---|---|
| Difficulty visible, no load marker | Could be menu draw, input, title audio, missing trace support or failed logging | Prove trace works at boot. Log entry, first presented difficulty frame, confirm and title stop. Dwell, cycle all shields, cancel and re-enter. Isolate shield vs font vs UI sound one at a time. |
| `LOAD_START` only | Last menu sync, reads, uploads, audio and input flush share one large interval | Add begin/end markers for the GE wait, each read and validation, BSP/texture publication, worker acknowledgements, bank reload and input flush. Log errors, expected/actual bytes, handle count and elapsed time. |
| `LOAD_AUDIO_OK`, `LOAD_PROPS_OK`, `LOAD_SCRIPTS_OK` | Call returned. Current markers do not check all return values | Emit explicit result codes, parsed counts, VM loaded state and failure path. Check stack space around reset, script initialization and spawn. |
| `LOAD_DONE` or `FRAME_GU_START` | CPU reached the draw path | Compare clear-only, then world, then models/props, then HUD on separate diagnostic runs. Measure list bytes at each pass. |
| `FRAME_GE_OK` | Currently emitted after `sceGuFinish`, **before** the wait | Rename to SUBMITTED. Record SYNCED after the matching successful wait and PRESENTED after swap, with frame ID. Trace next tick, first script, audio start and first BSP request. |

### Prioritized hypotheses

**P0.1 · First scene graphics and memory.** If failure follows submission, inspect list bounds and data visibility first. In `memory.rs`, the display block is split in half. Full, intermediate and reduced profiles give **1,024 / 768 / 512 KiB per list**. The working copy's 480 KiB near-clip cap covers only clipped vertices. It leaves as little as 32 KiB on the smallest profile for every other command and allocation. Exceeding that clip cap silently discards geometry. The pinned rust-psp `sys/gu.rs::sceGuGetMemory` advances the list by aligned payload plus eight bytes, without a capacity argument. Null checks cannot protect this boundary.

- Account for every command, sprite, font, clipped batch, matrix and finish word against the actual half. Use `sceGuCheckList` before bounded batches, a reserved tail for termination, canaries and the byte count returned by `sceGuFinish`. Reject unsafe profiles before play. Count dropped geometry as a visual failure. A post-finish measurement alone cannot prevent an overwrite.
- Compare a synchronized diagnostic first draw to the normal asynchronous route. Confirm previous-frame retirement, CPU cache write-back **before** GE consumption and ownership until completion. A Direct list may execute before the final flush. Test with RAM-only prop textures, then reintroduce any cache after proving slot lifetimes. Check blend, cull, depth, alpha and texture state at the menu/world boundary. Check FCR31 at each math thread entry, record invalid values and measure minimum remaining stack. The in-progress edits already attempt several mitigations. No exception PC identifies an FPU fault yet.

**P0.2 · Audio handoff on every confirmation.** `audio.rs::reload_mission_audio` at `d4a0e81` uses a fixed 40 ms delay. The `f809190` version polls two busy flags for roughly 200 ms and then continues even on timeout. A worker can pass its pause check before it sets busy. A reader can be inside card I/O while the main thread closes its handle. These are real synchronization gaps. Their role in this incident is unconfirmed.

- Test full audio, then title stream disabled, then only the reader parked. Require an explicit generation acknowledgement from each started worker after all outstanding references are released. Readers own and close their handles, including stale opens. Reject completions from an old generation. On timeout retain the old buffers and surface a retryable error. Validate create/start return codes and log a separate disabled state. Exercise slow reads, late completions, failed opens and repeated switches.

**P0.3 · Partial publication and stale data.** `discover_installed_missions` tests only BSP 0 and fabricates bit 0 for an empty install. The loader writes directly to slot A, publishes IDs before the rest validates, can retain old shared pointers on a failed read and ignores prop/script errors. A partial read can corrupt the previous live data. A failed script load can trigger legacy encounter fallback. These are actionable even if unrelated to the crash.

- Preflight a versioned manifest at installation. Validate file headers, section lengths, offsets, alignment and IDs before use. Read into a free slot. Keep an explicit loading state, validate required data, then publish one coherent generation. Do not double the whole arena. If a reused slab fails mid-replacement, invalidate all affected references and return to the resident menu with the specific file and error. No simulation or synthetic spawns on failure.
- Test a missing shared file, bad script version, short BSP, oversized props, missing optional stream and a partial card copy in disposable fixtures. Require no mixed mission, no hang and a successful next launch after repair.

**P0.4 · Warm switches and checkpoints.** `main.rs` writes slot A before `stream.rs::reset_for_mission` waits. With B active, a prefetch can already own A. The wait also falls through on timeout. Rank this lower for a fresh first launch. Park the loader before any slot write, invalidate cached identities at prefetch start, generation-tag requests and completions, and never swap on timeout. Test B active → prefetch A → change mission → late completion. Force read failure and backtrack to the previous BSP.

The checkpoint path uses ID/BSP before CRC validation, discards the restore result and bypasses fresh prop/script loading. Check the exact byte count, CRC, schema, mission and BSP before changing live state. Replace raw `World` snapshots with explicit versioned fields, rebind mission assets before applying state, and require matching map/build compatibility. Preserve old saves on failed migration. Compare restored state and subsequent input replay with uninterrupted play.


## 3. What changed and how to verify it

**Status on 12 December.** The report is a freeze and crash on confirming difficulty across the campaign. No physical PSP was attached. There is no exception address or device log to attribute it conclusively. The December 10 staged binary also launched these maps in PPSSPP. This makes the console test decisive.

The diagnostic experiment reproduced one serious failure. Removing only a30/shared.hpak in a private copy of the previous loader produced a read failure followed by LOAD_DONE with **39 encounters from a10** where a30 should have 22. That run stayed alive. It proves mixed level data was possible. It does not establish what happened on the user's PSP.

The patch drains pending BSP reads before touching slots, invalidates overwritten prefetch identities, makes pause admission atomic for audio readers and refuses reuse after a timeout. It checks the initial BSP, collision, texture and shared tables, props and campaign VM load before publishing the new mission. It returns to the menu on failure. Multiplayer is excluded from campaign rows. Checkpoint length, header, version, CRC and coarse ID bounds are checked before choosing the target. The loader rebinds assets on restore. Raw same-build snapshots remain a compatibility risk. A valid CRC cannot validate every field of a Rust struct.

| Test on private PPSSPP profile, IgnoreBadMemAccess off | Result |
|---|---|
| Menu replay, 123 frames, confirm at 60, all four difficulties for a10, a30 and b30 | 12/12 entered the correct mission. Script VM initialized. Encounter tables had 39, 22 and 32 entries. First difficulty draw and first three scene draws reached sync return and swap. Largest traced list was 93,896 bytes of 1,048,576. |
| Missing a30 shared, then separate 64-byte invalid script, BSP and props files | Four separate visible errors. Each returned to the menu. After restoring the files the same profile launched a30 on a fresh boot. |
| Normal via menu with 480×272 readback | All three openings appeared. The transition to the ship exterior reached BSP 7. Readback alters frame scheduling. |
| Blood Gulch setup with 8+8 bots | 17 distinct rows in a captured live scoreboard. Host checks cover both MP maps and independent campaign vitality/shield scalars. |

Normal build under test, SHA-256 `a718ac760aa8a92519890d708966043479e9e61616e00dd9c1cc83f5d1094b6e`. On a standard build, create an empty `ms0:/PSP/GAME/HALO/launch_trace.flag` to enable the file. Remove it after diagnosis. A run with tracing disabled can leave an older log behind.

### Console test, diagnostic package

1. Keep the old HALO folder and its packs in place. Copy the separate HDBG directory beside HALO under PSP/GAME. HDBG uses HALO/packs read-only and writes its own controls, saves and diagnostics. Confirm sufficient free space. No maps are bundled.
2. Start **PSP Launch Diagnostics HDBG 1212** from the Memory Stick. Choose Mission Select → The Pillar of Autumn, dwell on Normal for five seconds, then press X once. Allow at least 20 seconds for card I/O. Record the last screen and whether the device powers off, freezes, or returns to the shell.
3. Before launching HDBG again, copy `ms0:/PSP/GAME/HDBG/perf/boot_trace.txt` and label it with map, difficulty, PSP model, firmware, card, plugins and result. Rebooting the app starts a new trace. Repeat with Halo and The Silent Cartographer. If no trace appears, verify directory, write access and build title first.
4. On success, repeat all 12 cold combinations, cancel from difficulty, hold Cross, switch a10 → a30 → b30 → a10 without restarting, load a checkpoint in another BSP and suspend/resume. Repeat the worst case with tracing off in the standard build. Capture system exception information if available.

Timestamps are unsigned microseconds. Compare adjacent records modulo 2³². DIFFICULTY → SWAPPED confirms a difficulty frame. CONFIRM → LOAD_START narrows input and menu audio. MENU_RETIRED → BSP → SHARED/AUDIO_BEGIN → AUDIO_RETURN → PROPS → SCRIPTS → SPAWN localizes reads and initialization. LOAD_FAILED includes a reason. GU → SUBMITTED → SYNC_RETURN → SWAPPED separates CPU work, GE wait and presentation. A missing next record can also mean a failed write. Capture the last complete line and its frame number. If the third swap succeeds, move instrumentation to subsequent script execution, first audio stream and BSP changes.

## 4. Delivery order and acceptance criteria

| Priority | Work and location | Exit evidence |
|---|---|---|
| P0 launch | Complete the device matrix above. Add a visible loading stage before the blocking reads. In main.rs preflight exact pack revision, per-map BSP list, bank and script-audio availability. Apply the same validators to the direct boot and streaming paths. | Test mismatched files, short final blocks, absent audio, card removed, worker timeout and repair → retry in one session. No stale data, invalid slot swaps or indefinite waits. Explicit reduced-profile message if allocation fails. |
| P0 progression | Follow the [a10/a30 audit](a10-a30-parity.md). Add script-call traces, typed AI targets, seat ownership, save eligibility and real transition checks before visual tuning. | From the actual menu, record uninterrupted, skipped and restored routes on all difficulties. No forced teleports, lost objectives, repeated awards, or debug-only spawns. |
| P1 fidelity | Align cameras, speech, facial and body animation, attachment transforms, device states, effects and scoring to the same retail events. Build a scene ledger with actor, transform, frame and end condition. | Matched 480×272 crops and continuous movement sequences. No missing speakers, wrong seats, impossible door crossings, floating gear, unintended flashes or stale HUD. |
| P1 performance | Profile the slowest passing scenes as described below. Optimize measured bottlenecks one change per run. | Same route, same visible scene and progression hash with verified hardware frame pacing and memory margins. |
| P1 multiplayer | Exercise both maps with 0, asymmetric, default and 8+8 bots. Test both player teams, all colors, FFA, ties, respawns, score caps and restart. Compare short SELECT zoom and hold scoreboard, scope steps, reload, melee and both grenade selections. Verify vehicle entry, occupied seats, dismount, AI recovery and blood decal lifetime at pool exhaustion. | One input produces one intended action. All names, deaths, scores and winner match the event log. Team colors agree on model, HUD and scoreboard. Verify FFA and full rows in motion. |
| P2 remaining content | b30 fly-in, landing squad, beach, security override, underground map room, return and extraction. Close a50 before claiming continuous a30 → b30. Then b40, c10, c20, c40, d20, d40. | Each mission independently clears the four playbook gates before enabling campaign chaining. Test victory, death, revert, cold resume and handoff to the next installed mission. |

**Build integrity.** Expand tools/dev.py cook --all into a per-mission manifest. The current default BSP 0 path plus props and scripts can leave old sections installed. The cooker's all-BSP filter also needs explicit cinematic sections. Build into an empty staging directory, validate all references, sizes, CRCs and counts, round-trip a clean install, then promote a matched binary and pack set. Keep a rollback pair. A new binary alone cannot repair missing assets.

## 5. Performance protocol

Use PSP-3000, 333 MHz, identical firmware, storage, power mode and seed. Record the unmodified baseline, candidate, then baseline again. Separate cold reads, warm reloads, BSP changes and sustained play. Run each 90-second scene three times, then a full mission and a 30-minute reload loop. Keep screenshot capture, verbose file tracing and fast-capture off during timing. Use frame IDs to correlate CPU work with the **preceding** GE completion. Report median, p95, p99, maximum, consecutive misses and scene coordinates.

- **Proposed budgets.** 30 Hz gives 33.33 ms. Target CPU p95 ≤ 27 ms with 8 ms input/physics, 5 AI, 3 scripts/effects, 8 visibility/list generation and 3 scheduling/other. Track mixer deadlines independently. Target overlapping GE p95 ≤ 28 ms. Count ≥3 vblanks per presented frame as missed. Require zero misses in reference routes and ≤1/1,000 with no consecutive misses over a full mission. Require zero audio underruns. Report loading latency separately.
- **Memory.** Track per-thread stack low water, total free RAM and largest block, both BSP slots, active list bytes, mission high water and open handles. Target ≥6 MiB free and zero net drift across real reloads. The boot test allocates 4 KiB twice and cannot prove reload stability. Distinguish the 816 + 440 + 768 = 2,024 KiB reserved eDRAM regions from bytes of populated textures. Reserve a measured command tail per list and prevent overrun before writes.
- **Where to measure.** a10 exterior, bridge faces, hangar, cryo glass, cafeteria and corridor turns. a30 waterfall, pod interior, dropship unload, bridge, Warthog traversal and multiple rescue squads. b30 ocean landing and interior/exterior threshold. MP maximum crowd with scoreboard and vehicles. Split AI perception, path search, script wakes, visible submissions, texture switches, clipping, fill, retire waits, read stalls and audio buffering.
- **Optimization order.** Fix wrong visibility and excessive submissions first. For CPU stalls, reuse per-frame spatial queries, cache resolved script references and batch compatible materials. For GE saturation, use measured PVS/portal coverage, conservative occlusion and hysteretic LOD. Keep near silhouettes and cutscene subjects stable. For I/O stalls, prefetch from measured time-to-trigger with slot ownership and bounded retries. Recheck geometry, timing, speech, AI and saves after every change.
- **Independent evidence.** Emulator FPS, palette similarity, sampled stills and a passing harness are triage signals. Report unchecked assertions, thresholds and skipped frames. Keep ordinary-play telemetry separate from automated runs, which alter saving, progression, skip handling and sync.
