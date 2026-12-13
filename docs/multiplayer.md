# PSP multiplayer plan and link test

The current Multiplayer menu runs local matches with bots. Two copies of the game cannot join each other yet. **PSP Link Check** is a standalone diagnostic. It uses the PSP ad hoc APIs and does not load the game, replace its files, or modify firmware. Test it on a private network with just two participants. Discovery is open to other nearby copies of the probe.

## What to try first

| Available devices | Test | What a pass proves |
| --- | --- | --- |
| One PSP with homebrew support | Start the probe with WLAN on | The console initialized the ad hoc stack, joined a group and opened a socket |
| One Mac, two PPSSPP instances | Run the same probe twice with localhost networking | Two emulator peers can discover each other and exchange data |
| One PSP and one PPSSPP | Optional aemu plugin on compatible custom firmware, through a shared network | That specific plugin, firmware and emulator combination can exchange data |
| Two homebrew-capable PSPs | Native ad hoc, no access point or network plugin | The target radio path works on both systems |

My recommendation is to run the first two tests now, then use both PSPs as the acceptance test. If the second PSP will take a while, try the mixed setup only if you're comfortable managing custom firmware plugins. A successful diagnostic on any of these paths does not establish that the full game fits in RAM or runs at speed with networking enabled.

### Run on one or two PSPs

1. Extract the archive. Copy **only** the included `PSP/GAME/LINKCHECK` folder to `PSP/GAME/` on the Memory Stick. The final file should be `ms0:/PSP/GAME/LINKCHECK/EBOOT.PBP`. Keep `HALO` separate.
2. Enable WLAN. For native testing, use the same ad hoc channel on both PSPs and disable network redirection plugins. Launch **PSP Link Check** from Game → Memory Stick.
3. Press **X**. Wait up to 15 seconds for **LOCAL READY**. On a single PSP, **No peer** after 60 seconds is expected. Press **O** to stop early. Press **X** to retry. Use **HOME** to quit.
4. With a second device, launch the same build and press **X** on both within 60 seconds. Look for **TWO WAY** on **both** screens with increasing `rx` and `ack` for one minute. Stop one side. The other should time out in about three seconds. Retry twice, including with the other device starting first.
5. Record each model, firmware, emulator or plugin version, network type, the first failed stage and exact hex error, or both final counter lines. A phone photo is enough. No MAC addresses or network credentials are needed.

`rx` counts new valid packets. `ack` counts distinct replies acknowledging local packets. `gaps` counts skipped sequence numbers, including out-of-order arrivals. It is not a precise loss percentage. **RX ONLY** means no return path has been confirmed. If the link drops, restart the check on both sides. If joining fails, first check WLAN, channel or server, and that the two builds match. The probe sends small discovery broadcasts four times per second, then unicast packets ten times per second. It never selects an internet server itself. Redirecting plugins and emulator settings can change where packets go.

### Two PPSSPP instances on one Mac

Follow the [PPSSPP multiple-instance instructions](https://github.com/hrydgard/ppsspp/wiki/How-to-play-multiplayer-games-with-PPSSPP#multiplayer-with-multiple-instances-pcmac-only). Enable Networking/WLAN, select `localhost` as the PRO ad hoc server, disable UPnP and relay for this test, and use the same port offset in both instances. Enable the built-in PRO server on one instance only. Use distinct emulated MAC addresses, leave both instances running when unfocused and keep controls independent. Open the probe EBOOT in each instance and run step 4 above. PPSSPP does not support adding a physical peer to this same-machine configuration.

### One PSP plus PPSSPP

PPSSPP emulates ad hoc over IP. The computer's normal Wi-Fi connection cannot directly join a native PSP ad hoc session. [PPSSPP networking settings](https://www.ppsspp.org/docs/settings/network/) and [aemu's firmware-specific installation and crossplay instructions](https://github.com/Kethen/aemu/blob/main/installation.md) describe the available bridge.

- Use **one** PPSSPP process, a supported PSP with compatible CFW and aemu, and a PSP-compatible access point. Preserve existing plugin configuration first. No plugin, server or firmware changes are included in this package.
- For a private LAN experiment, both ends must use compatible direct/P2P modes. Configure the same reachable private server address on both ends, such as the Mac's LAN IP with its built-in PRO server. Match port offsets and disable UPnP and relay on the emulator. Do not use `localhost`. Check the plugin's mode first. Current aemu instructions default to a relay, and changing the server address alone does not switch modes. If the build only supports relay, defer that test to the online phase.
- With relay enabled later, use matching relay support on both ends per the [crossplay instructions](https://github.com/Kethen/aemu/blob/main/installation.md#crossplaying-with-ppsspp). Record it as a relay test. It does not exercise native peer-to-peer radio.
- Link Check uses normal memory. The game requests expanded memory with `MEMSIZE=1`. aemu has firmware-specific high-memory and cache settings. Measure free memory and the largest available block before loading a map. If the plugin and the game conflict, keep native ad hoc as the primary path. A separate infrastructure LAN transport is a possible fallback for emulator crossplay.

## Implementation order

Each stage has a pass condition. Keep the offline mode available throughout. The first target is a two-player versus match. Campaign co-op requires separate work on shared mission scripts, checkpoints, triggers and AI.

1. **Prove transport.** Build with `python3 tools/dev.py probe`. Output is `tools/adhoc-probe/target/mipsel-sony-psp/release/EBOOT.PBP`. The isolated build runs host protocol tests first. Use [adhocctl](https://github.com/pspdev/pspsdk/blob/master/src/net/pspnet_adhocctl.h) for group membership and [PDP](https://github.com/pspdev/pspsdk/blob/master/src/net/pspnet_adhoc.h) for bounded, nonblocking traffic. Verify retries, cancellation, lost replies, WLAN off and a 10-minute two-PSP session. Repeat with the game's memory layout before integrating.
2. **Separate local and remote players.** In `halo-sim`, split the single local input and camera from authoritative player state. Give each participant a stable slot. Apply one input per slot per world tick. Never step the world twice. Run two scripted input streams in a host test. Verify independent movement, respawns, scoring and a consistent result. Preserve existing bot tests.
3. **Add a lobby.** Keep Local, Host Ad Hoc and Join Ad Hoc separate in `halo-menu`. Send a protocol version, session nonce, map identifier, pack digest, mode, score limit and two ready flags. Show a clear mismatch before loading. Make host/join cancellable. Wait for both map loads before a synchronized start. Use fresh session IDs on rematch. No host migration initially.
4. **Play Battle Creek 1v1.** Start with Slayer on `beavercreek` (ID 11), zero bots, first to 15. Host owns world and score. Start at the existing 30 Hz simulation rate, send sequenced input with two previous samples, and send compact state snapshots at 10–15 Hz. Predict local movement and interpolate remote poses. Reconcile against the last accepted input. Acknowledge and deduplicate lobby, spawn, score and results events. Use a versioned byte format with explicit lengths, bounded fields and fixed buffers. Never serialize raw Rust memory. Reject stale sessions, invalid slots, lengths and implausible ticks.
5. **Measure before scaling.** Compare offline and linked frame-time percentiles, worst tick, free memory, largest free block, queue depth, traffic and dropped frames on each PSP. Initial targets are a 33.3 ms frame budget, under 1 ms of network work per frame and no allocation growth over three rematches. Keep packets under 1,200 bytes and cap work per frame. Test 0/2/5% simulated loss, duplicates, reordering, delayed joins, suspend, host exit and WLAN loss. Pass when both screens agree on results, both can leave and rejoin, and ten minutes of play show no persistent drift or stalls. Record actual numbers before expanding scope.
6. **Expand local play.** Add Team Slayer, host-controlled bots, then Blood Gulch (ID 10) and synchronized vehicles. Increase peer count only after profiling the two-player case. Verify matching occupants, objective state, scores, reconnect behavior and clean returns to the menu on hardware.
7. **Go online last.** Keep the same session and gameplay protocol behind a transport interface. First measure a private relay path with compatible PPSSPP/aemu clients. If plugin memory or support rules it out, prototype an infrastructure client with an authenticated relay. Add private rooms, session expiry, rate limits, host validation and explicit disconnects before exposing a service. Exercise 50/100/200 ms delays and loss, then tune interpolation and reconciliation against captures from native ad hoc. Keep internet discovery opt-in and independent of local play.

## Evidence to collect

| Run | Devices and versions | Local ready | Both counters advancing | Gaps at 60 s | Stop and retry | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Local | | | n/a | n/a | | |
| Two emulators | | | | | | |
| Optional mixed LAN | | | | | | |
| Native PSP pair | | | | | | |

Only host tests and a PSP cross-build have been completed for Link Check. Leave rows blank until the corresponding pair has actually been tested.
