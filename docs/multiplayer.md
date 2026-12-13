# PSP multiplayer plan

**Halo CE PSP · 13 December 2026 · Planning document**

Start with native ad hoc play between two PSPs. While the second console is being set up, use the first PSP to check local networking and two PPSSPP instances on the Mac to test a pair of players. Save internet play for after a complete local match works on hardware.

**Can PPSSPP play against my PSP?** Potentially, with compatible custom firmware and the aemu / PRO Online plugin on the PSP. PPSSPP uses IP networking and cannot join the PSP’s native ad hoc radio directly. A mixed session tests the plugin route. Only two physical PSPs can verify the native PSP-to-PSP experience. See the [PPSSPP console guide](https://github.com/hrydgard/ppsspp/wiki/How-to-play-multiplayer-games-with-PPSSPP#multiplayer-with-pspvita-consoles).

**Current state.** The game’s Multiplayer menu runs local matches with bots. Host and Join are still planned. The separate PSP Link Check diagnostic has passed six host tests and compiled for PSP. No live two-device connection or networked match has been verified.

## 01 / Choose a test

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
2. Match port offsets and game versions. Use different emulated MAC addresses, keep background execution enabled and separate the controls. Follow [PPSSPP’s multiple-instance guide](https://github.com/hrydgard/ppsspp/wiki/How-to-play-multiplayer-games-with-PPSSPP#multiplayer-with-multiple-instances-pcmac-only).
3. Run the same diagnostic on both sides and follow the two-way check below. Once the lobby exists, repeat with the game. Try both host roles. Keep external devices out of the localhost session.

### One PSP and PPSSPP

First check the PSP model, firmware and plugin version against the [aemu installation and crossplay guide](https://github.com/Kethen/aemu/blob/main/installation.md). Preserve existing settings. This route requires an infrastructure Wi-Fi network the PSP can join. Use one PPSSPP instance. A compatible plugin redirects the PSP’s ad hoc calls over IP.

- **Private LAN experiment.** Both endpoints must support compatible direct modes. Use the same reachable private server address, matching port offsets and the same network. On the Mac, use its LAN address instead of `localhost`. Leave UPnP disabled. See [PPSSPP network settings](https://www.ppsspp.org/docs/settings/network/).
- **Relay configuration.** The aemu guide describes relay-based crossplay by default. Changing the server address alone does not switch modes. If a compatible direct mode is unavailable, defer this test to the online phase. Record any relay result separately.
- **Memory check.** Link Check uses normal memory. The game requests expanded memory with `MEMSIZE=1`. Check plugin compatibility with that layout and record free memory plus the largest available allocation before and after map load. A small diagnostic can succeed even if the full game runs out of memory.

### Two PSPs when ready

Use matching versions on both consoles. Enable WLAN, choose the same ad hoc channel and disable network redirection plugins for this test. Native play should work without an access point, internet connection or PC. Start close together, then repeat at normal playing distance. Swap which PSP hosts and repeat after a cold start.

**Two-way check.** Start Link Check on both devices within 60 seconds. Both screens should show **TWO WAY** with increasing `rx` and `ack` for a minute. Stop one side. The other should report lost contact in about three seconds. Retry twice. Record `gaps` at 60 seconds. Gaps include out-of-order packets, so they cannot be read as an exact loss rate.

## 02 / First playable match

**Proposed scope.** Battle Creek (`beavercreek`, map 11), two human players, Slayer, zero bots, first to 15. This smaller map keeps the first test focused on movement, respawns, scoring and the connection. Keep offline play available with WLAN off. Treat campaign co-op as a separate project because it also needs shared AI, checkpoints, scripts and cutscenes.

1. **Host.** Select Multiplayer → Ad Hoc → Host. Pick the map and rules. Show a waiting screen with a Cancel option.
2. **Join.** The second PSP selects Join, finds the room and checks the game protocol, map files and settings. Explain any mismatch before loading.
3. **Ready.** Each device loads its local map. Both acknowledge readiness before the host starts a shared countdown. A slow Memory Stick must never leave one player active alone.
4. **Play.** Each participant controls a separate player. Both see the same score, respawns and match clock. Test simultaneous actions and one player briefly losing contact.
5. **Finish.** Both screens show the same winner and score. Rematch with a fresh session or exit to the menu. If the host leaves, return the other player safely to the lobby. Defer host migration.

## 03 / Engineering sequence

| Stage | Work in the port | Evidence needed to move on |
| --- | --- | --- |
| A · Transport | Use PSP [adhocctl](https://github.com/pspdev/pspsdk/blob/master/src/net/pspnet_adhocctl.h) for group membership and [PDP](https://github.com/pspdev/pspsdk/blob/master/src/net/pspnet_adhoc.h) for short datagrams. Bound polling, timeouts and cleanup. | Two-way traffic, cancel, retry, WLAN loss and a ten-minute native session. Repeat under the game’s memory layout. |
| B · Player slots | Separate each player’s inputs and simulation state in `halo-sim`. Keep camera, HUD and menu local. Advance the world once per tick. | Two independent input recordings produce separate movement and consistent scoring. Existing bot matches still work. |
| C · Lobby | Extend `halo-menu` with Local, Host and Join. Keep `MpMatchConfig` as the rule source. Exchange version, map digest, session ID and readiness. | Reject incompatible packs and stale rooms. Both peers can cancel during discovery or loading and host again. |
| D · Match | Integrate the first 1v1 in `halo-psp`. Host owns simulation and results. Clients send input, render local prediction and correct against host snapshots. | Both players can complete a match, swap roles and rematch without a score disagreement or a stalled menu. |
| E · Hardware | Compare native matches with the offline baseline. Test real Memory Sticks, power events and recovery. | Ten minutes of native play per host, three rematches, stable memory and no persistent divergence. |
| F · More modes | Add Team Slayer, then host-controlled bots, then Blood Gulch (map 10) and vehicle state. Profile each change before raising player count. | Teams, scores, occupants and results agree on both screens. Retest the original two-player case after each change. |
| G · Online | Reuse the match protocol over a private relay or a dedicated infrastructure transport. Keep local play independent. | Pass the online checks in section 05 with one player on each of two different networks. |

### Data and timing

- **Host authority.** Use the existing 30 Hz simulation. Send numbered inputs with the two prior samples to cover short losses. Try 10–15 snapshots per second. Include the last processed input so the client can correct its prediction and replay pending input. Smooth remote motion between snapshots.
- **Reliable events.** Acknowledge and deduplicate joins, ready states, respawns, scoring and results. Expire stale movement updates instead of queuing retries. Give every rematch a new session identifier.
- **Packet limits.** Use a versioned byte format with explicit lengths, valid slot ranges and tick limits. Avoid sending raw Rust structures. Start with a 1,200-byte packet ceiling, fixed buffers and bounded work on each frame. Reject malformed or stale traffic before changing game state.
- **Isolation.** Keep the radio inactive during solo play. Release sockets, network modules and temporary buffers on cancellation, timeouts and return to the main menu. A campaign load after an ad hoc session must retain its normal memory budget.

## 04 / Hardware acceptance

These are proposed targets. Record measurements for host and guest separately. A passing emulator test cannot establish PSP timing, RAM use or radio reliability.

| Check | Test conditions | Pass target |
| --- | --- | --- |
| Frame pacing | Repeat the same offline and connected route. Capture median, 95th percentile and worst frame. | Aim for 33.3 ms per frame at 30 fps and under 1 ms of network work per frame. Investigate spikes on either PSP. |
| Memory | Record free RAM and largest free block at the menu, after joining, after loading and after three rematches. | No continuing decline or map-load failures. Record any fixed cost separately. |
| Packet handling | Simulate 0%, 2% and 5% loss, duplicates and reordering. Record round-trip time, jitter and queue depth. | Scores and results converge. No duplicate events, stuck inputs or unbounded queues. |
| Recovery | Cancel while joining, delay a map load, disable WLAN, suspend one PSP and quit the host. | Both players receive a clear status and can start a fresh session without rebooting. |
| Regression | Launch offline Multiplayer and a campaign mission after leaving a match. Repeat with WLAN off. | No network dependency, stale controller ownership, freeze or extra load failure. |

### If a check fails

- **No local readiness.** Record the failing stage and hexadecimal error. Check the WLAN switch and whether a plugin is taking over the network stack.
- **Both ready, no discovery.** Check channel and versions for native play. For emulator or mixed tests, check server address, direct versus relay mode, offsets, unique device identities and access-point isolation.
- **RX ONLY.** One side has received traffic without confirming a reply. Check both counter lines and repeat with the startup order reversed. Do not count this as a successful pair.
- **Probe passes, game fails.** Compare memory before loading, verify the map digest and find the last acknowledged lobby step. Retest on two native PSPs before attributing a failure to game logic.

## 05 / Online after ad hoc

1. **Private trial.** After the two-PSP match passes, use two different networks and an invite-only test room. Evaluate a compatible [aemu postoffice relay](https://github.com/Kethen/aemu_postoffice) first. Measure its memory cost and round-trip time. Keep local discovery available without an internet service.
2. **Fallback.** If plugin support or expanded memory prevents reliable play, evaluate a native infrastructure client that talks to a controlled relay. Keep the same match messages and player slots. Avoid requiring players to expose router ports.
3. **Before wider access.** Require authenticated room access, short-lived session credentials, rate limits and validation of client input. Test expired invites, relay failure, reconnects and host departure. A relay forwards traffic. The host still decides match results.
4. **Acceptance.** Exercise 50, 100 and 200 ms round-trip times with jitter and loss. Measure visible corrections and delayed inputs. Agree on the highest playable latency from recorded matches. Both screens must still agree on results and return safely to the menu after an outage.

## 06 / Test record

Use one row per setup. Keep native, LAN and relay results separate. Record device models, firmware, PPSSPP and plugin versions, game revision and the first error or final counters. Omit network credentials and personal identifiers.

| Setup | Devices and versions | Result at 60 s | Retry | Match or failure notes |
| --- | --- | --- | --- | --- |
| One PSP | | | | |
| Two PPSSPP instances | | | | |
| PSP + PPSSPP over LAN | | | | |
| Native PSP pair, A hosts | | | | |
| Native PSP pair, B hosts | | | | |
| Private relay | | | | |

**First milestone.** A two-player Battle Creek match finishes on two physical PSPs, both screens agree on the final score, and both players can immediately start a rematch.
