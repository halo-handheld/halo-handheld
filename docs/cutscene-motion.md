# Cutscene movement and the Halo horizon

This pass follows the [campaign update](mission-update.md) and [two-mission audit](a10-a30-parity.md). It covers scripted movement in the opening of The Pillar of Autumn and the outdoor view in Halo. The physical PSP difficulty crash is still open. The earlier twelve menu starts were on the preceding build. This build was exercised directly in two strict PPSSPP replays.

## The Pillar of Autumn

The old controller advanced all forward runs at 0.032 world units per tick with smoothing. In the supplied map, the hangar recording `pep_run` holds forward from ticks 9 through 29. The Marine's standing run moves 1.400 world units in 20 ticks. Applying the old rate left the row of Marines behind the tracking camera. At mission tick 4,650, `grunt_1` ended up near X −26.75. With the recorded controls driving animation translation, the same actor reaches X −25.95. The boots now cross the shot. The camera path was unchanged.

| Actor and state | Source cycle | Samples | Forward travel per cycle |
|---|---|---:|---:|
| Captain walking | alert unarmed move-front | 32 | 0.500 world units |
| Marine walking | alert rifle move-front%0 | 30 | 0.423 world units |
| Marine running | stand rifle move-front | 20 | 1.400 world units |

- The cooker follows model, biped and animation graph references, accepts base animations and samples the forward cycles at 30 Hz. The simulation consumes differences of cumulative frame translations, including the first step at the loop boundary. The renderer uses the same frame for the 11 body groups and applies the jaw separately. The recording owns the actor's translation.
- A false fourth argument to `custom_animation` bypasses interpolation. Large jumps in world position and expired pose history break a blend. A stop clears the custom pose and preserves independent recording state. The earlier torso flash at 2,240 was absent in the sampled replay. The camera still passes close to dark scenery.
- Idle movement uses a single clock. The fallback dialogue gesture is local to an actor with active mouth playback. The host script run observed 425 walking ticks for Keyes and 705 for Johnson. These counts describe script state, including off-camera time.
- The original vehicle type now identifies ground recordings even if the recorded camera pitches. The Warthog stays near Z 1.31 at 4,650. Steering, suspension, collision and wheel motion still need separate checks.

Source checks used the local ChupathingyCE engine in `units/bipeds.c` (movement state and frame translation), `units/units.h` (force alert bit 9), `units/units.c` (user animation and speech), and `units/vehicles.c` (type at 0x2f4). The revision 2 scenario, animation and vehicle tags supplied the data. The v6 prop model reuses four reserved bytes. An absent, truncated or zero-page clip yields an empty slice. Existing packs can still open. Install both new prop packs to see the new animation data.

## Halo

The blue wedge under the log bridge was a clipped part of the sky. Three sample rays through the gap intersect the packed horizon in front of the gameplay near plane. Outdoor skies now use the camera-relative 1/1024 transform from `render/render_sky.c`. The CPU clipper and projection use a separate 0.01 near plane for the sky pass. The world projection is restored before drawing terrain. The detector and its threshold are unchanged.

The 3,000-tick replay had seven riders aboard from tick 1,094. They left at 2,456, 2,462, 2,468, 2,474, 2,480, 2,486 and 2,492. All six transport checks passed. Mean speed after the last release was 1.267 world units/s over 508 ticks. The full-run mean was 0.220 with a required minimum of 0.25. The opening and transport interval account for most of the zero-speed samples. At most six units reported ground contact together. Confirm the remaining rider, approach timing, landing position and orders against the reference before adjusting AI speed.

## Verification and cost

| PPSSPP at 480 × 272 | The Pillar of Autumn | Halo |
|---|---:|---:|
| Simulation ticks / sampled images | 6,720 / 672 | 3,000 / 500 |
| Overall result | Pass | Fail on full-run AI speed |
| Floor-hole detections, previous → current | 0 → 0 | 319 → 0 |
| Sampled one-frame flickers | 0 | 0 |
| Logged object pops / skipped | 0 / 0 | 0 / 0 |
| CPU p95, previous → current | 19.39 → 19.22 ms | 13.36 → 13.41 ms |
| CPU maximum | 34.16 ms | 23.03 ms |
| Peak excess prop triangles, previous → current | 29,424 → 34,040 | 4,067 → 4,067 |
| Props on disk, limit 9,216 KiB | 8,916.4 KiB | 6,150.2 KiB |

Both runs reported 30 fps in the emulator. The CPU sum covers simulation, AI and display-list construction. It omits script time, graphics completion and storage latency. One a10 frame exceeded 33.33 ms at 4,266. Peak excess prop triangles increased at 4,270. Profile the closer vehicles and background models over ticks 4,200–4,300 before changing detail levels. The emulator videos sample at 3 and 5 frames per second respectively. They cannot establish every intervening frame, device performance or full visual parity.

### Reproduce

Use a disposable PPSSPP profile with invalid-memory ignoring disabled. Keep the existing installation and save files separate. Follow the thermal rules in AGENTS.md. Point the two environment variables at the supplied maps and the freshly cooked packs. The package includes the neutral `a10_final.inp` recording.

```sh
python3 tools/dev.py temp
python3 tools/dev.py cook a10 --props
python3 tools/dev.py cook a30 --props
python3 tools/dev.py build
HALO_AUDIT_MAPS=/path/to/maps HALO_TEST_PACKS=/path/to/packs python3 tools/dev.py test
python3 -B -m unittest tools.test_mission_checks
python3 tools/dev.py harness a10 --scenario cutscene --replay /path/to/a10_final.inp
python3 tools/dev.py harness a30 --scenario cutscene --replay a30_bridge_unload
python3 tools/dev.py temp
```

107 host tests and five Python checks passed. Halo's remaining movement failure produces a nonzero harness exit. For device testing, preserve the launch trace described in the [launch investigation](mission-launch-and-parity.md). Continue with a full-rate capture of the bridge and hangar, then compare foot contact, hand attachments, stance variants, turns, seated movement, shadows and dialogue timing. Sideways and reverse recordings still use the previous movement path. Full-mission scripting, checkpoints, live combat and subsequent cutscenes remain separate verification work.
