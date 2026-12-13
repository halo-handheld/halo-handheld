# Campaign update and test results

12 December 2026 · Local main 879d308 · PSP-3000, 64 MB · Xbox Rev 2 maps · EBOOT SHA-256 `753cbe0b893b9799bc9c586fa815ec7f4dc9bf9cfe2a3adca261d0d46305bf92`

**Physical PSP status remains open.** The console report places the failure at difficulty selection. The available log came from an older emulator build. No console was mounted during this pass. The launch checks below establish a working path in PPSSPP and narrow the next device test.

## Install the four files together

The local update requires the existing HALO installation with all matching level, UI, audio, script and prop data. Back up the old EBOOT and three shared packs. Merge the update's `PSP/GAME/HALO` contents into the same directory on the card. Keep the rest of the installation. The diagnostic build in HDBG is separate. Launch HALO for this test.

- Replace `EBOOT.PBP` and `packs/{a10,a30,b30}/shared.hpak`. The update includes an empty `launch_trace.flag` and a writable `perf` directory.
- A new game writes `checkpoint-v2.bin`. Version 1 stays on disk. It cannot be resumed in this build because the saved world now includes original squad counts and recording state. Restore the matching EBOOT and packs for a version 1 save.
- After one cold launch, copy `PSP/GAME/HALO/perf/boot_trace.txt` before reopening the game. Include the mission, difficulty, PSP model, firmware, enabled plugins, and whether it froze, exited or powered off. Remove `launch_trace.flag` after diagnosis to avoid extra Memory Stick writes.
- Run `python3 tools/launch_trace.py /path/to/boot_trace.txt` on the host. The trace retains the earlier boot banner. Verify the binary hash and check for `LOADING_VISIBLE` and `GROUPS` in a new run. A last successful write identifies the last observed step. It cannot establish which later instruction failed.

## Launch path

Confirming a mission now presents the selected level and difficulty before blocking reads. The loader validates file size and rewind before narrowing to a 32-bit address. Initial and streamed sections pass the same geometry, texture payload, palette, collision cell and navigation range checks before publication. An unrelated prefetch must finish before a blocking switch can claim its slot. An invalid section returns to the menu with an error. The renderer waits for the prior display list before changing slots and writes back the cache after upload.

At 480×272 with `IgnoreBadMemAccess=False`, each of the three installed missions passed Easy, Normal, Heroic and Legendary through the actual menu. All 12 controller runs produced 123 consecutive telemetry rows. The replay entered difficulty at frame 30 and confirmed at 60. Each trace showed the loading frame at 60, then matched draw, submit, successful sync and swap on 61, 62 and 63. The Pillar of Autumn switched from section 0 to 7 on 62. A Blood Gulch launch also presented three frames. These short checks cover entry only.

| Disposable fault case | Observed result |
|---|---|
| Halo shared pack absent | SHARED.HPAK READ FAILED |
| Halo first section damaged | INVALID BSP HEADER |
| Halo scripts damaged | INVALID SCRIPTS.HPAK |
| Halo props damaged | INVALID PROPS.HPAK |
| The Pillar of Autumn section 7 damaged | BSP LOAD FAILED after the first mission frame. Subsequent menu frames were excluded from mission evidence. |

## Scope of AI changes

The supplied engine references are `ai/ai_scenario_definitions.h`, `ai/encounters.c` (creation, counts and strength), `ai/ai_script.c` (references, migration and queries), `recorded_animations.c` (hover on completion) and `units/vehicles.c` (hover position). The round-trip test checked all 438 squads against local Xbox scenarios. The cooker uses former padding to retain platoon and maximum count. The 16-byte squad record size is unchanged. Older packs fall back to Normal counts and the former encounter-wide interpretation of platoon handles.

| Map | Squads | With platoon | Different endpoints | Easy / Normal / Heroic / Legendary slot totals | Shared KiB |
|---|---:|---:|---:|---:|---:|
| a10 | 144 | 91 | 40 | 210 / 210 / 193 / 213 | 2,396.6 |
| a30 | 179 | 146 | 50 | 207 / 207 / 181 / 195 | 3,097.2 |
| b30 | 115 | 86 | 45 | 180 / 180 / 184 / 221 | 2,734.1 |

These sums include mutually exclusive squads. The engine uses the first count for Easy and Normal, the integer midpoint per squad for Heroic and the second count for Legendary. A second count may be lower or zero. All three fit the 3,200 KiB shared buffer. Halo has only 102.8 KiB free there.

The simulation now distinguishes encounter, platoon and squad selectors for placement, object lists, commands and queries. Living fraction divides survivors by original membership. Strength uses normalized body health, excludes shields and subtracts the engine's 0.001 epsilon. Death preserves the denominator. A living departure adjusts it. Placements and other AI commands share one ordered 20-entry queue. Repeated explicit placements can create another wave. Same-tick queries still read the pre-application snapshot. Migration prefers the same squad, then palette variant and actor kind. The engine's separate actor-definition matching tier remains open.

## Halo transport regression

In the short bridge replay the earlier simulation placed all 17 members of lz_search. Only the seven members of platoon 0 should board. The first 64 seconds end before the scripted disembarkation. The new 100-second replay uses identical input for those 64 seconds and then holds neutral.

In a separate host test with the bridge trigger forced, the ship's previous release height was 49.69 over a cliff surface at 59.83. The script-only test without terrain adjustment was even lower at 44.81. The recorded flight crosses an area with no nearby supporting terrain. A loaded transport finishing in hover now holds altitude when its existing 20-unit ground probe misses. Hover completion stops downward drift. Passenger transforms stay attached until release. This is a PSP collision workaround. Full aircraft physics, exact seat markers and alternate landing branches require further comparison. Test high approaches and other loaded transports for excessive altitude retention.

The corrected host path released at 63.04 over a surface at 59.80. The controller replay boarded seven at 1,094, then released one every six ticks from 2,456 through 2,492. All seven were off the ship. The peak simultaneous ground count was six. Mean horizontal speed over the 508 frames starting at final release was 1.267 world units/s. The first logged target came at 2,482 and the first active projectile after release at 2,497. The player’s shield dropped from 75 at first release to 56 by the end of the run. The six transport checks pass. Keep the older aggregate checks visible. The overall run still fails the 0.25 movement threshold across the full intro and flight (0.22), and 319 of 500 images trigger the sky-color floor detector. The bridge has a visible flat blue area beyond the edge. Determine where the sky mesh ends and check collision separately before attributing every flag to a floor defect.

## The Pillar of Autumn

The shared Captain model uses 34 nodes. Raising the global pose limit from 32 to 34 preserves bone references 32 and 33. Each GE draw retains its eight-bone palette. Scripted bridge props use a different animation path. The flash at sample 224 remains a distinct issue.

The host script trace places keyes_x10 at approximately (−0.118, 2.845, 0.001) at tick 2,238 when recording 9 starts. At 2,240 the camera is near (−0.092, 3.038, 0.473). Compare samples 223, 224 and 225. The uniform fills the middle sample as the camera passes close to the actor. Capture every tick around 2,238–2,250, identify the actual rendered part, then compare the skinning transform, recorded heading and near-plane clipping against the matching reference shot. This timing correlation alone does not prove the cause.

## Final replay performance

The 6,720-tick neutral a10 run captured 672 images and switched sections 7 → 1 → 8 → 0 at frames 0, 1,317, 3,342 and 5,741. Gameplay ticks resumed at 6,645. Two crew joined the player on 6,646. The flicker check failed. The 3,000-tick a30 run captured 500 images. Its two remaining failures are described above. Both runs reported 30 fps in the emulator, with no blank frames or logged object pops. No real PSP frame rate is established.

| Final build | 95th percentile CPU time | Peak triangles | Largest prop budget overrun |
|---|---:|---:|---:|
| The Pillar of Autumn | 19.39 ms | 54,320 | 29,424 |
| Halo | 13.36 ms | 31,351 | 4,067 |

The recorded CPU metric adds simulation, AI and list generation. It excludes script time, graphics completion and storage latency. List generation alone reached 33.98 ms at a10 frame 4,266, above a 30 fps frame budget. The biggest prop overrun occurred on that frame. Moving debug-only character and projectile scans out of normal play removes unnecessary work, but debug capture cannot measure that saving.

## Next acceptance checks

1. Preserve the physical console's first failed trace before relaunching. Compare the four hashes and confirm whether the last successful step was the difficulty screen, confirmation, loading frame, pack read, draw or graphics wait. Repeat cold boot, mission restart, checkpoint reload and alternating missions without the trace flag once the fault is understood.
2. Track each passenger by squad and seat across both landing branches. Verify contact for each actor, test high-altitude approaches, restore a checkpoint during the approach and compare the next 900 ticks. Trace the later rescue sites in all orders. The seven-target counter does not establish that all seven are on navigable ground.
3. Separate sky background coverage from surface collision at the bridge. Check per-pixel depth and ray hits at the blue area, then inspect the bridge material, far tiles and sky geometry. Keep the image detector unchanged during this comparison.
4. Compare a10 crew placement and the actual clipped vertices before changing the camera. Recheck the entire hangar approach and capture the busiest frames on device without debug overlays. Preserve actor silhouettes, move distant background geometry to lower detail only after screen coverage checks, and compare graphics wait times against the 33.33 ms budget.

## Repeat the checks

Use a disposable PPSSPP profile with the same packs. The harness replaces the replay and diagnostic flags. Set both environment variables below to enable the optional asset tests. Build and cook with the repository CLI in a staging checkout. Keep the profile separate from any existing saves.

```sh
export HALO_AUDIT_MAPS="$HOME/Desktop/halo-psp-plan/extracted-rev2/maps"
export HALO_TEST_PACKS="$HOME/.config/ppsspp/PSP/GAME/HALO/packs"
python3 tools/dev.py temp
python3 tools/dev.py test
python3 -B -m unittest tools.test_mission_checks
python3 tools/dev.py harness a30 --scenario cutscene --replay a30_bridge_unload
python3 tools/dev.py harness a10 --scenario cutscene --replay /path/to/a10_final.inp
```

The host suite passed 102 Rust tests and five Python checks. The harness returns a nonzero status for any open gate, including image and full-run movement checks. Read the separate transport results in the JSON. For the remaining work see the [mission-by-mission audit](a10-a30-parity.md) and [hardware and performance plan](mission-launch-and-parity.md).
