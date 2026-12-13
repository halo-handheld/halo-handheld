# The Pillar of Autumn and Halo • mission audit

See the [campaign update](mission-update.md) for the subsequent loader and AI changes, checkpoint compatibility and new replay results. The findings below describe the earlier build.

12 December 2026 · Xbox Rev 2, build 01.10.12.2276 · PSP candidate LAUNCH-1212-2

**Both missions remain open.** The strongest progression risk in Halo is the interpretation of AI groups, transport seats and encounter state. On The Pillar of Autumn the first reproducible visual defect is a camera obstruction during the bridge sequence. The first performance hotspot to investigate is the hangar. The [launch report](mission-launch-and-parity.md) covers the separate physical-device crash, hardware procedure and release gates.

## What was measured

The scan traversed the script roots and encounter tables for both entire supplied maps. The dynamic checks cover **the opening through cryo** on a10 and **the pod through the first bridge trigger** on a30. Later sections below are source findings and required tests. No end-to-end campaign pass or device FPS claim follows from these runs.

| Retail extraction | a10 | a30 |
|---|---:|---:|
| BSPs / directed gameplay switch volumes | 9 / 12 | 2 / 2 |
| Scripts, startup / dormant / continuous / static / stub | 185 = 2 / 86 / 17 / 79 / 1 | 139 = 2 / 92 / 16 / 29 / 0 |
| Globals / triggers / device groups / named object slots | 84 / 126 / 9 / 379 | 108 / 74 / 2 / 61 |
| Camera points / flags / chapter titles / HUD messages | 292 / 221 / 3 / 31 | 25 / 59 / 2 / 11 |
| Recorded animations / decoded keys | 99 / 7,497 | 63 / 10,878 |
| Command lists / atoms | 124 / 558 | 3 / 8 |
| AI conversations / extracted lines / mouth clips | 20 / 23 / 1,038 | 59 / 81 / 1,025 |
| Encounters / squads / sum of Normal counts | 39 / 144 / 210 | 22 / 179 / 207 |
| Starting locations / firing positions | 296 / 2,381 | 390 / 4,645 |
| Scenery / machines / equipment / weapons | 424 / 245 / 32 / 29 | 739 / 4 / 61 / 19 |
| Shared pack models / textures from corrected inspector | 11 / 100 | 14 / 130 |

These are parser outputs. Counts include data from mutually exclusive paths. A placed object can be deliberately dormant. A recorded animation is a control stream, so decoded key counts say nothing about the accuracy of its resulting trajectory. Shared model counts exclude separate props and cutscene clips. A single live actor counter excludes many cinematic objects.

### Reproduce the inventory and checks

Run from the root. Use a disposable PPSSPP profile for captures. The existing harness cleans flags, overwrites harness.inp and records metrics. The scanner reads the maps and writes TSVs under harness_out/coverage. It leaves maps and cooked assets alone.

```sh
python3 tools/dev.py temp
python3 tools/mission_audit.py --maps "$HOME/Desktop/halo-psp-plan/extracted-rev2/maps"
python3 tools/dev.py inspect a10
python3 tools/dev.py inspect a30
python3 tools/dev.py harness a30 --scenario cutscene --replay a30_bridge_hold
python3 tools/dev.py harness a30 --scenario cutscene --replay a30_bridge_fall
```

The original long a10 pass used a fresh, neutral 6,720-tick input. The stock harness reuses existing replays regardless of requested duration. Verify the logged tick count. Pass `--a30-csv /path/to/debug_metrics.csv` to the scanner to measure occupancy of the axis-aligned Rev 2 bridge volume using recorded XYZ and the VM's Z allowance. The player position is rounded and sampled after simulation. An intersection does not establish the exact scheduler tick.

**Coverage method.** See [inventory](../crates/halo-cook/tests/mission_audit.rs) and [report generator](../tools/mission_audit.py). Count each reachable expression node once per script root, walking arguments and siblings. Static scripts are scanned as separate roots. Counts exclude global initializers and do not account for conditionals, repeated execution or co-op-only paths. The operation table identifies unknown names at cooking and names mapped in pack-format with no matching symbol in hs_vm.rs. The final category means “read this implementation.” It includes empty handlers, simplified branches and correctly implemented operations. A lexical match cannot certify functionality.

| Script findings | a10 | a30 |
|---|---:|---:|
| Distinct built-in names / call sites | 195 / 5,289 | 147 / 3,930 |
| Unknown to canonicalizer, names / sites | 17 / 43 | 15 / 88 |
| Mapped but no explicit VM symbol, names / sites | 5 / 47 | 9 / 125 |
| Sites requiring semantic review after the two filters | 5,199 | 3,717 |
| AI literals by reference type, encounter / platoon / squad | 244 / 46 / 258 | 271 / 152 / 99 |

Across both maps, **303 sites** need missing-function triage, including debug prints and prediction hints. Treat gates and state changes first. Add runtime counters keyed by script index, node, opcode and result. Fail the progression test on an unimplemented executed condition. Report cosmetic and diagnostic omissions separately.

## Evidence from the emulator

All runs used 480×272 readback, seeded controller input, the opening enabled, and strict invalid-memory handling. Titles, lighting and broad shot composition were compared with the supplied reference frames. The automatic sheet pairs samples by relative position. For timing decisions use matching events in the original videos and the 30 Hz frame log. The logged CPU times come from PPSSPP with readback and debug overlays.

| Route | Observation | Interpretation |
|---|---|---|
| a10 passive, 224 s, 672 images | BSP 7 at frame 0, 1 at 1,317, 8 at 3,342, 0 at 5,741. First nonzero game tick at 6,645. Active bipeds 1 → 3 at 6,646. | Opening reaches cryo. BSP changes alone do not prove shot timing or a working tutorial. Aggregate visual score 95.7%, overall **FAIL** for a flash. |
| a30 historical cutscene, 42 s, 210 images | First game tick at 888. Never intersects lz_bridge. Nearest horizontal separation about 2.26 world units at frame 1,144. One active biped throughout. | **FAIL** for character presence and movement. This replay cannot test the landing response. Aggregate visual score 91.0%. |
| a30_bridge_hold, 64 s, 320 images | Earlier left turn. Inside the bridge trigger from 1,092 through 1,919. One → 18 active bipeds at 1,094. Peak mean horizontal AI speed 0.01 world units/s, zero AI targets. Player still grounded at the end. | **FAIL** for movement and sky-colored floor samples. A craft crosses the upper left of the view. Need rider, command and activation traces before assigning a cause. |
| a30_bridge_fall, 64 s, 320 images | Same entry and spawn. Walk continues along the log. Last inside sample 1,338. Player falls to Z −40.268 and returns near the pod at 1,462. | **FAIL** for movement and floor samples. Useful death/recovery case. The view shows the player going off the side. Test collision separately. Automated respawn cannot verify a disk revert. |

**High-value visual evidence.** At a10 sample 224 (74.67 s, simulation frame 2,240) a light gray uniform fills the camera between two nearly identical dark frames. Decoded RGB differences were about 45, 46, then 1.8 between the outer frames. BSP remains 1, roughly 11.9k triangles and the same 0.015 near plane. Inspect camera-relative attachment, intervening character, culling and view-space clipping together. Capture every tick around 2,220–2,260 and compare the reference shot before hiding any geometry. The 3 Hz sample sequence cannot give the duration in game frames.

The a10 ship silhouette loses most surface detail. The bridge close-up has a visible grid overlay. In the hangar, compare the density of formations, vehicles and dark surfaces against the corresponding reference shot. The a30 crash sequence has a close view partially blocked by geometry, a bright washout and a different cabin composition. Check first-person attachment, cabin transforms, fade duration, the sky behind the waterfall and model visibility. The sky-colored lower left at the ravine persisted even when stationary. A color classifier cannot distinguish an intentional drop from missing terrain. Verify depth and collision with fixed cameras on both sides.

**Performance evidence.** Peak a10 geometry was 54,320 triangles at 1,244. The highest CPU list time was 33.94 ms at frame 4,266 in BSP 8, coincident with a 29,424 prop triangle overrun counter. 4,614 frames had a positive counter. The a30 opening peaked at 31,351 triangles and a 4,067 overrun at frame 706, 206 frames positive. An over-budget triangle counter is separate from draw-list bytes and omitted objects. Capture each pass's submitted triangles, GE list bytes, visible IDs and GE wait on hardware. The harness accepts 26 FPS and an 82% aggregate visual score and bypasses some character checks for cutscenes. Its normal 30 FPS display is insufficient evidence of a locked console rate.

## Cross-mission corrections in dependency order

1. **Preserve AI identity through the whole pipeline.** The reference `ai/ai_script.c::ai_scripting_count_internal` distinguishes the top two bits of the AI handle. The port's `hs_vm.rs::decode_hs_ai` interprets platoons as whole encounters. Preserve encounter/platoon/squad membership from halo-tags through shared_pack and PackSquad, then through placement, lists, migration and command dispatch. A single platoon test must leave its siblings untouched. Cover the 46 and 152 platoon literals. Use real actor variants and per-location overrides. a30 has two nonempty squads with a negative palette index, river_wave/wave_3_elite and the_last_stand/wolf. The current extractor defaults to Elite. The former has one requested actor with zero starts. Trace its authored source before accepting the firing-position fallback.
2. **Track original and current strength.** `ai_scripting_living_fraction` uses original membership. Strength comes from the group's current vitality fraction. The VM currently computes both from live count divided by four. This affects three a10 airlock checks and 18 fraction plus five strength sites on a30. Test empty groups, injury without death, deaths, transfers, reinforcements and save/restore. Check the original count update rules in the engine. Preserve squad difficulty population and actor variants separately from damage scaling.
3. **Fix ownership and scheduling.** The World applies up to eight placement requests and twelve AI commands in separate passes. Whole-encounter and per-squad masks can suppress later requests or duplicate earlier squads. Reproduce a mixed sequence at one tick and across migration. Track exhaustion of 64 bipeds, 64 object overrides, 24 stack frames and the 192-step thread limit. Check 32 remembered conversations against 59 on Halo. Budget by concurrent demand. Retain evidence of any eviction or lost command. Verify sleeping, wake order, skip and re-entry at every wait.
4. **Use actual seat and marker data.** Reference `units/units.c::unit_scripting_vehicle_test_seat_list` checks vehicle, named seat and object membership. The VM tests a player-in-vehicle/cryotube boolean. Loading uses fixed offsets, AI boarding caps riders at eight, and unloading picks the first rider with offsets derived from biped index. Preserve seat label, occupant, marker, parent pose and exit animation. A wrong-seat query must return false. Compare passenger positions, visibility and encounter membership on every exit.
5. **Separate alert, defense, pursuit and perception.** Six AI behaviors share an Alert command that sets 180 ticks. Test occluded sight, hearing, ally alert propagation, target selection, retreat and follow in separate controlled replays. Capture enabled, braindead, rider, encounter, platoon, squad, target, path node, previous command, firing position, position and reason for idling. On a30 log the entire interval from bridge entry until after unload. Ground speed alone misses scripted vehicle movement.
6. **Campaign difficulty.** The reviewed maps expose enemy damage 0.30/1.00/1.40/1.80 and vitality and shields 0.60/1.00/1.20/1.40, in Easy through Legendary order. This patch reads cooked values for the campaign damage paths changed and independent health/shield scaling. Source check against `game/game_globals.c::game_difficulty_get_value_by_difficulty`. The base actor values, aiming, population, projectile types and species-specific decisions still need matched event tests. Compare outcomes for identical inputs. Multiplayer uses its own configuration.
7. **Recoverability and sound.** GAME_SAFE_TO_SAVE, GAME_ALL_QUIET and GAME_SAFE_TO_SPEAK currently return true. GAME_SAVING returns false. Reproduce danger, pending dialogue, combat, transport and death while saving. Require no success message before durable completion. Test trigger state, music layer, speaker, live actor/seat IDs and next 300 input ticks after a real restore. Log missing sound hashes, start/stop, duration, preemption, mouth samples, mixer starvation and streamed seek errors.

## The Pillar of Autumn • review by sequence

| Sequence | Evidence and correction | Pass condition |
|---|---|---|
| Space and bridge | 184 camera_set and 10 relative sites across a10. Compare planet framing, hull exposure, stars, bridge displays, Keyes and Cortana focus, actor eye lines and speech. 103 custom animation sites. Model 12 has 34 nodes. Both palette indices 32 and 33 occur. models.rs caps at 32 and clamps higher indices to 31. Verify the actual shared vs cutscene renderer before attributing a particular visual artifact. | Bind every referenced bone to its authored transform, validate both LODs and stack budget. Compare shot cuts, FoV, expression, mouth and hand silhouette. No body in the lens at frame 2,240. |
| Hangar and cryo | Match Johnson, crew, vehicle paths, salutes, boarding and bay lighting. Check x10_post, linkage, main_setup, fast_setup and tutorial_setup. Validate tube power, open fraction, Sam and tech, health display, look calibration, inversion choice, movement, shields, jump and crouch. | Uninterrupted and skipped intro converge at the correct difficulty-dependent control state. No early AI, duplicate introduction, stuck input, persistent bars or repeated sound. |
| Containment to bridge | Follow cryo_bane, blam, containment_1, first_contact, crossfire, bridge and shoot. Compare friendly and opposing squads, fleeing crew, doors, explosions, arrival dialogue, inventory grant and departure. ai_force_active is unmapped at four crossfire/loop sites. Allegiance and removal have no explicit VM symbol. | Actor identity and team survive migration. Doors unlock at the proper event. Bridge crew response and departure state match for normal travel, backtrack and revert. |
| Cafeteria to tunnels | Trace cafeteria, airlock_1, flank, loop, airlock_2, knot, stairs, containment_2, lifepod_1, tunnel and cryo_search. Check approach, pursuit, alarms, glass and the first-use prompts. | Draw and collision states agree on both sides of each door. Cross each 0↔1 through 5↔6 boundary in both directions. No duplicate encounter, disappearing chase or repeated checkpoint. |
| Evacuation | Trace boom, containment_3, lifepod_2 and mission_final through the single game_won site. Check evacuation timing, final actors, cut, sound and the transition to a30. | Victory exactly once. Reload last checkpoint and repeat. Missing next map yields an explicit menu state. |

The loader created 179 machines and 60 pickups. Extraction found 245 machines with 66 excluded from automatic placement and 61 pickups with one excluded. Counts reconcile at startup. Verify later creation, destruction and collision of the remaining named objects. Across the mission, inspect 69 AI command-list calls, 10 by-unit assignments, 19 advance sites and 9 status tests. Unit emotion, item-drop control, beautify, PVS activation and convolution include explicit void handlers. Missing filter/tint calls affect bridge and tutorial sequences. Compare lighting, dialogue gain and speech priority before tuning broad exposure.

## Halo • review by sequence

| Sequence | Evidence and correction | Pass condition |
|---|---|---|
| Entry and crash | Match cutscene_intro, camera_set_first_person, canopy pose, descent, impact, crew, warning sounds, light adaptation, title, weapon and movement release. Verify the four initial machines and 80 pickups against placement IDs. | Compare all 16 camera_set sites and one relative site across the level. Correct interior viewpoint, dead/alive state and HUD timing on full and skipped paths. |
| Landing zone | lz_bridge spans X 6.755–26.427 and Y −102.673 to −93.152. Check lifeboat, landing, ledge, safe ledge, bridge and pass volumes independently. mission_lz_dropship has eight unload sites. Inspect lz_search, lz_banshee, rider assignment, descent, hover, bay doors and departure. | Hold replay must show intended patrol arrival or a documented wait condition. Vary player sight and route. Walk the center and both edges of the log. Confirm expected kill volume and safe recovery on a real save. |
| First survivors | first_marine has six Normal slots. first_wave has 39 distributed across squads. Trace mission_first_wave_1 through _6, defend, retreat, abandon, all-killed, survivor counts, conversation, pickup and vehicle delivery. | No simultaneous wave dump, early victory, duplicated rescue, passenger left in limbo or stranded objective. Compare full rescue, partial survival, all lost and fast departure. |
| Cave and light bridge | Trace cave_floor, entrance/exit saves, console power, bridge activation, passenger checks and BSP 0↔1. Validate mounted and on-foot routes with checkpoint and backtrack. | Bridge visuals, collision, navigation, controls and dialogue change together. Followers regroup without duplicates. |
| Rescue branches | Cliff, rubble and river have Normal wave/marine totals 29/5, 39/7 and 22/4. Run all six visit orders, one failed site at a time, the all-lost path, return visits and checkpoint reloads. Check mid-route groups and banshee activation. | Exactly one outcome per site. Correct one/two-rescued prompts and music. Preserve seats, objective markers and survivor identities. Verify each of the three possible extraction scripts and game_won paths. |

The transport backlog includes 45 ai_go_to_vehicle, 17 unit_set_enterable_by_player and eight vehicle_riders sites without explicit VM symbols. Also review 41 seat-list tests, 96 unload sites, 61 migrations, 34 play-and-hover calls and 40 hover commands. Unmapped ai_disregard (29), object_set_collideable (11), ai_maneuver_enable (10), ai_free_units (8) and ai_going_to_vehicle (4) affect targeting, waves and extraction. Missing damage_object, navigation-point and readied-weapon handling can break crash state, direction cues and the sniper tutorial.

## Acceptance record for each scene

Store the retail video timestamp, map/build ID, input hash, difficulty, start state, BSP, script and node, first divergence, corrected result and a continuous comparison clip. Match game ticks and audio sample times independently. As initial tolerances use one simulation tick for deterministic events and shot cuts, two pixels at 480×272 for stationary camera landmarks after matching aspect ratio, and two ticks for voice onset. Record intentional PSP compromises explicitly. Require no unresolved progression calls, unexpected actors, missing key objects, lost dialogue, camera penetrations, or unaccounted geometry drops. Re-run the hardware budgets and save/reload matrix after each correction.
