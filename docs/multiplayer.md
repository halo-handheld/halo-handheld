# PSP multiplayer plan

**Halo CE PSP · 13 December 2026 · Multiplayer and UI plan**

Start with native ad hoc play between two PSPs. While the second console is being set up, use the first PSP to check local networking and two PPSSPP instances on the Mac to test a pair of players. Save internet play for after a complete local match works on hardware.

**Can PPSSPP play against my PSP?** Potentially, with compatible custom firmware and the aemu / PRO Online plugin on the PSP. PPSSPP uses IP networking and cannot join the PSP’s native ad hoc radio directly. A mixed session tests the plugin route. Only two physical PSPs can verify the native PSP-to-PSP experience. See the [PPSSPP console guide](https://github.com/hrydgard/ppsspp/wiki/How-to-play-multiplayer-games-with-PPSSPP#multiplayer-with-pspvita-consoles).

**Current state.** The game’s Multiplayer menu runs local matches with bots. Host and Join are still planned. The separate PSP Link Check diagnostic has passed six host tests and compiled for PSP. No live two-device connection or networked match has been verified.

## 01 / Lobby and menu design

**The default is a human duel.** Multiplayer → Ad Hoc → Host opens Battle Creek, Slayer, first to 15, **Bots OFF**. A newly hosted room shows the host and one open human seat. No bot setup is required. A guest joins, both players mark Ready, and the host starts. If the guest leaves, that seat returns to Open.

[Try the interactive lobby in the HTML edition](multiplayer.html#preview). Choose Menu to see Host, Join and Local Practice. Reset returns to a paired lobby. The simulated players stay in the browser. No devices are contacted or settings changed.

### Screen flow at 480 × 272

| Screen | What the player sees | Actions and transition |
| --- | --- | --- |
| Multiplayer | Local Practice, Host Ad Hoc, Join Ad Hoc. A short explanation follows the highlighted choice. | Local stays offline. Host opens a room. Join starts a cancellable scan. Hide Online until it works. |
| Find a room | Room code, host if available, signal or status and last refresh. | Select a group to request the full roster and map. Do not claim a map or free slot until the host confirms it. Keep Refresh and Back available. |
| Lobby | Two human seats, map, mode, score limit, Bots, readiness and a reason if Start is unavailable. | Host edits rules. Each person controls their own Ready state. Guest sees read-only rules. Circle asks before leaving a connected room. |
| Rules | Map, Slayer or Team Slayer, score limit, optional bot settings. | D-pad adjusts values. Confirm commits one revision. Back discards the draft. A rule change clears both ready flags. |
| Loading | Separate lines for local map load and peer status. | Show the slow peer by name. Permit cancel and return to lobby. Only start the countdown after both devices acknowledge the same match. |
| Match overlay | Local score, opponent score, target and a small connection warning only when needed. | Hold Select for the roster. Start opens local options while the match keeps running. Confirm before leaving. |
| Results | Winner, final score, two human rows first and separate bot labels. | Rematch keeps agreed settings, resets scores and requires new readiness. Change Rules returns to lobby. Leave releases the slot. |

### Bot policy

| Selection | Roster | Rules |
| --- | --- | --- |
| Slayer · Off | Two people, zero bots | Default 1v1. Hide bot difficulty and count. Clear both bot counts, reject AI slot creation and skip bot respawn work. |
| Slayer · On | Two people plus one or two bots | Show one total rather than two team counters. Start with two. Everyone scores individually. |
| Team Slayer · Off | One human per side | Enforce opposing teams. A missing opponent never counts as a ready team. |
| Team Slayer · On | One human and one bot per side | First supported team preset is balanced 2v2. Show the assignment explicitly. All bots are simulated by the host. |
| Local Practice | One human, bots optional | With bots off, label it Solo Practice. Preserve the offline menu’s larger bot range and stored choices independently. |

**The first network release targets two humans and no bots.** The preview also shows the proposed optional bot modes. Until a build supports them, keep Bots visibly Off with a short reason. Unlock the initial two-bot ceiling only after profiling. The limit is a proposal, not a measured hardware maximum.

- A new ad hoc room always starts with bots off, even after a bot-heavy offline match. A rematch retains the last confirmed rules. Toggling Off again removes every bot slot, queued spawn and bot timer before launch.
- Bot difficulty is shared and host controlled. Keep it separate from campaign difficulty. If difficulty has no measurable effect on multiplayer AI, hide the setting until it does.
- A bot cannot occupy a missing human seat or make the room ready. Two humans are required for every network preset in this phase. Switching modes preserves Off. With bots on, changing to Team Slayer previews one per side before confirmation.
- Show **1v1** only for two humans with bots off. With bots on, show the exact roster, such as **2 players + 2 bots** or **2v2 · 1 bot per side**. Add a small BOT tag to every automated player in the lobby, scoreboard and results.
- If the two devices report different capabilities, offer only the shared options. Explain unsupported rules before loading. Never silently convert a bot match into a duel.

### Screen layout and controls

Use the existing blue menu panels, cyan rules, high-contrast white selection and gold status text. Keep the in-game typefaces already available in the port. The preview uses local browser fonts. All positions below are design targets in PSP pixels.

| Region | Placement | Content |
| --- | --- | --- |
| Header | x 18–462, y 10–40 | AD HOC LOBBY on the left. Room code and current role on the right. |
| Match summary | y 42–74 | Map, mode, target and roster size. Give the map its own line if localized text runs long. |
| Main panel | x 18–462, y 76–188 | Roster on the left and rules on the right. Allow two human rows and up to two bot rows. Mark YOU, HOST, OPEN and READY with text. |
| Status and actions | y 191–244 | One reason the match cannot start. Ready and Start have distinct focus targets. |
| Footer | y 246–265 | Context-sensitive button hints. Never rely on color to indicate a disabled choice. |

**Input contract.** Up and Down move focus. Left and Right change an editable option. Cross confirms. Circle returns or cancels. In a network lobby, Start requests launch only for the host when eligible. R must not trigger a duplicate confirmation. Use button edges for actions and the existing directional repeat for navigation. A held Cross from Join must be released before it can set Ready.

**Focus and feedback.** Keep focus on the nearest valid row when turning bots off. Preserve selection if a room disappears during a refresh. Use one sound per confirmed transition. Do not replay a sound on a repeated packet. Truncate visible names by measured width, preserve the YOU and BOT labels, and disambiguate duplicate names with slot numbers. Keep the status line stable until the blocking condition changes.

## 02 / Choose a test

| What you have | What to try | What a pass establishes |
| --- | --- | --- |
| One PSP | Start with WLAN on. Cancel, retry and repeat with WLAN off. | Network initialization, error handling and clean shutdown on this PSP. |
| One Mac | Run two PPSSPP instances with independent controls. | Discovery, two-way messaging and, later, two-player game logic. |
| A PSP and a Mac | Optionally try one PPSSPP instance and a compatible aemu setup. | Compatibility of this firmware, plugin, network and emulator combination. |
| Two PSPs | Use native ad hoc with the same game version and channel. | Real radio behavior, memory use and frame pacing on both consoles. |

**Recommended order.** Run the first two checks independently. If the second PSP will be ready soon, skip the plugin setup. If it will take longer, the mixed route can provide useful hardware feedback while waiting. A failed plugin experiment should never block native ad hoc development.

### One PSP today

Use the standalone diagnostic for a local check. With WLAN enabled, press X and allow up to 15 seconds for **LOCAL READY**. That means the console joined its group and opened a socket. **No peer** after 60 seconds is expected on a single device. Press O to cancel and X to retry. With WLAN off, expect a clear error and a working retry after enabling it. Use HOME to exit.

The current game can also run an offline baseline. On Battle Creek, record load time, frame pacing and free memory before networking is added. Repeat the same route with networking once available. Keep the same graphics settings, clock configuration and map files.

### Two PPSSPP instances on the Mac

1. Enable Networking/WLAN in both instances. Select `localhost` as the PRO ad hoc server. Enable the built-in server on just one instance. Disable relay and UPnP for the local test.
2. Match port offsets and game versions. Use isolated test profiles with unique emulated MAC addresses, keep both windows running when unfocused and separate the controls. Keep the usual save profile unchanged. Follow [PPSSPP’s multiple-instance guide](https://github.com/hrydgard/ppsspp/wiki/How-to-play-multiplayer-games-with-PPSSPP#multiplayer-with-multiple-instances-pcmac-only).
3. Run the same diagnostic on both sides and follow the two-way check below. Once the lobby exists, repeat with the game. Try both host roles. Keep external devices out of the localhost session.

### Two emulated devices on the same network

A second computer or a phone running PPSSPP can serve as another peer before the second PSP is ready. This isolates LAN issues from same-machine behavior. Use the Mac’s private LAN address on both devices, one built-in server and matching offsets. Disable relay for this test. Verify both devices can reach each other on the same network. See the [PPSSPP LAN instructions](https://github.com/hrydgard/ppsspp/wiki/How-to-play-multiplayer-games-with-PPSSPP#multiplayer-with-multiple-devices-on-lanvpn).

### One PSP and PPSSPP

First check the PSP model, firmware and plugin version against the [aemu installation and crossplay guide](https://github.com/Kethen/aemu/blob/main/installation.md). Preserve existing settings. This route requires an infrastructure Wi-Fi network the PSP can join. Use one PPSSPP instance. A compatible plugin redirects the PSP’s ad hoc calls over IP.

- **Private LAN experiment.** Both endpoints must support compatible direct modes. Use the same reachable private server address, matching port offsets and the same network. On the Mac, use its LAN address instead of `localhost`. Leave UPnP disabled. See [PPSSPP network settings](https://www.ppsspp.org/docs/settings/network/).
- **Relay configuration.** The aemu guide describes relay-based crossplay by default. Changing the server address alone does not switch modes. If a compatible direct mode is unavailable, defer this test to the online phase. Record any relay result separately.
- **Memory check.** Link Check uses normal memory. The game requests expanded memory with `MEMSIZE=1`. Check plugin compatibility with that layout and record free memory plus the largest available allocation before and after map load. A small diagnostic can succeed even if the full game runs out of memory.

### Two PSPs when ready

Use matching versions on both consoles. Enable WLAN, choose the same ad hoc channel and disable network redirection plugins for this test. Native play should work without an access point, internet connection or PC. Start close together, then repeat at normal playing distance. Swap which PSP hosts and repeat after a cold start.

**Two-way check.** Start Link Check on both devices within 60 seconds. Both screens should show **TWO WAY** with increasing `rx` and `ack` for a minute. Stop one side. The other should report lost contact in about three seconds. Retry twice. Record `gaps` at 60 seconds. Gaps include out-of-order packets, so they cannot be read as an exact loss rate.


### How to interpret the results

| Path | Radio or network | Server setting | What remains unproven |
| --- | --- | --- | --- |
| Two native PSPs | Direct PSP radio | None | IP, relay and internet compatibility. |
| Two instances on a Mac | Local emulated traffic | `localhost` on both, one built-in server | Physical WLAN, real memory use and LAN routing. |
| Two PPSSPP devices | Shared LAN | Same reachable private IP and offset | PSP firmware and radio behavior. |
| PSP plus PPSSPP | Infrastructure network with compatible plugin | Matching P2P mode or matching relay support | Native radio discovery and plugin-free performance. |
| Separate networks | Private relay trial | Compatible service on both ends | Wider latency tolerance, capacity and service reliability. |

**Common traps.** The PRO server connects emulator peers. The match host owns game state. Those roles can be on different devices. An emulator port offset such as `10000` must match its partner’s configuration. Setting it to zero cannot make a Mac join native PSP radio. When diagnosing loss, record whether the emulator relay is providing reliable delivery, which can hide packet loss from the game. See [PPSSPP’s network options](https://www.ppsspp.org/docs/settings/network/).

**Probe limits.** Link Check uses product `HBLC00001`, group `LINKCHK` and 20-byte application datagrams. It searches four times per second and exchanges packets ten times per second after selecting a peer. A rising `rx` count measures accepted incoming packets. A rising `ack` count confirms replies to local sends. Neither counter measures round-trip latency, lobby correctness or playability. Run only the intended two copies in a test area.

## 03 / First playable match

**Proposed scope.** Battle Creek (`beavercreek`, map 11), two human players, Slayer, zero bots, first to 15. This smaller map keeps the first test focused on movement, respawns, scoring and the connection. Keep offline play available with WLAN off. Treat campaign co-op as a separate project because it also needs shared AI, checkpoints, scripts and cutscenes.

1. **Host.** Select Multiplayer → Ad Hoc → Host. Pick the map and rules. Show a waiting screen with a Cancel option.
2. **Join.** The second PSP selects Join, finds the room and checks the game protocol, map files and settings. Explain any mismatch before loading.
3. **Ready.** Each device loads its local map. Both acknowledge readiness before the host starts a shared countdown. A slow Memory Stick must never leave one player active alone.
4. **Play.** Each participant controls a separate player. Both see the same score, respawns and round state. Test simultaneous actions and one player briefly losing contact.
5. **Finish.** Both screens show the same winner and score. Rematch with a fresh session or exit to the menu. If the host leaves, return the other player safely to the lobby. Defer host migration.


**Scoring and interruptions.** In Slayer, keep one score per participant. In Team Slayer, show both team totals and each person’s contribution. Let the host resolve simultaneous outcomes in a stable order and record the winning event once. Test a 14–14 finish, delayed final updates and a duplicate result. A disconnect before confirmation ends the round as interrupted. Retain an already confirmed result.

**Why this order.** Battle Creek already has a working local setup path. It isolates two-player movement and score handling before adding the larger map, vehicles or AI. For Blood Gulch, add explicit vehicle ownership, seat reservation, simultaneous entry decisions, dismount and occupant loss checks. Defer campaign co-op until both consoles can agree on mission triggers, cutscene skips, checkpoint ownership and AI progression.

## 04 / Port review and dependencies

The following findings come from local commit `04bb734`, cross-checked against `9cd19a7`. They describe the existing code at that revision, before the proposed networking work. The two maps and offline matches already provide a useful starting point.

| Area | Existing behavior | Required change and proof |
| --- | --- | --- |
| [Match rules](../crates/pack-format/src/campaign.rs) | `MpMatchConfig::DEFAULT` selects Team Slayer, score 25, three bots on one side and four on the other. Both counts already permit zero. | Give network rooms independent defaults. Separate shared rules from local team preference and campaign difficulty. Confirm offline → network → offline leaves offline choices intact. |
| [Menu logic](../crates/halo-menu/src/lib.rs) | MultiplayerSelect goes straight to map selection. MultiplayerSetup has ten rows, starts on Start Match and returns `StartMission` immediately. Cross, Start and R can all confirm. | Add explicit local, host, browse, lobby, loading and results states. Consume one action per button edge. No path from Join should start a mission before both peers agree. |
| [Menu drawing](../crates/halo-psp/src/menu_ui.rs) | The setup screen draws two separate bot counts, including in free-for-all. | Use Bots Off or On as the main choice. Show only relevant options. Check every state at native resolution with long names and a disabled Start. |
| [Main loop](../crates/halo-psp/src/main.rs) | The loop skips simulation while a menu or pending load is active. Launch queues a map ID and later reads the menu configuration. | Poll networking in the lobby and around load transitions. Freeze a copy of agreed rules before queuing. Keep the host running during a local options overlay. Test a slow load and a host opening Start. |
| [World simulation](../crates/halo-sim/src/lib.rs) | `World` has one `player_index`, one control table and local death-camera state. `tick_pad` calls a world step. | Read both players’ inputs before one shared tick. Assign fixed human slots and separate local rendering state. Assert one tick and one score evaluation per input pair. |
| [Respawns](../crates/halo-sim/src/lib.rs) | `step_multiplayer_slayer` handles the local player separately, then applies bot respawn logic to eligible nonlocal actors. Both map setup functions also initialize the local player inside the bot setup path. | Split human initialization from bot spawning. Dispatch respawn by slot owner, even with Bots Off. A guest must respawn as the same human after repeated deaths. Never skip map setup just because bot count is zero. |
| [Scoreboard](../crates/halo-psp/src/hud.rs) | Rows and the Slayer winner use `MP_BOT_NAMES`. The row buffer has 17 entries. Team and individual winners use different identifiers. | Use participant identity for display and a typed player or team result. Two humans plus the full 16 offline bots would require 18 rows. Enforce the tested limit before launch and paginate before expanding. |
| [Memory](../crates/halo-psp/src/memory.rs) | Boot reserves several large blocks with fallback layouts. | Log the selected layout and largest remaining block. A successful network initialization is insufficient if the chosen map no longer fits. |
| [Link diagnostic](../tools/adhoc-probe/src/main.rs) | The independent probe connects to a fixed group and claims the first eligible peer. | Reuse the observed initialization and cleanup behavior. Replace first-peer selection with explicit room selection and admission. Keep game and diagnostic identifiers distinct. |

### Reference behavior to preserve

The local CE reference in `source/networking/network_server_manager.c` separates admission, enough players, team validity, load completion, countdown and a return to pregame. `server_ok_to_countdown` checks machine and participant counts as well as the teams. `network_game_protocol.h` distinguishes full, closed and incompatible sessions. Use those distinctions for player-facing behavior. The proposed PSP packet format is independent. Do not promise compatibility with retail console or PC servers.

**Map audit.** Battle Creek and Blood Gulch currently use hardcoded spawn tables in the simulation. Before calling map behavior accurate, compare those tables against the supplied `beavercreek.map` and `bloodgulch.map` starting locations, facing and team eligibility. First verify distinct human starts with no overlap. Then test occupied starts, respawn safety, simultaneous respawns and a rematch with sides exchanged. Document any remaining discrepancies per map.

## 05 / Engineering sequence

| Stage | Work in the port | Evidence needed to move on |
| --- | --- | --- |
| A · Transport | Use PSP [adhocctl](https://github.com/pspdev/pspsdk/blob/master/src/net/pspnet_adhocctl.h) for group membership and [PDP](https://github.com/pspdev/pspsdk/blob/master/src/net/pspnet_adhoc.h) for short datagrams. Bound polling, timeouts and cleanup. | Two-way traffic, cancel, retry, WLAN loss and a ten-minute native session. Repeat under the game’s memory layout. |
| B · Player slots | Separate each player’s inputs and simulation state in `halo-sim`. Keep camera, HUD and menu local. Advance the world once per tick. | Two independent input recordings produce separate movement and consistent scoring. Existing bot matches still work. |
| C · Lobby | Extend `halo-menu` with Local, Host and Join. Keep `MpMatchConfig` as the rule source. Exchange version, map digest, session ID and readiness. | Reject incompatible packs and stale rooms. Both peers can cancel during discovery or loading and host again. |
| D · Match | Integrate the first 1v1 in `halo-psp`. Host owns simulation and results. Clients send input, render local prediction and correct against host snapshots. | Both players can complete a match, swap roles and rematch without a score disagreement or a stalled menu. |
| E · Hardware | Compare native matches with the offline baseline. Test real Memory Sticks, power events and recovery. | Ten minutes of native play per host, three rematches, stable memory and no persistent divergence. |
| F · More modes | Add Team Slayer, then host-controlled bots, then Blood Gulch (map 10) and vehicle state. Profile each change before raising player count. | Teams, scores, occupants and results agree on both screens. Retest the original two-player case after each change. |
| G · Online | Reuse the match protocol over a private relay or a dedicated infrastructure transport. Keep local play independent. | Pass the online checks in section 09 with one player on each of two different networks. |

**Parallel preparation.** Transport research and local two-player simulation can proceed independently. The lobby can be tested against simulated peers until the PSP pair is available. Merge those changes only when an agreed roster drives exactly one map load and the host advances both player slots in one tick.

**Integration order on main.** Keep menu navigation, rules serialization, platform networking and simulation changes independently reviewable. Reconcile any simultaneous Gemini changes against the current main branch before touching the shared frame loop or HUD. Preserve unrelated campaign work. Validate the existing offline path after each integration point and keep a way to hide network entries without changing offline saves.

## 06 / Session and packet design

**Proposed architecture.** Use a single host for the match. It owns the roster, world, bot decisions, score and final result. The guest sends inputs and receives state. Avoid waiting for both consoles to submit every frame. A single late packet should not stop local controls. Host migration, mid-match admission and public discovery are deferred.

### Discover a room without guessing

1. Entering Host or Join loads the network modules once. Check WLAN before joining. Use a stable game product code on both devices. Give each hosted room a short alphanumeric group name of at most eight characters. Show its short code on the host screen. A room code is a label, not a secret.
2. The host creates the group. The guest scans, waits for scan completion, lists candidates and joins the selected group. A scan reports group information. The lobby must request rules, participant names and availability separately. Follow the [group discovery API](https://www.ppsspp.org/docs/development/adhoc/adhocctl/) and verify behavior on the native pair.
3. Open a nonblocking PDP socket. Send a versioned greeting and random join attempt ID. The host replies directly with its session ID and offered rules. Reserve a temporary seat until the guest accepts. A repeated greeting from the same attempt must not consume a second seat.
4. Bind an admitted endpoint to its assigned slot and session. Reject stale sessions, wrong slots and messages from bystanders. Neither a MAC address nor a local session ID authenticates internet players.
5. On cancel, close the socket, leave the group, remove handlers, terminate the initialized layers and release their modules in reverse order. Handle partial failures at every step. The next Host or Join attempt must work without restarting the game.

Use datagrams for both the first lobby and gameplay so one transport can be measured. [PDP permits loss and reordering](https://www.ppsspp.org/docs/development/adhoc/pdp-ptp/). Keep retransmission limited to important events. Revisit [PSP matching](https://github.com/pspdev/pspsdk/blob/master/src/net/pspnet_adhocmatching.h) for larger groups if custom membership becomes costly. Avoid a second connection type in the first trial.

### Room state and ownership

| Transition | Host requirement | What both devices should show |
| --- | --- | --- |
| Discover → Admit | Available human slot, matching protocol and session attempt | Connecting, then the host and guest names. Full, closed and different version are separate errors. |
| Admit → Configure | Matching map ID, simulation data and supported modes | Same map, roster, bot count, rules revision and score target. Rejected guests see the mismatched item. |
| Configure → Ready | Both humans acknowledge the same roster and rules revision | Each person can toggle only their own Ready state. Changing a match rule, losing a peer or changing sides invalidates both flags. |
| Ready → Load | Two current acknowledgments, valid teams, supported rules and a host confirmation | Lock the rules. Issue a new round ID. Start one map load per device. Delayed Ready packets from an earlier revision have no effect. |
| Load → Countdown | Both report successful loads for this round | Schedule a common start tick after exchanging load status. Begin with a three-second countdown. A missed start acknowledgment cancels the countdown. |
| Countdown → Play | Both peers still present and start confirmed | No movement or scoring before the start tick. A peer failure before play returns to the lobby. |
| Play → Results | Host determines a single outcome | Freeze the result at the winning tick. Confirm the final score on both devices even if the first result packet is lost. |
| Results → Rematch | Both opt in | Keep seats and rules, clear scores and pending events, advance round ID and confirm readiness again. Old events cannot affect the next round. |

### Traffic and recovery

Use a common header with protocol version, message type, payload size, session, round, sequence number and simulation tick. Specify byte order and field widths in the protocol before implementation. Keep room revisions separate from round IDs. Exercise sequence wrap in a host test. Bound all arrays and reject impossible lengths before reading payloads.

| Message | Delivery policy | Failure behavior |
| --- | --- | --- |
| Hello, admit, reject | Repeat within a bounded join window. Match replies to the current attempt. | Show a specific refusal or a timeout. Release half-open seats. |
| Roster, rules, ready | Send the full current revision after changes. Require each peer to acknowledge that revision. | Ignore stale revisions. Never merge the two menus’ independent settings. |
| Load, loaded, countdown | Acknowledge each stage with its round ID. Permit a longer deadline while loading. | If either map fails, leave both players in a recoverable lobby. |
| Input | Sample at 30 Hz. Include the latest sequence plus two prior samples. Record the action edges once. | Ignore duplicate ticks. Hold continuous movement for at most two missing ticks, then return to neutral. Do not repeat button presses. |
| Snapshot | Start at 10–15 Hz. Send the latest complete two-player state, last accepted input, score and tick. | Discard obsolete snapshots. Interpolate remote poses. Correct the local prediction by replaying newer unacknowledged inputs. |
| Respawn, score, result | Host assigns an event ID. Repeat until acknowledged or resynchronized. Include authoritative totals in snapshots. | A repeated event cannot increment a score twice. Use a full refresh after a gap. |
| Heartbeat, leave | Send a heartbeat during otherwise idle periods. Treat timeout and deliberate departure as different states. | Warn before declaring peer loss. Neutralize input and offer a fresh lobby. Never silently create a replacement bot. |

**Initial timing proposals.** Send idle heartbeats every 500 ms. Warn after 1.5 seconds of silence and close a playing session after five seconds without contact. During loading, allow 30 seconds initially and measure the slowest Memory Stick. Keep the networking service running between bounded load steps. If loading blocks the main loop, measure the gap before choosing a dedicated network thread. Do not assume the diagnostic’s three-second deadline will survive a map load.

**Compatibility digest.** Identify network protocol, simulation revision, map, collision and gameplay data, and relevant shared rules separately. Prepare content fingerprints before networking, then read a small manifest at join. Avoid rereading whole map packs during play. Permit purely visual preferences to differ after verifying that they have no effect on simulation. Do not send map files between systems.

## 07 / Hardware acceptance

These are proposed targets. Record measurements for host and guest separately. A passing emulator test cannot establish PSP timing, RAM use or radio reliability.

| Check | Test conditions | Pass target |
| --- | --- | --- |
| Frame pacing | Repeat the same offline and connected route. Capture median, 95th percentile and worst frame. | Aim for 33.3 ms per frame at 30 fps and under 1 ms of network work per frame. Investigate spikes on either PSP. |
| Memory | Record free RAM and largest free block at the menu, after joining, after loading and after three rematches. | No continuing decline or map-load failures. Record any fixed cost separately. |
| Packet handling | Simulate 0%, 2% and 5% loss, duplicates and reordering. Record round-trip time, jitter and queue depth. | Scores and results converge. No duplicate events, stuck inputs or unbounded queues. |
| Recovery | Cancel while joining, delay a map load, disable WLAN, suspend one PSP and quit the host. | Both players receive a clear status and can start a fresh session without rebooting. |
| Regression | Launch offline Multiplayer and a campaign mission after leaving a match. Repeat with WLAN off. | No network dependency, stale controller ownership, freeze or extra load failure. |

### What will fit on a PSP?

The [boot allocator](../crates/halo-psp/src/memory.rs) attempts the following layouts. The totals are reserved blocks, not the complete process footprint. Code, stacks, kernel modules and other runtime allocations still need space. Measure both total free RAM and the largest contiguous free block.

| Allocation attempt | Mission arena | Map slots A + B | Display block | Total |
| --- | --- | --- | --- | --- |
| Preferred | 20 MiB | 7 + 7 MiB | 2 MiB | 36 MiB |
| Reduced | 20 MiB | 6.5 + 6.5 MiB | 1.5 MiB | 34.5 MiB |
| Last fallback | 10 MiB | 6.5 + 1.5 MiB | 1 MiB | 19 MiB |

- **Probe baseline.** The diagnostic requests a 128 KiB network pool, an 8 KiB socket buffer and an 8 KiB control stack, plus other stacks and modules. Those requests are not a measurement of total cost. Its 256-byte receive buffer cannot handle the proposed 1,200-byte game packet ceiling. Size and test both sides before reusing any code.
- **Provisional game buffers.** Try eight inbound and four outbound slots of 1,200 bytes each (14,400 bytes), a 64-entry input history at 16 bytes (1,024 bytes), and four snapshot records at 512 bytes (2,048 bytes). That totals 17,472 bytes excluding metadata, alignment, network pools and reliable-event storage. Reserve a fixed queue for control traffic so snapshots cannot crowd out a result.
- **Bandwidth estimate.** At 64 bytes per input packet × 30 per second, guest traffic is 1,920 bytes/s. A 240-byte snapshot × 15 per second costs 3,600 bytes/s. Together that is about 5.5 kB/s of application traffic for two people before link overhead, retransmissions and events. Measure actual traffic before adding bots or increasing the update rate.
- **Frame budget.** Two display refreshes per frame is the existing pacing target. At a 33.3 ms frame budget, 1 ms is about 3%. Record simulation, network service, rendering and missed refreshes separately. Track both median and tail latency. A stable average can hide a bad hitch when a guest joins.
- **Overload order.** Drop obsolete snapshots first. Reduce snapshot rate from 15 to 10 Hz if necessary. Disable optional bot presets in the next lobby if profiling shows inadequate headroom. Never change the agreed roster in a running match or lower graphics settings silently.

### Measurement procedure

Use the same game revision and map packs for both peers. Record model, firmware, clock settings, plugin state and which machine hosts. Take memory readings before networking, after group join, after map load, during play, after returning to the lobby and after leaving multiplayer. Keep measurements in a fixed buffer and save them between runs.

Use the existing `tools/replays/beavercreek_full.inp` and `tools/replays/bloodgulch_full.inp` as short offline comparisons. They cannot exercise two independent players or network delay. Add paired recordings for idle, crossing paths, simultaneous actions and repeated respawns. Compare authoritative scores, player slots and event IDs at equal host ticks. Local camera angles and interpolated frames can legitimately differ.

### If a check fails

- **No local readiness.** Record the failing stage and hexadecimal error. Check the WLAN switch and whether a plugin is taking over the network stack.
- **Both ready, no discovery.** Check channel and versions for native play. For emulator or mixed tests, check server address, direct versus relay mode, offsets, unique device identities and access-point isolation.
- **RX ONLY.** One side has received traffic without confirming a reply. Check both counter lines and repeat with the startup order reversed. Do not count this as a successful pair.
- **Probe passes, game fails.** Compare memory before loading, verify the map digest and find the last acknowledged lobby step. Retest on two native PSPs before attributing a failure to game logic.

## 08 / Test cases and release gates

Run the cases in order. Record **Pass**, **Fail** or **Blocked** with the exact setup. A test using a diagnostic, two emulators or a browser preview never counts as a completed match on native hardware.

| ID | Reproduction | Acceptance criterion |
| --- | --- | --- |
| UI-01 | Finish an offline match with bots. Host a new network room. | Two human seats, Bots Off, zero AI allocations. Start is disabled until both humans are ready. |
| UI-02 | Mark both ready, enable bots, change mode and switch bots off again. | Each committed change resets both flags. Final roster has exactly two humans. Hidden counters are zero. |
| UI-03 | Hold Cross while joining. Press R repeatedly as a guest. | No automatic Ready, early start or unapproved rule changes. Focus stays visible. |
| UI-04 | Use identical long names and try the longest available translation. | Both players remain distinguishable at 480 × 272. No clipped button hints, score text or hidden Ready indicator. |
| NET-01 | Start with WLAN off. Enable it and retry. Cancel during scanning, joining and waiting. | No reboot or stuck dialog. A new search or room works immediately. |
| NET-02 | Attempt a third join, then use a mismatched protocol or map. | A precise refusal appears. Existing participants keep their slots. No map load begins. |
| NET-03 | Delay one load and duplicate the start message. Then simulate a failed load. | One launch per peer, no solo countdown and a safe exit for both on failure. |
| NET-04 | Drop, reorder and duplicate inputs, ready events and the final score. | No stuck movement, duplicate scores, stale start or result mismatch. |
| DUEL-01 | Complete a full match with Bots Off. Exchange host roles and replay. | Exactly two human score rows throughout. Guest respawns remain human. Both see the same winner and totals. |
| DUEL-02 | Open the host’s options overlay for 15 seconds during play. | The guest can still move and receive updates. The host’s held movement clears. Neither device disconnects. |
| DUEL-03 | Finish three rematches, alternating winning side. | Scores and timers reset, the roster is preserved and the match can be left cleanly. |
| BOT-01 | Run one and two FFA bots, then balanced teams. Return to a duel. | The host alone advances bots. Individual and team scores stay distinct. Returning to a duel leaves no AI names or timers. |
| LOSS-01 | Turn off the guest’s radio or suspend during the countdown and during play. | No automatic bot replacement, fabricated final score or hung peer. A fresh room is available. |
| LOSS-02 | Exit the host while the guest is in results. Retry with opposite roles. | The confirmed result remains readable. The guest can leave and host a fresh session. |
| REG-01 | End the session, play offline with WLAN off and load a campaign mission. | No stale room, memory regression or changed campaign difficulty. Track existing mission failures separately. |

### Release gates

1. **Desktop logic.** Validate menus, state transitions, message bounds, duplicate handling, timeout behavior and two player slots with deterministic inputs. Test both host and guest settings.
2. **Emulator pair.** Complete the same round from both roles with no bots. Verify correct names and results. Capture a failure and a successful retry.
3. **Native pair.** Repeat the duel with two physical PSPs. Spend ten minutes per host, run three rematches, verify memory recovery and repeat with WLAN interruption. A failed optional mixed test does not invalidate native results.
4. **Optional modes.** Require a separate performance recording for each bot preset, Team Slayer, Blood Gulch and vehicles. Keep unsupported choices unavailable.
5. **Online trial.** Start only after the native pair gate. Repeat join, score, loss and recovery tests across separate networks. Keep the native results as the comparison.

## 09 / Online after ad hoc

1. **Private trial.** After the two-PSP match passes, use two different networks and an invite-only test room. Evaluate a compatible [aemu postoffice relay](https://github.com/Kethen/aemu_postoffice) first. Measure its memory cost and round-trip time. Keep local discovery available without an internet service.
2. **Fallback.** If plugin support or expanded memory prevents reliable play, evaluate a native infrastructure client that talks to a controlled relay. Keep the same match messages and player slots. Avoid requiring players to expose router ports.
3. **Before wider access.** Require authenticated room access, short-lived session credentials, rate limits and validation of client input. Test expired invites, relay failure, reconnects and host departure. A relay forwards traffic. The host still decides match results.
4. **Acceptance.** Exercise 50, 100 and 200 ms round-trip times with jitter and loss. Measure visible corrections and delayed inputs. Agree on the highest playable latency from recorded matches. Both screens must still agree on results and return safely to the menu after an outage.


### Decide whether the relay is enough

[Aemu postoffice’s design](https://github.com/Kethen/aemu_postoffice/blob/main/design.md) forwards traffic between compatible clients. Room access, invitation expiry, identity checks and moderation would be separate responsibilities. Do not assume that choosing a public server creates a private room. Use only consenting test peers in the initial trial.

If the plugin conflicts with expanded memory, the alternative is a separate infrastructure mode using [PSP access-point control](https://github.com/pspdev/pspsdk/blob/master/src/net/pspnet_apctl.h) and ordinary IP networking. That could eventually enable a PSP and PPSSPP on one network without an ad hoc redirection plugin. It needs its own implementation and tests. It is not available by changing today’s emulator settings.

**Go or stop decision.** Compare the native duel with the private relay using the same map, rules and players. Record join success, median and 95th-percentile round-trip time, correction frequency, score drift, memory use, disconnections and time to return to the menu. If the relay repeatedly misses the memory or responsiveness target, retain working local play and evaluate the infrastructure route separately.

## 10 / Test record

Use one row per setup. Keep native, LAN and relay results separate. Record device models, firmware, PPSSPP and plugin versions, game revision and the first error or final counters. Omit network credentials and personal identifiers.

| Setup | Devices and versions | Result at 60 s | Retry | Match or failure notes |
| --- | --- | --- | --- | --- |
| One PSP | | | | |
| Two PPSSPP instances | | | | |
| Two PPSSPP devices | | | | |
| PSP + PPSSPP over LAN | | | | |
| Native PSP pair, A hosts | | | | |
| Native PSP pair, B hosts | | | | |
| Private relay | | | | |

### Per-run notes

| Field | Record |
| --- | --- |
| Run identity | Test case, date, host and guest models, firmware, plugin versions and game revision |
| Content | Map ID and digest, rules revision, bot selection, role, score limit and final scores |
| Transport | Native, localhost, LAN or relay, relevant settings, discovery and loading time |
| Performance | Median and p95 frame time, longest frame, free RAM and largest block before and after |
| Reliability | Last confirmed state, counter readings, gaps, timeouts, exact error and recovery steps |
| Verdict | Passed, failed or blocked, reproduction frequency and links to captures if available |

**First milestone.** A two-player Battle Creek match finishes on two physical PSPs, both screens agree on the final score, and both players can immediately start a rematch.

---

## 11 / Dedicated online server, direct-IP UI & 3v3 roadmap

Now that native Infrastructure Wi-Fi UDP (`halo-relay` + `sceNetApctl`/`sceNetInet` in full 64 MB RAM mode without `atpro.prx`) is working on real PSP hardware, the full plan for:
- Separating offline **Ad Hoc** from a new **`ONLINE SERVER`** menu with an in-game **Direct IPv4/Port entry UI & saved server list (`SERVERS.TXT`)**,
- Testing two PSPs on a home LAN against a laptop-hosted server first,
- Scaling to an authoritative **3v3 (6-player) headless Rust server (`halo-server`)** with compact `HPGM v2` snapshots, Team Slayer, Hang 'Em High, real nicknames, and Blood Gulch vehicles, and
- [Public internet play and 24/7 hosting](public-server-hosting-plan.md) with a $5/month pilot

lives in **[docs/dedicated-online-plan.md](dedicated-online-plan.md)**.

Before distributing the first public multiplayer build, complete [Phase 3B directory domain and DNS](multiplayer-next.md#phase-3b-directory-domain-and-dns). Verify that a PSP can find and join a game after the directory changes IP without updating the EBOOT or editing `master.txt`.
