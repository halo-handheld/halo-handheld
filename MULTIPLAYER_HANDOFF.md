# Multiplayer handoff · Dedicated 1v1 on main

The active server work is in the main checkout. The separate multiplayer directory is being used by the PSP performance branch. Keep those edits separate. Older sections below record earlier milestones and paths.

## ONL-04 · Live moving-target check & input-lead decay

Use the [crossing check](docs/dedicated-server.md#measure-shots-against-a-moving-player) to send simultaneous controls through two PPSSPP clients. The private test server fixes the spawn seed and records each tick. It leaves player actions, shot validation and scoring to the standard multiplayer path. The separate diagnostic build records rendered poses, snapshot corrections at matching prediction ticks and the shooter’s confirmed totals. It cannot be picked up by the normal PSP sync command.

Dedicated clients now gently decay excess `lead` after a latency spike (with a dynamic `lead_floor` to prevent oscillation on steady high RTT) and shed sustained excess send-cursor cushion (`excess_snaps >= 3`) without dropping discrete button presses, while keeping the 133 ms (4-tick) server rewind ceiling unchanged.

| Added RTT, shooter / runner | Loss per direction | Confirmed hits / shots | Moving hits / shots | Snap-to-fire gap | Mean target gap, live → rewind | Largest runner correction |
| --- | --- | --- | --- | --- | --- | --- |
| 50 / 100 ms | 2% | 14 / 42 | 12 / 28 | 3–4 ticks (med 4) | 0.2465 → **0.0536** (was 0.1737) | 0.1279 |
| 150 / 200 ms | 5% | 14 / 42 | 12 / 31 | 7–9 ticks (med 7) | 0.3997 → **0.2489** (was 0.3160) | 0.0000 |
| 50 / 100 ms | 2% plus six consecutive inputs dropped | 12 / 42 | 9 / 36 | 3–5 ticks (med 4) | 0.2531 → **0.0574** (was 0.1147) | 0.1407 |

Distances are in world units. Each row is a single emulator run on unified `main` (merging `perf/psp-opt-fidelity` + `ONL-04`). Moving samples stop at first death. The server and shooter agreed on cumulative hits and shots in all three runs. At 50/100 ms RTT, shedding excess input cushion brought the snapshot-to-fire gap from 5–6 ticks down to 3–4 ticks (inside the 4-tick / 133 ms server rewind cap), cutting mean moving-target rewind error by **3.24×** (`0.1737 → 0.0536 wu`). Two deterministic unit tests (`dedicated_lead_decays_after_stall_and_sheds_excess_cushion_without_dropping_fire` and `dedicated_lead_floor_locks_on_steady_high_rtt_without_oscillation`) cover decay, button preservation, and anti-oscillation floor locking. Physical PSP and real internet validation remain next.

### Fixture compatibility

The full workspace run passed 322 host tests. The opt-in live test also finished 15–1 on tick 4,904 at 50/100 ms added RTT and 2% simulated loss. Both PPSSPP clients retried the dropped result acknowledgments and fired five rounds each after rejoining. The scoreboard showed both default profiles in red in free-for-all. The first-to-15 controller supplies movement only in that separate scripted first round.

- The first-to-15 controller now sidesteps after five seconds in close quarters. Its previous route could stall across the creek ledge. Seed 10 completed 15–1 in host simulation on both Battle Creek packs, on tick 4,904 with the prepared emulator copies and tick 5,272 with the newer installed pack. Only the test controller uses this route.
- The cover regression now reads `HALO_TEST_PACKS`. It retains short-range bullet and sight-line checks for legacy opaque foliage, verifies the cutout materials in the newer packs and checks real tree trunks and boulders. These test updates adapt the map findings from `0eb90df` without merging unrelated performance changes.

## ONL-04 · Dedicated movement and shot timing

- The [delay-change check](docs/dedicated-server.md#change-delay-during-a-match) uses two ordinary PPSSPP clients. Private clients need `python3 tools/dev.py pair build` once after updating. No changes to Ad Hoc packet formats or the installed game.
- The client buffers remote poses, predicts through short control gaps and increases its sending lead after sustained stalls. The server uses each connection’s countdown timing for a fixed three- or four-tick target history offset. This approximation has a ceiling of 133 ms. The server still owns all hits. Instant rays and traveling sniper shots use the history. Grenades, rockets, needles and melee stay live.
- Battle Creek with 2% loss and added RTT changing from 50/50 to 50/200 ms applied 86/90 and 87/90 inputs in the measured recovery window. Whole-round coverage was 94.1% and 93.3%, then 94.0% and 92.0% on rematch.
- Blood Gulch with 5% loss and added RTT changing from 0/100 to 150/50 ms applied 84/90 and 87/90 inputs in the same window. Whole-round coverage was 90.0% and 92.1%, then 88.0% and 93.3% on rematch. The first countdown selected distinct three- and four-tick rewind offsets.
- The host tests include a moving-target test for both shooting seats with pistol and sniper, plus blocked rays, stale lives, teleport resets and the live-position baseline. The live delay checks measure input delivery and firing. Aiming under real Wi-Fi jitter and the physical PSP remain unverified.

## ONL-03 · First-to-15 results and rematch

- Use the [finish check](docs/dedicated-server.md#play-through-a-complete-first-to-15-test) with prepared private clients. Scripted controls are confined to the test server’s first match. The two clients load, receive the simulation, submit their scores and start the rematch through the regular network stack. The release binary has no scripted controller.
- On Battle Creek at 50/100 ms added round-trip delay and 2% packet loss, both emulators confirmed a 15–1 finish on tick 4,315. The losing seat respawned 14 times and the winner once. Both returned to the same lobby, readied again and fired in the rematch. A second run at 50/200 ms and 5% loss deliberately dropped each client’s first score acknowledgment. Both retries, the final screens and the rematch passed.
- The installed-pack regression covers immediate, delayed, incorrect and missing result replies. Host tests also exercise disconnects during loading, play and postgame. Full matches on a real PSP and across the internet remain unverified.

## Dedicated timing checkpoint on main

- Both PPSSPP clients now measure delay independently during countdown. The [test guide](docs/dedicated-server.md#simulate-two-different-internet-connections-on-one-mac) covers the local delay and loss controls. Rebuild private clients once with `python3 tools/dev.py pair build` if they predate this checkpoint.
- On Battle Creek with 50/200 ms of added round-trip delay and 2% simulated loss, the previous 200 ms client supplied inputs on 68 of the first 300 simulation ticks. Its rematch timed out with zero through tick 150. In the new run that seat supplied 253/300 and 141/150 respectively. Blood Gulch also passed with 0/100 ms and 5% simulated loss. These are individual emulator runs. The checks include firing, quitting, rejoining and starting another match.
- The full delay and loss matrix, mid-match latency changes and physical PSP testing remain open. Keep the server on trusted networks. No cloud resources were created.

## Dedicated LAN checkpoint

- [How to join, host and test](docs/dedicated-server.md) covers the Mac, two PPSSPP instances and PSP Infrastructure Wi-Fi. Quick start in this prepared checkout is `python3 tools/dev.py pair dedicated`. For one emulator and a second device on the LAN use `python3 tools/dev.py pair server-lan`. The launcher prints the address.
- [halo-server](crates/halo-server/src/main.rs) runs a single headless 30 Hz Slayer arena per process. [Round logic](crates/halo-server/src/round.rs) uses the existing simulation, input history, seat-specific snapshots, projectile owners, score acknowledgments and bounded retries. Both clients are guests. An exit reopens a seat and ends the round. The older `halo-relay` still supports player-hosted rooms.
- [Dedicated Server](crates/halo-menu/src/lobby/server.rs) remembers one address, UDP port and Wi-Fi slot in `server.txt`. The standard Host and Join choices retain the legacy relay setting when `relay.txt` is present. The dedicated client ignores that file. No files were installed to a PSP or the shared PPSSPP game.
- Local verification covered two PPSSPP clients on Battle Creek, Blood Gulch and Hang 'Em High. Server logs showed both clients firing. The guest remained in the lobby after the other player quit. On all three maps the departing client rejoined and started another match. All 309 workspace host tests passed with the installed packs and original map audit enabled.
- Real PSP versus Mac on the dedicated LAN server remains open. Exercise asymmetric delay and loss before expanding to six players. Internet access, account security, vehicles, team rules and a multi-server browser remain future work.

## Previous handoff · Dedicated UDP relay and PSP to Mac

**Playable Real PSP (full 64 MB RAM, no `atpro.prx`) ↔ Mac PPSSPP 1v1 multiplayer is verified live over our dedicated Rust UDP relay server (`halo-relay`) on `codex/multiplayer`!** Isolated private PPSSPP memory sticks live under `target/ppsspp-pair/{host,guest}`, leaving `~/.config/ppsspp/PSP/GAME/HALO` and Gemini's `main` checkout untouched.

## Commands to run the Dedicated Server + PPSSPP

### Option A — One command (launches BOTH `halo-relay` UDP server AND Mac PPSSPP):
```sh
cd <HOME>/.codex/worktrees/multiplayer/halo-psp-port
/opt/homebrew/bin/python3 tools/dev.py pair online
```
*(Optional overrides: `--ip 198.51.100.3 --port 27400`; auto-detects Mac LAN/hotspot IP if omitted.)*

### Option B — Run the dedicated `halo-relay` UDP server standalone (for PSP ↔ PSP or manual PPSSPP):
```sh
cd <HOME>/.codex/worktrees/multiplayer/halo-psp-port
./target/release/halo-relay --bind 0.0.0.0:27400
```
- **Real PSP setup (`ms0:/PSP/GAME/HALO/relay.txt`):** Line 1 = `<Mac_IP>:27400` (e.g. `198.51.100.3:27400`), optional Line 2 = PSP Wi-Fi SSID (e.g. `MyHomeWiFi`).
- **Real PSP `seplugins/PLUGINS.TXT`:** Keep `atpro.prx` **OFF** (`game, ms0:/seplugins/atpro.prx, off`) so your PSP-3000 gets full **64 MB RAM** (no `props.hpak` / `MAP FILE READ ERROR`).
- **Automated 2-PPSSPP end-to-end relay check:** `/opt/homebrew/bin/python3 tools/dev.py pair relay-check --port 27401`

## Playtest Feedback Backlog (Real PSP ↔ Mac PPSSPP, Dec 17 2026)

1. **Third-person muzzle flash & bullet fire:** Other Spartan firing shows no muzzle fire or bullet streaks coming out of their gun.
2. **One-click Join → Lobby flow:** Remove the extra "pick host" and "accept match" confirmation screens — pick a room and press `X`, land straight in the lobby, and press `X` to Ready.
3. **Server/join stability polish:** Harden PSP Infrastructure Wi-Fi (`sceNetApctl` persistent warm stack, retry on handshake flake, live room list refresh, longer timeouts, sorted rooms) so creating and joining rooms is rock-solid.
4. **Solid third-person Spartan mesh:** Eliminate the missing-triangle gaps visible on the Spartan helmet/visor/torso/arms (caused by `shared_pack.rs` triangle deletion filter).
5. **First-person armor arm color:** Match Master Chief's first-person armored gauntlets/forearms to the player's multiplayer armor color while keeping rubber gloves dark charcoal.
6. **Head-anchored 3D nametag:** Project hovered player nametags above the player's head in 3D space instead of sticking to the crosshair/muzzle.
7. **Warthog driving & physics balance:** Fix overly eager tumbling/flying bounce; make acceleration & top speed noticeably slower and heavier than before, with driving just a tiny bit looser/harder (not uncontrollable).

## Play two-instance PPSSPP ↔ PPSSPP on this Mac

```sh
cd <HOME>/.codex/worktrees/multiplayer/halo-psp-port
python3 tools/dev.py pair run
```

1. **Left window (Host):** `Multiplayer` → `Host Ad Hoc` → wait in the room (shows room code `HPxxxxxx`).
2. **Right window (Guest):** `Multiplayer` → `Join Ad Hoc` → pick the Host's room → pick `Host` → accept the offer.
3. **Both windows:** press `X` to `READY`.
4. **Left window (Host):** press `START` (or `Start Match`) to begin synchronized loading, the 3-second countdown, and live 1v1 Slayer!
5. To rebuild the `--duel` EBOOT into the private pair after code edits: `CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true python3 tools/dev.py pair build`. To run the automated end-to-end verification: `python3 tools/dev.py pair check`.
6. To play **Real PSP ↔ Mac PPSSPP** over your home Wi-Fi (auto-detects your Mac LAN IP, enables PPSSPP's built-in PRO Ad Hoc server with `PortOffset = 0`, and keeps your normal PPSSPP config untouched): `python3 tools/dev.py pair lan` (optional `--ip <addr>` override).

## MP-08e · Device cancellable loader, live 1v1 duel loop & PPSSPP pair

- **Lobby unlock & cancellation (`crates/halo-menu/src/lobby/{input,frontend,view,network}.rs`):** Added opt-in `Network::with_play(&mut menu)` so setup-only tests still validate `PLAY LOCKED`, while playable devices show `START MATCH`, enable `Guest::with_loader()`, support `[O] CANCEL` during loading, surface `LoadFailure` diagnostics, and display the previous round score (`LAST ROUND`) on return to lobby for instant rematches.
- **Incremental cancellable device loader & live session (`crates/halo-psp/src/mp_session.rs`, `main.rs`, `prop_renderer.rs`, `models.rs`, `hud.rs`):**
  - `StagedLoader` reads `bsp0.hpak`, `shared.hpak`, and `props.hpak` directly into the existing fixed boot slabs (`section_slot_a`, `shared_buf`, `PROP_PACK`) in bounded slices per 30 Hz frame while servicing the Ad Hoc lobby link, closing any open `SceUid` immediately on drop/cancel.
  - Once both peers confirm load completion, `DuelSession::Playing` runs `multiplayer.tick_game(...)` at 30 Hz with local `ControlsConfig` bindings (`look_scale` + `invert_y`), submits 3D spatial audio, renders zero-mutation guest presentation overrides (`DuelRenderOverrides` for smooth client prediction + remote host Spartan + projectile interpolation), draws countdown / `CONNECTION SLOW...` / `Results` / `HOST` vs `GUEST` scoreboard & reticle hover overlays, and returns cleanly to the connected lobby on round completion (or tears down cleanly on Pause → Quit).
- **Verification:**
  - All **295 host tests** passed (`0` failures, `0` skips), including new `mp08e_playable_lobby_starts_load_cancels_and_restarts_with_fresh_ticket` with real `ui.hpak` font layout checks.
  - `port_audit.py crates/halo-psp/src` returned `No findings`.
  - Built `--duel` EBOOT (`2438 KB`, `MEMSIZE=1`, `DISC_ID=HBMP00001`) into `target/ppsspp-pair/{host,guest}`.
  - Live `python3 tools/dev.py pair check` verified Host ↔ Guest discovery, room join, `START MATCH`, `LOADING MATCH`, synchronized 3-second countdown, live Battle Creek spawning with Red Host / Blue Guest Spartans visible to each other, networked movement & Assault Rifle firing (`60 → 56` synced across both windows), 2-player `AD HOC 1V1 SLAYER` scoreboard, and clean Host Pause → Quit triggering `CONNECTION SLOW...` on Guest.
- **Next steps:** Interactive Battle Creek & Blood Gulch playtesting across two PPSSPP windows (including full 15-kill round finish → return-to-lobby rematch), then real PSP ↔ PSP hardware validation with `EBOOT.PBP` (`--duel`) and Slayer-table-cooked `bsp0.hpak` packs on both consoles.

| Checkout | Location |
| --- | --- |
| Multiplayer branch | `codex/multiplayer`, forked from `main` at `4c103b6` |
| Multiplayer worktree | `<HOME>/.codex/worktrees/multiplayer/halo-psp-port` |
| Gemini's main worktree | `<HOME>/Desktop/test-work/halo-psp-port` |

## Resume with Gemini or Codex

Open the existing multiplayer directory in the other agent. Leave the main checkout in place. Only one agent should edit the multiplayer checkout at a time.

```sh
cd <HOME>/.codex/worktrees/multiplayer/halo-psp-port
git status -sb
git log -1 --oneline
git log --oneline main..HEAD
```

The current branch should be `codex/multiplayer`. Read [AGENTS.md](AGENTS.md), the [plan](docs/multiplayer.md) and [lobby preview](docs/multiplayer.html#preview). Keep the PSP build, PPSSPP staging and hardware installation on hold. The normal build command stages files in a shared emulator directory even from a different worktree.

## MP-08d · Impact effects and spatial audio

The multiplayer worktree includes committed main through `c9892a6`. Keep changes on `codex/multiplayer` until Gemini finishes on main.

- Both peers now need [simulation revision 10](crates/halo-net/README.md#driving-a-two-player-round). The [impact history](crates/halo-net/src/play/effects.rs) retains up to 12 events across six simulation ticks. A guest uses the sequence number to replay each fresh event once. The [shared effects code](crates/halo-sim/src/impacts.rs) handles surface marks, sparks, explosions and spatial sound. Host collision, damage, score and random state stay independent of guest presentation.
- Snapshots use 227–1,200 bytes. Events use only space left after player, pickup and flight records. Heavy bursts and long packet loss can drop cosmetics. No extra datagrams, retransmission timers or heap allocations were added. Projectile trails, scorch marks and camera shake are outside this checkpoint.
- All 294 host tests passed with no failures or skips, including 31 MP-08d tests. The [Battle Creek replay](crates/halo-menu/tests/mp06/play.rs) matched all 47 impact sounds in order, position and volume through the paired link. Both previous 594-tick recordings still matched byte for byte. [Loss and duplicate tests](crates/halo-sim/src/multiplayer/tests.rs) covered both seats, a flight completed between updates, repeated round initialization, particle ring wrap, expiration and local versus remote shield feedback. [Protocol tests](crates/halo-net/tests/play.rs) covered malformed histories, stale rounds, sequence wrap and the full packet budget.
- No PSP build, staging, emulator play or hardware test was performed. Live rendering and sound on a device remain unverified. The lobby Start action is still locked.

**Next checkpoint** — connect the prepared duel loader to the device session in cancellable steps. Keep servicing lobby traffic while files load. Test cancellation, a peer leaving and re-entry with a new ticket before connecting match start. The installed map packs still need the Slayer start table for device play. Host tests supply it in memory.

## MP-08d · Persistent projectiles

The multiplayer branch includes committed main through `c9892a6` in merge `a5fc314`. The menu conflict was resolved by keeping the multiplayer home, ad hoc lobby and all three local practice maps. The network duel still targets Battle Creek and Blood Gulch. Gemini’s main checkout remains untouched.

- Revision 9 added the flight records. Snapshots include all active needles, rockets and sniper rounds with stable slots, owners, remaining ticks, positions and velocities. The host resolves impacts and delayed hit feedback for either seat. Campaign difficulty and camera ownership no longer give the two human seats different collision or damage rules for these flights.
- The [duel adapter](crates/halo-sim/src/multiplayer/projectiles.rs) allows 28 live slots. Two temporary slots allow the final sweep of an expiring object and a new launch in the same tick. When all slots remain occupied, the simulation suppresses an additional launch before spending inventory. The offline pool is unchanged. Revision 9 snapshots ranged from 225 to 1,185 bytes. The [guest presentation helper](crates/halo-sim/src/multiplayer/network.rs) interpolates on a copy and snaps after gaps, removal or reuse.
- All 290 host tests passed, with zero failures or skips, including 27 MP-08d checks. The [paired tests](crates/halo-sim/src/multiplayer/tests.rs) cover duplicate and reordered packets, simultaneous launches, lost removals, reused slots and delayed hits after switching. Both seats reached the same tick-by-tick cadence as a solo run at peak occupancy. The [installed map checks](crates/halo-sim/src/multiplayer/items.rs) use the existing in-memory start tables and verify matching world hashes during flight on both maps. The two previous 594-tick Battle Creek recordings still match byte for byte.
- No PSP build, staging, emulator play or hardware test was performed. Start stays locked until device integration.

## MP-08d · Synchronized pickups, drops and respawns

Pickup checkpoint `2b33070` is integrated with Gemini’s main through `364f6ed` on the multiplayer branch. The combined host suite passed all 276 tests, with zero failures or skips. Both 594-tick Battle Creek recordings from the previous checkpoint reproduced byte for byte. The new pickup tests exercise separate scenarios. The main checkout was left unchanged.

- [Duel item handling](crates/halo-sim/src/multiplayer/items.rs) loads grounded placements in verified pack order without applying the campaign starting profile. The host accepts the existing Use binding and handles automatic collection. Explicit swaps take priority, then the nearer eligible seat wins. Exact ties use tick parity. New drops become eligible on the following tick. The eight drop slots rotate when full. Map slots keep their own identities and restock on the scenario round clock.
- Battle Creek has 22 supported placements and Blood Gulch has 24. The older packs classify camouflage as ammo and Blood Gulch shotguns as another item. These entries are excluded until the simulation supports them. Plasma grenade pickups are distinguished by model. The tag reader now preserves the scenario period, falling back to the collection and then 30 seconds. The cooker stores it on flagged placements. Compatibility rules for the installed packs are checked against both supplied Xbox maps. No recook, PSP build, PPSSPP staging or console install was performed.
- Revision 8 introduced the item state. Each snapshot carries the complete current state with unchanged placements omitted. Guest inventory, local prompts, notices and charge timers recover on the next accepted snapshot. Revision 8 snapshots ranged from 221 to 453 bytes.
- Seven focused tests passed, covering dropped input, reordered snapshots, slot replacement, contested collection, partial transfers, respawn, malformed state, bounded packet sizes and overshield audio. The installed BSPs still lack the multiplayer start trailer. Tests add the source starts to private copies in memory only.

## MP-08d · Ranged actions and hit feedback

The multiplayer branch includes Gemini’s committed main changes through `bfc72f0`, merged here in `1621ae1`. The main checkout was left alone. No PSP build, shared PPSSPP staging or hardware install was performed.

- [Duel](crates/halo-sim/src/multiplayer.rs) uses the existing game simulation for both starting items, collision, manual and automatic reload, damage and scores. The host accepts normalized input from each human. Only confirmed actions affect the guest’s first-person view. The viewer gets local audio, spatial audio for the other player and a directional damage cue.
- Both endpoints need [simulation revision 7](crates/halo-net/README.md#driving-a-two-player-round). Input remains five bytes per sample. Each 199-byte snapshot includes both players’ timers, confirmed shot and hit totals and last fired item. Only movement and crouch carry through gaps. The guest can recover a hit even if the shooter has changed slots. Several missed actions may yield one combined cue on the next update.
- All 269 host tests passed with both asset directories set. The [paired map tests](crates/halo-menu/tests/mp06/play.rs) cover two consecutive dropped inputs, manual reload and slot changes on both maps. [Simulation tests](crates/halo-sim/src/multiplayer/tests.rs) cover a delayed automatic reload, cover blocking damage, counter wrap, local and remote feedback, respawn, and duplicate winning snapshots for either seat. Comparing the old melee recording exposed a cooldown that had stopped ticking during death. After the fix the full 594-tick melee recording matches the prior checkpoint byte for byte.
- The new Battle Creek recording uses two scripted controllers and zero bots. Both seats score hits with no melee input. The host scores at ticks 166 and 541. The guest respawns at tick 255. The full trace reproduced byte for byte. The [11-second desktop clip](<HOME>/.codex/visualizations/2026/12/12/<SESSION_ID>/MP08d-ranged/Battle-Creek-ranged.mp4) shows the first exchange and respawn. Its camera, flashes and hit counters are for observation. The [source folder](<HOME>/.codex/visualizations/2026/12/12/<SESSION_ID>/MP08d-ranged/replay-source/README.md) includes the trace and reproduction steps. The normal PSP interface and live wireless play remain unverified.

To regenerate the ranged trace, set the asset paths below, check temperature and choose a new file. The previous `HALO_DUEL_TRACE` switch still records the separate melee test.

```sh
HALO_RANGED_TRACE="$TMPDIR/battle-creek-ranged-$(date +%s).csv" CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true python3 tools/dev.py test mp08d_battle_creek_ranged_replay
```

## MP-08d · Inventory and visible equipment

The earlier desktop replay skipped the held model pass, and its recording omitted equipped items. The corrected [Battle Creek film](<HOME>/.codex/visualizations/2026/12/12/<SESSION_ID>/MP08d-inventory/Battle-Creek-1v1.mp4) uses the actor’s animated hand and the installed prop pack. The [recording and scripts](<HOME>/.codex/visualizations/2026/12/12/<SESSION_ID>/MP08d-inventory/replay-source/README.md) live alongside the video outside Git. Use those scripts for new traces. The first 28 fields are unchanged. Fields 29–32 now give the host slot and subtype followed by the guest slot and subtype. Sound events follow.

- Revision 6 used a 179-byte snapshot carrying both slots, counts and the selection for each player. The confirmed local item drives the first-person animation. A remote switch leaves the local view alone. Pending presses survive a full input window and clear on death.
- All 262 host tests passed with the installed packs and map directory. The [paired test](crates/halo-menu/tests/mp06/play.rs) drops the guest switch packet and its first retry on both maps. The second retry recovers the switch once. Tests also check both starting models and textures, malformed slots, stale snapshots, interrupted switches and respawn.
- A second run produced an identical trace for the 14-second observer clip. The host changes at ticks 35 and 103, the guest at tick 98. The guest loses the held model on death at tick 232 and regains the starting model on respawn at tick 321. This is a desktop rendering of scripted inputs over in-memory links. The shared grip pose and absence of a dedicated third-person melee clip are still visible. The PSP renderer already has its own held model pass. Device rendering remains unverified.
- Main through `57ddcf6` remains integrated. No PSP build, emulator staging, or edits to the main checkout in this checkpoint.

## MP-08d · First scoring action, round results and rematch

This is a portable checkpoint within MP-08d. Main through `57ddcf6` was merged into this worktree in `477dec5`. The shared simulation now reads the optional offline control sample where the merged code previously assumed a single player. The main checkout was not modified.

- Both human seats can use the existing melee action. The host owns movement, contact resolution, score and respawn. A missing packet cannot repeat the action. Remote human damage now uses player audio instead of campaign dialogue and enemy drops. Each seat has a separate footstep timer.
- [NetworkDuel](crates/halo-sim/src/multiplayer/network.rs) freezes the winning tick. The last full snapshot and an exact echo of its totals retry every 200 ms. Both seats must opt in again to rematch. [Protocol notes](crates/halo-net/README.md#finishing-a-round-and-playing-again) cover the lifecycle. Revision 5 used a 157-byte snapshot that included each player's animation clip, phase and action cooldown.
- All 258 host tests passed with the two asset directories set. Four MP-08d tests cover the Battle Creek replay, both winners starting one point short, loss and duplicates, malformed scores and the room transition into a new round. The transport test supplies an end-of-round fixture. The paired map replay tests real inputs, scoring and respawn. A complete first-to-15 game on two devices remains unverified.
- The [paired replay](crates/halo-menu/tests/mp06/play.rs) produced a 14-second 960×544 desktop observer film at 30 fps. Two scripted controllers and no lobby bots. The host scores at tick 232 and the guest respawns at tick 321. The replay uses the host's motion, the installed map, character animations and sound events. The spectator overlay and camera are presentation for this clip only. The PSP build, PPSSPP staging and hardware were left untouched.
- Local film folder is `<HOME>/.codex/visualizations/2026/12/12/<SESSION_ID>/MP08d`. The `replay-source` subfolder holds the recording, renderer, audio mix script and reproduction notes. The MP4 is kept outside Git. To regenerate the trace with the MP-07 asset environment below, choose a new output file and run the following after checking temperature.

```sh
HALO_DUEL_TRACE="$TMPDIR/battle-creek-$(date +%s).csv" CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true python3 tools/dev.py test mp08d_battle_creek_paired_replay
```

## MP-08c · Countdown and network movement

[Link::tick_game](crates/halo-net/src/transport.rs) now drives [NetworkDuel](crates/halo-sim/src/multiplayer/network.rs) over the admitted connection after both loads are confirmed. [Adapter notes](crates/halo-net/README.md#driving-a-two-player-round) describe the frame order and HPGM v1 packets. Both peers need simulation revision 4.

- The host announces a three-second countdown and waits for a matching acknowledgment from the last second. The guest waits for a full snapshot. A failed start clears readiness on both sides. Inputs, snapshots and lobby traffic share one bounded receive loop.
- The host advances both players at 30 Hz. The guest sends up to three input samples per packet. The host sends 15 full movement snapshots per second. The guest replays pending movement on a copy for its own view and interpolates the host. A faster guest can queue at most eight ticks and keeps a pending jump while waiting.
- All 250 host tests passed, including nine new checks. [Paired replay](crates/halo-menu/tests/mp06/play.rs) used in-memory copies of the Battle Creek and Blood Gulch packs with each endpoint hosting in turn. It dropped tick zero, lost consecutive inputs, delivered an older snapshot after a newer one, repeated a snapshot and compared world hashes on updates. It also tested the wrong sender, cancellation and different clock origins. [Driver tests](crates/halo-sim/src/multiplayer/tests.rs) and [packet tests](crates/halo-net/tests/play.rs) cover deadlines, bad fields, gaps, a fast guest and tick wrap. Repeat with the MP-07 environment below and filter `mp08c_`. Set both asset variables so the installed map cases run.
- The PSP menu still blocks Start. The portable driver needs a device loader, launch flow and renderer integration. Match actions, results and rematch remain pending. No EBOOT was built, no packs were written, and no emulator session or device WLAN test was run. This checkpoint measures behavior in memory only.
- The multiplayer worktree includes main through `5cbebe7`. Main had reached `a0286b7` at this checkpoint. Recheck the histories before integrating. The newer changes affect the shared simulation and should be reviewed before MP-08d gameplay work.

## MP-08b · Synchronized map loading

Committed main through `5cbebe7` is integrated into this branch, including Gemini’s HUD and collision changes. Main itself was left alone. Earlier sections record historical milestones.

- [Adapter instructions](crates/halo-net/README.md#coordinating-two-map-loads) cover the handshake. The [host and guest](crates/halo-net/src/lobby/load.rs) bind each loader to a session, join attempt, revision, round, rules, map digest and seat. HPLB keeps its v1 envelope and 37-byte maximum. Simulation revision 3 rejects older peers. Only a guest with an attached loader should opt in via `Guest::with_loader`.
- [DuelLoad](crates/halo-sim/src/multiplayer.rs) verifies the three staged files in 16 KiB chunks using the same framing as card preflight. It reuses the geometry hash when checking the Slayer table. The last step validates the pack tables and initializes the two humans with BSP and prop collision. The returned `PreparedDuel` has no advance method. A local success cannot start play.
- At 500 ms intervals the two peers retry status and acknowledgments. The project’s proposed 30-second loading deadline uses each device’s own clock. Failure or cancellation invalidates the round and clears readiness. A lost connection releases the guest seat. Measure card time on hardware before tuning this deadline.
- All 241 host tests passed, including eight MP-08b checks. [Transport tests](crates/halo-net/tests/portable/load.rs) exercise retries, lost confirmations, timeout, stale callbacks, cancellation and wraparound. [Asset tests](crates/halo-menu/tests/mp06c_content.rs) used in-memory copies of the installed packs with the source Slayer tables. Both map pairs reached matching tick-zero worlds. Changing any one file or cancelling mid-check preserved the previous world. Repeat with the MP-07 environment below and filter `mp08b_`, or omit the filter for the full suite.
- The PSP menu still blocks Start. The portable path consumes staged bytes. The device loader, countdown, gameplay and a loading screen are still pending. No new EBOOT, installed files, device WLAN test or live screenshots were produced.

## MP-08a · Packaged Slayer starts and compatibility

The [BSP writer](crates/halo-cook/src/main.rs) appends a [528-byte Slayer table](crates/pack-format/src/slayer.rs) to BSP 0 for Battle Creek and Blood Gulch. It stores up to 32 scenario rows in order, a version, mission, BSP, base length and checksum. Existing geometry offsets and campaign files stay unchanged. The [portable simulation](crates/halo-sim/src/multiplayer.rs) can now use `Duel::from_bsp` to validate the map, collision and starts before resetting the world.

- [PSP preflight](crates/halo-psp/src/mp_content.rs) checks the table during the existing file scan. It keeps the 16 KiB scratch allocation and one open file. A bad table disables only its map. An old BSP remains usable offline. Network setup reports `UPDATE BSP0.HPAK STARTS` if both tables are missing.
- HPLB wire version stays at 1. Simulation revision 2 requires the new checks. Fully valid packs with different starts still produce different lobby digests. Each handheld will eventually need a shared simulation digest independent of rendering data.
- Host tests used in-memory copies of the existing BSPs. All 230 tests passed after integrating main through `310c80d` in `efb5a74`, including six new MP-08a tests. The [map test](crates/halo-menu/tests/mp06c_content.rs) round-tripped all 22 Battle Creek and 16 Blood Gulch rows and simulated 30 ticks per map. Run the commands under MP-07 with filter `mp08a_` or omit the filter for the full suite.
- The installed files are unchanged. When device work resumes, regenerate BSP 0 for both multiplayer maps from this branch and use matching packs on both devices. No PSP build, cook to disk, staging, WLAN test or install was performed. Lobby Start remains locked.

The second integration includes Gemini’s main commit `7eb77d3`. A remote fall now plays a spatial sound at the other player’s position. Only the local seat receives the death camera and local audio. All 232 host tests passed after reconciliation, including both local seat assignments. MP-08a is committed at `213c5ba`. No changes were made to the main checkout.

## MP-07 · Two human slots in one simulation

The main sync at `efb5a74` reconciled Gemini’s kill feed initialization and collision-aware `step_pickups` with the human constructor and offline tick.

- [Duel](crates/halo-sim/src/multiplayer.rs) borrows the existing world and collision data. It validates FFA rules, bots off and two usable starts before resetting the world in place. Start it before applying map-specific settings. The host always owns slot 0 and the guest owns slot 1. The viewer selects the local HUD, camera and helmet sounds.
- On each device, map controls and apply local look preferences before converting to `Movement`. One `Frame` contains both owners' movement, look, jump and crouch. Call `Duel::advance` once per 30 Hz simulation step. Duplicates and gaps leave the world unchanged. The network layer still needs missing-input handling. Avoid running the offline world tick or bot round loop alongside the duel.
- Each human has separate jump state and a 90-tick respawn timer. The start pool uses BSP floor checks and the CE free-for-all distance rating. Ties rotate in scenario order. If every start is occupied, the player stays dead until one clears. This covers a two-human world without vehicles. The full retail spawn selection algorithm remains unverified.
- [Scenario reader](crates/halo-tags/src/lib.rs) filters the four game-type fields in each 52-byte starting location. [Tests](crates/halo-sim/src/multiplayer/tests.rs) can read the source maps and collision packs directly. Reference points in the supplied engine source include `scenario/scenario_definitions.h`, `game/player_control.c` and `game/game_engine.c` functions `match_game_type` and `game_engine_get_distance_rating_for_spawn`.
- The lobby still blocks Start. No synchronized load, gameplay packet exchange, combat, participant scoreboard or rematch is connected. Keep device builds, staging and live checks on hold. No protocol change in this checkpoint.

All 220 host tests passed with both asset directories set, including eight MP-07 checks. Each map replay ran for 240 ticks with a guest death and respawn, exactly two human slots and zero recorded wall crossings. The source reader found 22 eligible starts in Battle Creek and 16 in Blood Gulch. Separate tests exercised independent controls, local seat swaps, duplicate and future ticks, wraparound, simultaneous deaths and blocked starts. These runs used a single host process. Radio, latency and hardware performance remain untested.

To repeat the focused checks, use the existing source files and installed BSPs. Omit the `mp07_` filter to run the full host suite. Pause when the reported SoC average reaches 56°C and recheck before testing.

```sh
export HALO_AUDIT_MAPS="$HOME/Desktop/halo-psp-plan/extracted-rev2/maps"
export HALO_TEST_PACKS="$HOME/.config/ppsspp/PSP/GAME/HALO/packs"
python3 tools/dev.py temp
CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true python3 tools/dev.py test mp07_
python3 tools/dev.py temp
```

## MP-06d · Connected menu and setup-only launch guard

The [shared menu driver](crates/halo-menu/src/lobby/network.rs) owns discovery, host selection, the offer and the connected room. The [PSP backend](crates/halo-psp/src/mp_backend.rs) supplies a catalog, seeds and errors. [PSP main](crates/halo-psp/src/main.rs) attaches an idle driver and calls it after pad input. The historical notes below describe earlier snapshots. Only the headless preview still uses the radio-free setup screen.

- **Host Ad Hoc** checks installed packs, opens a room and shows its code. The initial network capability is two humans in free-for-all with bots off. A host may edit shared maps and scores. Both seats must agree again after a change. Local Practice keeps its own profile and bot options.
- **Join Ad Hoc** shows up to 16 rooms in pages of five. Use Cross on the desired group, then the player and finally the displayed offer. Square rescans without a new card read. If a selected player disappears, choose a player again with a direction. A held Cross cannot accept unseen rules or toggle Ready on admission.
- **Circle** cancels discovery or an outstanding offer. In a room it opens leave confirmation. Network failure releases the link. Start stays locked even with both players ready. No match simulation, map load, bot synchronization or online service is connected.
- Preflight uses 16 KiB of dedicated scratch outside the main stack and one open file at a time. It runs synchronously after the checking screen appears. Measure the duration on a real Memory Stick. Recheck room code, peer-list stride and timestamps, switch-off recovery, repeated socket binding and late callbacks on devices.
- The complete host suite passed 205 tests with `CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true python3 tools/dev.py test`. A separate run with the installed files passed 76 focused checks including [eight menu cases](crates/halo-menu/tests/mp06/menu.rs) against recorded SDK calls. Set `HALO_TEST_PACKS="$HOME/.config/ppsspp/PSP/GAME/HALO/packs"` and run filters `portable_`, `lobby::`, `mp05_`, `mp06_`, `mp06b_`, `mp06c_`, `mp06d_`, `multiplayer_ui`, `phase9_menu_tests` and `difficulty_launch`. Observe the project temperature rule for each run. No PSP binary was built, staged or run.

## Portable core before MP-06d

[Adapter guide](crates/halo-net/README.md) covers the shared model, PSP adapter and future handhelds. The protocol, host, guest, lobby and datagram driver now live in `halo-net`. Menu input and rendering stay in `halo-menu`. Use the shared `Link<T>`, `Discovery` and `Transport` APIs in place of the earlier PSP-specific examples below. Protocol v1 stays compatible. Map digests and per-map problems use typed `Maps<T>`. Use the negotiated manifest for host edits.

All 68 focused host tests passed including three `portable_` cases. The mixed-address test uses a memory link. Native cross-device connectivity and a common simulation digest across different asset cooks remain future work.

## MP-06c · Peer selection and installed map compatibility

The [peer list](crates/halo-psp/src/adhoc/peers.rs) and [pack preflight](crates/halo-psp/src/mp_content.rs) are available to the menu adapter. The live menu is still setup-only. No PSP build, emulator session or hardware changes were made.

- Prepare `mp_content::Catalog` once on explicit network entry before starting WLAN. Borrow aligned, unused staging memory (16 KiB in tests). Keep the catalog until the user exits or explicitly retries. One file is open at a time. Show the file and reason from a failed map. Do not overwrite a resident map, read packs per frame or repeat the scan during a handshake.
- Pass `catalog.manifest()` to both roles. Each map digest covers the ID, filenames, lengths and complete bytes of BSP, shared and prop packs. This conservative check rejects visual changes inside those files too. Audio is excluded. Missing or invalid packs disable only that map. Preserve full loader validation. Network capability starts with human-only FFA. Bump the independent simulation revision for incompatible changes.
- Once connected, refresh `radio.peers()` periodically. Show a nickname with an address suffix and retain the selected endpoint across refreshes. A missing, stale or duplicate MAC cannot be selected. `Link::new` checks again before the first greeting. The selected station still has to complete admission.
- The pinned binding has a 32-bit timestamp. The [PPSSPP peer layout](https://www.ppsspp.org/docs/development/adhoc/adhocctl/) specifies 152 bytes with a 64-bit timestamp at offset 144. We parse that layout directly and reject unexpected lengths. Verify it on the PSP pair, including peer loss, and time the preflight on a Memory Stick.
- All 65 focused host tests passed. Use the MP-03 filters plus `mp05_`, `mp06_`, `mp06b_` and `mp06c_`. Set `HALO_TEST_PACKS="$HOME/.config/ppsspp/PSP/GAME/HALO/packs"` to exercise both installed maps. The eight new cases span [peer selection](crates/halo-menu/tests/mp06/transport.rs) and [content checks](crates/halo-menu/tests/mp06c_content.rs).

## MP-06b · Nonblocking lobby transport

The [PDP adapter](crates/halo-psp/src/adhoc/link.rs) carries MP-05 messages for both roles. Live menu wiring, PSP compilation, emulator testing and radio validation remain pending. The multiplayer launch guard is unchanged.

- When `Radio::poll` first reports `Connected` and the peer selection is known, transfer the radio to `adhoc::link::Link::new`. Give the host a fresh `Peer::Host(Admission)`. Create `Peer::Guest(Guest)` with the selected host endpoint on port 27313 and the current time so the guest timeout starts after discovery.
- Call `link.tick(&mut room, now_ms, confirm)` once per menu frame after input. Only set confirm on a button edge for an offer already shown. Inspect `link.peer()` for offers, admission, refusal, timeout or host rule compatibility. Stop ticking on refusal, timeout or error. Use `link.cancel(&mut room, now_ms)` to leave immediately.
- A frame attempts up to four nonblocking receives. Lobby messages are at most 37 bytes. A full send queue relies on the normal protocol retries. [PPSSPP's PDP notes](https://www.ppsspp.org/docs/development/adhoc/pdp-ptp/) document that a datagram larger than the receive buffer stays queued. Above 1,200 bytes we reopen the PDP socket once and stop reading for that frame. This discards queued traffic. Verify port reuse and recovery on hardware.
- All 57 focused host tests passed. Use the MP-03 filters plus `mp05_`, `mp06_` and `mp06b_`. The eight [transport tests](crates/halo-menu/tests/mp06/transport.rs) run the adapter against simulated PSP calls with a separate protocol peer. They cover both roles, malformed traffic, retries, cancellation, and WLAN loss after both players are ready.

## MP-06a · Native radio lifecycle

The [PSP adapter](crates/halo-psp/src/adhoc.rs) is declared in the game crate. No menu action opens it yet. Offline startup and the multiplayer launch guard are unchanged.

- Open one `Radio::host(code, now_ms)` or `Radio::scan(now_ms)` on explicit user input. The game uses product `HBMP00001`, group `HP` plus six uppercase hex digits and port 27313. Link Check keeps `HBLC00001`, `LINKCHK` and 27312. Display the host code with `group_name(code)`.
- Poll once per menu frame with wrapping monotonic milliseconds. Scans wait for the completion event. Up to 16 records are read and filtered by game group format and normal mode. Show `rooms()` and call `join(index, now_ms)` only for the user's selection. A connected socket still needs the MP-05 handshake. Never fill a player slot from a BSSID or a group name.
- Drop the radio on cancel or exit. Fatal errors release the stack immediately. Scanning and connecting each have a ten-second deadline. The menu can wait indefinitely at a completed room list. Use a fresh instance to rescan. [PPSSPP's ad hoc control notes](https://www.ppsspp.org/docs/development/adhoc/adhocctl/) describe asynchronous shutdown and differences in group selection. Check rapid cancel and retry on actual devices before treating this as verified.
- All 49 focused host tests passed, including eight [radio tests](crates/halo-menu/tests/mp06_radio.rs) that compile the adapter against simulated SDK calls. Use the MP-03 filters below plus `mp05_` and `mp06_`. PSP compilation, real SDK timing, emulator discovery and hardware validation remain pending.

## MP-05 · Independent host and guest lobbies

[Guest state machine](crates/halo-net/src/lobby/protocol/guest.rs) and [host admission](crates/halo-net/src/lobby/protocol/admission.rs) now exchange protocol v1 datagrams through a [deterministic test transport](crates/halo-menu/tests/mp05_link.rs). No socket or PSP build was used. The live menu remains setup-only.

- Give each console its own Lobby and Controller. Create a fresh guest with a new nonzero attempt ID and a selected host endpoint. Poll both peers on idle frames using wrapping monotonic milliseconds. Send any immediate replies returned by receive. Only an accepted State establishes membership.
- Guest confirmation applies to the exact offered rules. A changed offer needs another confirmation. Both sides repeat absolute state at 500 ms intervals when needed. Guest input stays local until the host catches up. Host readiness remains authoritative for launch. Reset readiness on revision changes.
- Five seconds of silence closes the pre-match link. Use separate deadlines during map loading. A dropped Leave releases the seat by timeout. Hosts remember the four most recent departed endpoint and attempt pairs, preventing delayed Hello retries from reserving their old seats. Cancelling before receiving any offer leaves the unknown reservation to expire.
- All 41 focused host tests passed. Run the MP-03 command sequence with the additional filter `mp05_` for eight transport cases. No radio, real peer, emulator or hardware behavior has been verified.

## MP-04 · Pre-match protocol and host admission

The [codec](crates/halo-net/src/lobby/protocol.rs) and [host admission logic](crates/halo-net/src/lobby/protocol/admission.rs) are independent of rendering and sockets. They are not wired to the live game. Keep the existing setup-only launch guard. No PSP build or radio test was performed.

- Protocol v1 uses 24–37 byte little-endian lobby messages. The header carries magic, version, type, payload length, session, join attempt, sender sequence and room revision. Round IDs and simulation ticks belong to the later gameplay protocol.
- Send Hello with a fresh nonzero attempt and manifest. A compatible Offer reserves one endpoint for five seconds. Accept must echo the host session, attempt and last offered revision. Only State means the guest has been admitted. Repeating Hello with the same attempt recovers a lost reply without extending the reservation.
- Keep one Admission per host lobby. Supply a fresh session seed and monotonically advancing milliseconds. Call expire during idle polls. Call check_rules before host edits and disconnect on peer loss. A zero map fingerprint means missing. MP-04 tests supply sample manifests. Real content fingerprints and platform peer identification are still pending.
- Send absolute Ready values. Advance sequence per sender, including retries. Both peers need to filter by endpoint, session, attempt and message order. Both endpoints now perform these checks. Local identity checks are not internet authentication.
- All 33 focused host tests passed, including nine [protocol tests](crates/halo-net/src/lobby/protocol/tests.rs). Use the four MP-03 filters below. The lobby:: filter includes all protocol tests.


## MP-03 · Menu and 480 × 272 lobby

Multiplayer now routes through Local Practice, Host Ad Hoc (setup only), Join Ad Hoc (unavailable) and Back. The local map and bot launcher is unchanged. No radio discovery, peer or network launch exists yet. Keep Join disabled until the transport works.

- [Frontend](crates/halo-menu/src/lobby/frontend.rs) owns the room lifecycle. A fresh host defaults to Battle Creek with zero bots, falls back to Blood Gulch if it is the only installed multiplayer map and rejects uninstalled maps. A guest seat stays open even when the optional bot presets are selected.
- [Layout](crates/halo-menu/src/lobby/view.rs) emits the roster, focused actions, blocked reason, rules and exit confirmation. [PSP menu adapter](crates/halo-psp/src/menu_ui.rs) uses the existing panel, font and highlight functions. The main checkout has moved since the fork. Reconcile the PSP menu changes at integration.
- [Five MP-03 tests](crates/halo-menu/tests/multiplayer_ui.rs) and 19 regression tests passed. Repeat with filters `multiplayer_ui`, `lobby::`, `phase9_menu_tests`, `difficulty_launch` and `HALO_TEST_PACKS="$HOME/.config/ppsspp/PSP/GAME/HALO/packs"` for the installed font metrics. Without this variable the layout test checks the fallback font only.
- Host previews used real draw commands, local UI fonts and selection art against a plain backdrop. PSP compilation, live ring rendering, PPSSPP verification and hardware testing remain deferred. No EBOOT was built or staged.


## MP-02 · Lobby controls

[Controller](crates/halo-menu/src/lobby/input.rs) now owns per-seat focus, rule drafts, input edges and leave confirmation. It uses the same directional repeat and analog thresholds as the offline menu. It has no reference to offline settings. MP-03 connects it to the host setup screen.

- Construct with `Controller::new(seat, entry_sample)` using the actual tick that opened the room. Supply centered axes (128, 128) for a neutral stick. Feed one sample per tick to `update`. The guest controller currently exercises a shared host-side lobby in tests. Future network code must route guest intent to the host.
- Render `page()`, `rows()`, `focused()` and `displayed_rules(&room)`. Use `room.can_start(controller.seat())` for the blocked reason. Keep an empty guest seat visible. Never invent a peer or start a solo match through this path.
- Cross on the room’s Bots row changes the live rule immediately. Edit Rules uses a draft. Back discards it, Apply commits once, and a revision change closes a stale draft. Only the host can start. A Load effect freezes rules for a future loading handshake. It is not permission to begin play.
- Before exposing unimplemented modes, gate map availability, bot support and match launch in the integration layer. Keep the offline menu fully usable.

All 18 focused tests passed, including 7 new [pad tests](crates/halo-menu/src/lobby/input/tests.rs), 5 MP-01 tests and 6 existing menu, controls and checkpoint tests. Repeat the command below with filters `lobby::`, `step_9_` and `mp_pause_menu` individually, checking temperature each time.

## MP-01 · Host lobby rules

[halo-net/src/lobby.rs](crates/halo-net/src/lobby.rs) is a small, allocation-free host state machine exported by [halo-menu](crates/halo-menu/src/lib.rs). MP-03 uses it in the setup menu. Network gameplay remains pending.

- New room defaults to Battle Creek, Slayer, 15 points and Bots Off. Both human seats are required. Optional presets allow one or two FFA bots or a balanced pair in Team Slayer.
- Only the host can commit valid rules and freeze a launch. A changed roster or rule revision clears both confirmations. A departure reopens the guest seat, including during loading.
- Readiness uses explicit values and revisions. The future transport must authenticate seat ownership, reject old sessions and sequence updates within a revision. A revision alone cannot order two different Ready values for the same rules.
- The separate Link Check tool on main proves neither gameplay nor a live connection. The room state currently has no radio or player simulation integration.

All five focused host tests passed. Run the following in this worktree, observing the repository's thermal limit before testing.

```sh
python3 tools/dev.py temp
CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true python3 tools/dev.py test 'lobby::'
python3 tools/dev.py temp
```

## Small next checkpoints

| ID | Deliverable | Stop when |
| --- | --- | --- |
| MP-06 validation | Deferred until device testing is authorized. | Verify the menu, radio handshake, 480×272 layout, cancellation and repeat joins on PPSSPP and two PSPs. Keep match launch blocked. |
| MP-08d | Connect gameplay actions, participant scoring, results and rematch. | Both devices finish a no-bot Battle Creek duel, agree on results and rematch. Profile before unlocking bots or online play. |

## Estimate for a private dedicated server

Five milestones remain while MP-08d is in progress for a first direct-connect 1v1. Each milestone can take multiple small commits. This estimate prioritizes the two-player test ahead of bots, vehicles, matchmaking and public hosting.

1. **Finish MP-08d.** Connect the match loop, gameplay, results and rematch to the ad hoc lobby and the device loader. Verify both directions and safe cancellation.
2. **Verify native ad hoc.** Run Battle Creek on two PSPs, switch hosts, rematch and check frame time and memory. Record emulator tests separately.
3. **Add an IP adapter.** Keep the existing ad hoc adapter. Support direct connection to a configured address over infrastructure Wi-Fi and verify the protocol on a LAN.
4. **Run the simulation on a dedicated server.** Separate the current host role from seat zero. Assign both remote players a seat and an independent input queue, validate their session and map, and send each client its own acknowledgment. Run the shared world without a renderer. Verify that the server decides the result.
5. **Test across two networks.** Use a private room, exercise delay, packet loss and disconnects, and compare scores, corrections and rematches. Keep public discovery, accounts and service operations separate.

## Integration

Wait until Gemini finishes the main-branch edits. Review both histories and both working trees. Reconcile the latest main changes in this multiplayer checkout first, especially menu, HUD and simulation work. Rerun affected tests. Merge the reviewed branch into main from the main checkout only when both sides are ready. Preserve unrelated files and commits.
