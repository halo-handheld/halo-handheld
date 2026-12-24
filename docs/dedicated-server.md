# Dedicated Slayer on a local network

The Mac runs **SLAYER01** for two to six players. The server controls movement, weapons, pickups, damage, respawns and scoring. By default it runs free-for-all Slayer for up to six people. Run the standalone server with `--max-players 2` for a two-player limit or `--mode team --max-players 6` for Team Slayer. Bots can replace departing players only when the host enables `--bot-backfill`.

## Try two PPSSPP windows on the Mac

Run these commands in the main checkout. Run `pair prepare` on first use or after changing the maps. It uses this Mac's configured PPSSPP app, PSP build tools, installed UI and map packs, and original map files. It puts the two private game copies under `target/ppsspp-pair`. Use `pair build` after game code changes when the packs are already prepared.

```sh
python3 tools/dev.py pair prepare
python3 tools/dev.py pair dedicated
```

1. In each window, open **Multiplayer → Dedicated Server**. The launcher fills in the loopback address and port.
2. Press **X** for **Save and Find Match**, then **X** on **SLAYER01**. Choose **Ready** in both windows. Once everyone is ready, the lobby counts down for five seconds by default. Both clients then load the map before the in-game countdown.
3. Click a window to control that player. The supplied Mac keyboard mapping uses **S** for X, **D** for Circle, **C** for Down, **Space** for Up and **P** for Start. **Player Profile** changes the callsign and armor color.
4. Use **Start → Quit** on one device to test leaving. Reconnect from the address screen. Close both windows to stop the launcher and its server.

## Server browser

Discovery is enabled by default. Open **Multiplayer → Dedicated Server** and press **Triangle**. The game starts scanning only while this page is open. Without a directory address it looks for LAN servers on UDP 27400 and checks the last saved address and up to six favorites. Direct IP and Ad Hoc still work independently.

| Button | Action |
| --- | --- |
| Up / Down | Select a server. The footer shows its IP and port. |
| X | Open the selected server. Confirm **SLAYER01** to enter the lobby. This saves the selected address in `server.txt`. |
| Triangle | Cycle through all servers, favorites and regions in the list. |
| R | Add or remove a favorite in `favorites.txt`. |
| Square | Start a fresh search. The list also refreshes every six seconds. |
| Select or Circle | Return to Direct IP and Wi-Fi settings. |

Each server reports its own status. A missing reply, full or locked match, missing map, newer required version or incompatible simulation blocks selection. Pings include the time until the next PSP polling frame and are approximate. The usual lobby checks still verify the actual game content.

### Run a directory

Build the two host programs from the repository root. Use the private map packs from `pair prepare`, or pass `--packs PATH` to the game server. In one terminal run

```sh
python3 tools/dev.py server --build-only
./target/release/halo-directory --bind 127.0.0.1:27450
```

In a second terminal run

```sh
./target/release/halo-server --bind 127.0.0.1:27401 \
  --master 127.0.0.1:27450 --name "EAST COAST" --region us-east \
  --map beavercreek
```

For a client on the same computer, put `127.0.0.1:27450` on one line in `PSP/GAME/HALO/master.txt` on its Memory Stick and restart the game. For a physical PSP on Wi-Fi, substitute the host computer's LAN IPv4 address for **all** instances of `127.0.0.1`, including both binds, the server's `--master` argument and the PSP file. Both UDP ports must be reachable from the PSP. When both processes run on one machine, registering over loopback advertises loopback to everyone.

No public directory is preconfigured. The server accepts a hostname or IPv4 address for `--master`. The PSP currently reads a numeric IPv4 address and port. The directory lists the observed source IP and port after a challenge, with up to 16 live entries. It checks reachability from the directory, which can differ from reachability on a player's network. Each server refreshes every 15 seconds and expires after 45 seconds without verification. Use a distinct UDP port per server. Supported regions are `lan`, `us-east`, `us-west`, `us-cent`, `eu-west`, `eu-east`, `ap-east` and `sa-east`. Names accept 1–16 printable ASCII characters.

### Turn discovery off

- **One build switch for all targets**. Set `HALO_DISCOVERY=0` when building both programs and the game. The resulting PSP build hides the shortcut and skips directory, broadcast and favorite probes. The game server skips public `--master` registration but still answers direct LAN and favorite `Ping` probes, so IP-based discovery keeps working. The directory exits before binding a socket.
- **Existing PSP or PPSSPP build**. Put `off` in `PSP/GAME/HALO/discovery.txt` and restart. Remove the file to restore defaults. The optional value `unicast` suppresses only broadcasts.
- **Existing host binaries**. Launch with `--no-discovery` or set `HALO_DISCOVERY=0` in the host process environment. Restart any running processes to change the setting. This skips public directory registration only: LAN and favorite `Ping` probes are still answered and direct-IP games stay available. A PSP setting cannot change a remote server.

```sh
export HALO_DISCOVERY=0
python3 tools/dev.py server --build-only
python3 tools/dev.py pair build
unset HALO_DISCOVERY
```

To re-enable a build with discovery compiled out, repeat the two build commands with the variable unset. The private PSP build is in `target/ppsspp-pair/host/PSP/GAME/HALO/EBOOT.PBP`.

### Repeat the browser check

After `pair prepare`, use a default-enabled build.

```sh
python3 tools/dev.py pair build
python3 tools/dev.py pair directory-check
```

This uses a separate PPSSPP Memory Stick under `target/ppsspp-pair/directory`, temporary loopback ports, one directory, three advertised game servers and one direct-only server. It exercises favorites, filters, an incompatible listing, refresh, selection and an off-switch restart with a direct connection. The screenshots and service log stay in that test directory. Physical Wi-Fi broadcast discovery and public hosting need separate tests.

## Invite someone on the same Wi-Fi

For one PPSSPP player and another device, run the following command. The launcher prints the Mac's address and opens one client. Keep the Mac client open while hosting this way.

```sh
python3 tools/dev.py pair server-lan --map bloodgulch
```

On the other device, use a matching game build and matching map packs. For this checkout the prepared game directory is `target/ppsspp-pair/guest/PSP/GAME/HALO`. Preserve the console's existing game and saves. Use normal PSP Infrastructure Wi-Fi with a saved network profile. The dedicated mode doesn't require a relay configuration or PRO Online plugin.

In **Dedicated Server**, **Save and Find Match** is selected by default. Press **X** to reuse a saved endpoint. To change it, follow these steps.

1. Press **Down** to select **Server IP**, then **X** to open the PSP keyboard. Enter the printed IPv4 address including the dots. On a different device, 127.0.0.1 points back to that device.
2. Follow the keyboard’s **Finish** prompt. Select **Port** and press **X** to edit it if needed. The default is `27400`. Valid ports run from 1 through 65535.
3. Leave **Wi-Fi Profile** on **Auto** or use **Left/Right** to select a saved slot from 1 through 10.
4. Press **Start** from any row or **X** on **Save and Find Match** to remember the endpoint in `server.txt` and search.

For a new callsign, open **Multiplayer → Player Profile → Player Name** and press **X**. The keyboard starts with the current name. Use up to 12 letters, digits, spaces, hyphens or underscores. Names are saved in uppercase. Invalid entries leave the previous value intact. In PPSSPP, **Circle** deletes a character and **Start** finishes editing. Follow the prompts on your device.

The launcher supports `--ip` to choose a particular Mac interface and `--port` to change the UDP port. For two external clients, run just the server with the Mac's current Wi-Fi address. This example assumes an interface named en0.

```sh
python3 tools/dev.py server --bind "$(ipconfig getifaddr en0):27400" --map beavercreek --limit 15
```

- Choose `beavercreek`, `bloodgulch` or `hangemhigh` and a limit of 15, 25 or 50. The standalone binary is `target/release/halo-server`. Its default bind address is loopback. Use `--packs` with the directory containing the map folders if launching elsewhere.
- A full arena shows **No Open Slots**. Rescan with Square after a seat opens. If a map differs, rebuild both clients and the server from the same packs. For connection timeouts check the LAN address, shared Wi-Fi, profile, UDP port and whether the network isolates clients.
- Keep this prototype on a trusted LAN. It has no player authentication, encryption or public matchmaking service. Public hosting requires additional configuration. See the [deployment guide](../deploy/ansible/README.md).

### If the PSP cannot find SLAYER01

The browser shows the target IP and port. A reused Wi-Fi connection gets **one automatic reconnect** if discovery times out after ten seconds or the route fails after short retries. It reconnects to the same saved profile and searches again. Press **Circle** to cancel. A refused port, an initial connection without a saved link, or a disconnect during a match does not trigger this reconnect.

After discovery, a server that stops answering room-list requests for ten seconds is removed. An empty reply keeps the browser open and shows **No Open Slots**. Press **Square** to refresh or wait for the next automatic update.

1. Check that **Server IP** matches the Mac’s current LAN address. If the PSP has several saved Wi-Fi connections, choose the slot for the same network as the Mac. Changing to another explicit slot reconnects Wi-Fi.
2. After a failed attempt, exit the game and check `PSP/GAME/HALO/mp_trace.txt` on the Memory Stick before trying again. The next connection replaces the log. Look for the target address, `local_ip`, profile number and any `send_errno` or `receive_errno` entry.
3. Compare with the server’s `target/ppsspp-pair/server.log`. A room list request from the PSP's IP proves that a request reached the server. The server limits repeated log lines. Only `inet room list ok` on the PSP confirms that a reply made it back.
4. If the lobby appears but the map is rejected, compare `bsp0.hpak`, `shared.hpak` and `props.hpak` for that map on the PSP and both private PPSSPP copies. The server uses the private host packs. A map mismatch cannot explain an error before discovery.

## Repeatable checks

```sh
python3 tools/dev.py pair server-check --map beavercreek --port 27409
```

This local test uses the Python websocket-client package. It drives two private PPSSPP instances, starts a match, fires both weapons, opens the scoreboard, leaves, rejoins and starts another round. The server log must show both players firing in the first match, one quit, two rounds reaching tick 90 and no cancellation. As a regression check, each seat must supply input on at least 75% of simulation ticks in each round. Inspect `target/ppsspp-pair/server.log` and the `server_*.png` captures under each profile. The launcher restores the previous private server addresses at exit.

### Check discovery recovery

After preparing the private copies, use an unused local port.

```sh
python3 tools/dev.py pair build
python3 tools/dev.py pair recovery-check --port 27418
```

This starts a single PPSSPP client on a separate test Memory Stick. It withholds room lists during a rescan, waits for the client to reconnect, restores replies and then withholds them again. Check the screenshots in `target/ppsspp-pair/recovery/` and the log in `PSP/GAME/HALO/mp_trace.txt` beneath that folder. This exercises the emulator’s network stack. A real PSP still needs a test on the affected Wi-Fi.

### Check the PSP keyboard

After `python3 tools/dev.py pair prepare`, run `python3 tools/dev.py pair keyboard-check`. Run `python3 tools/dev.py pair build` first if the game code has changed. The check opens all three keyboards in PPSSPP and reads back the edited callsign, IPv4 address and port from the saved files. It resets only its own test profile and server address under `target/ppsspp-pair/keyboard`. Screenshots are in the same directory.

### Simulate two different internet connections on one Mac

Use the following commands after preparing the private game copies. Rebuild both clients before testing a timing change. The check rebuilds only the server.

```sh
python3 tools/dev.py pair build
python3 tools/dev.py pair server-check --port 27417 --rtt-ms 50 200 --loss-pct 2
```

For manual play replace `server-check` with `dedicated`. The first window gets 50 ms of added round-trip delay and the second gets 200 ms. Each local UDP forwarder applies half the delay each way and independently drops packets in each direction at the requested percentage. This includes discovery, loading, countdown and quitting. The loss generator uses fixed seeds, though real scheduling affects which packets drop. The default path bypasses both forwarders. No router or system network settings change.

Each `inputs=[a, b]` log entry counts ticks where the server applied a received sample for each seat since the start of the round. Recovered samples count once. Held movement and automatic idle ticks do not count. Divide by the tick number to measure coverage. This includes initial buffering and emulator stalls, so it cannot directly measure packet loss or missed shots. The 75% check is a smoke test for severe stalls. Release criteria need separate hardware measurements.

### Change delay during a match

```sh
python3 tools/dev.py pair server-check --port 27418 --rtt-ms 50 50 --play-rtt-ms 50 200 --loss-pct 2
```

Both clients start with 50 ms of added round-trip delay. At the first snapshot from tick 60 onward, the second connection jumps to 200 ms. The new settings stay in effect through the rematch. The check gives the clients one second to recover and then requires at least 68 applied inputs per seat over the next 90 ticks, in addition to the usual round checks.

- **Local controls** use the countdown measurement to schedule inputs two to eight ticks ahead. If acknowledgments stall, the client increases its lead by three ticks at a time, capped at eight. It waits at least ten ticks between adjustments. The next countdown measures again. Prediction replays movement on a copy of the player. Missing controls keep continuous axes for up to two ticks and never repeat a jump or shot.
- **Remote motion** uses the latest position and two earlier samples. At 30 Hz the normal delay is about 67 ms, with room for up to 100 ms during a burst. The view stops at the last known position. Large jumps, deaths and respawns reset smoothing.
- **Shot registration** uses a separate countdown estimate per shooter. The server adds two presentation ticks to its median measured round trip, with a maximum of four ticks (133 ms). The `Dedicated rewind ticks` log shows both values. This estimate stays fixed for the round. It cannot fully compensate for a 200 ms connection. No packet can request a specific historical position.
- Instant weapon rays and sniper bullet segments can test an earlier target position and crouch state. Sniper rounds still have travel time. Cover, ammunition, damage and scoring use the live simulation. Teleports and new lives discard old targets. Rockets, needles, grenades and melee use live positions. The scripted finish test sees live targets and bypasses rewind during its first round.

The emulator check verifies input delivery, firing and reconnection. The separate `python3 tools/dev.py test dedicated_` tests include moving targets with and without cover, both shooting directions, packet bursts, prediction and timing recovery. Neither check measures how aiming feels on a physical PSP.

### Measure shots against a moving player

After `pair prepare`, run one Battle Creek check at a time. The second command also drops six consecutive input packets from the runner.

```sh
python3 tools/dev.py pair crossing-check --port 27420 --rtt-ms 50 100 --loss-pct 2
python3 tools/dev.py pair crossing-check --port 27421 --rtt-ms 50 100 --loss-pct 2 --runner-burst
```

The launcher builds a diagnostic game in `target/ppsspp-pair/build` and copies it to each private profile under `PSP/GAME/CROSSING`. It reads the prepared HALO packs. The normal game and the build used for PSP installation stay separate. The loopback test server selects ordinary Slayer starts 9 and 21 with seed 336. Both PPSSPP instances receive ordinary controller presses in parallel. One player keeps the assault rifle aimed across the lane and the other walks back and forth. No server controller supplies actions. Keep the default controls for this check.

The runner burst drops six consecutive outgoing input packets starting at the first movement. This lasts longer than the built-in resend history. The burst check requires a measurable correction. Both checks require a visible crossing, hits on a moving opponent, misses, matching shooter and server totals, and at least ten samples of position reconciliation. The clients store render data in RAM and save once on pause. Screenshots are taken outside the measured interval.

Look under `target/ppsspp-pair` for the following files. Save them before the next run.

- `crossing-shots.csv` records shots up to and including the first kill. Each row compares the last rendered target before the control sample with the server position at the firing tick and at the rewind tick. Lateral offsets are signed distances from the shooter's horizontal aim line. Errors are 3D distances in world units. A moving target travels more than 0.01 world units during the tick ending at the rewind position.
- `crossing-corrections.csv` measures how far the runner's predicted position changed after receiving a new snapshot, replaying to the same prediction tick before new controls. It skips frames where the server already passed that tick and excludes respawns.
- `server.log` contains per-tick positions and cumulative firing and hit counters. Each profile's `PSP/GAME/HALO/crossing.bin` holds its render samples. The final counters include any shots after a kill, so they can exceed the number of rows in the first-life report.

The distance comparison measures alignment with the displayed target. It does not simulate a second match with rewind disabled or determine whether any individual miss was caused by the network. Weapon spread, aim assist and the target's path still affect results.

### Play through a complete first-to-15 test

After preparing both private clients, run the following from the repository root.

```sh
python3 tools/dev.py pair build
python3 tools/dev.py pair finish-check --port 27427 --rtt-ms 50 100 --loss-pct 2
python3 tools/dev.py pair finish-clip
```

Allow about three minutes. The Battle Creek test launches a loopback-only Rust test executable and two PPSSPP clients. During round one a controller in the test executable supplies movement and attack actions for both players. It uses a repeatable seed for normal spawn selection. Collision, weapons, damage, deaths, respawns and scorekeeping run through the game simulation. The regular server binary excludes the controller.

Both clients still join, load, send inputs, receive snapshots and acknowledge the exact final score and deaths for their view. The local network simulator deliberately drops each client’s first result acknowledgment to verify retries, even if the general loss setting is zero. The server freezes the board for at least three seconds and waits up to five seconds for matching replies from both seats. During the rematch the controller is off. The launcher presses the trigger in both emulators and checks the server log for a reset and two firing players. Use `server-check` to exercise ordinary client controls through a quit and rejoin. Run one pair check at a time. They share private profiles and debugger ports.

Inspect `server_results.png`, `server_postgame.png` and `server_rematch_fire.png` in both profile folders. The optional `finish-clip` command requires ffmpeg. It produces a silent, accelerated 480×272 recap at `target/ppsspp-pair/finish.mp4` using opening and closing action from the first window and stills from the results, lobby and rematch. Debugger captures can interrupt frame delivery, so use a separate run for performance measurements.

## Match model

The server uses the same UDP framing as the relay and tracks each player's admission, map load and input separately. The initial group loads together. When a match accepts late joins, a new client can load without pausing existing players. Simulation runs at 30 Hz, with snapshots normally sent at 15 Hz and a 1,200-byte gameplay payload limit.

Dedicated starts use the cooked Slayer table and collision checks. The distance rating follows the one-opponent free-for-all calculation in `game_engine_get_distance_rating_for_spawn`. Selection uses the random weighting in `find_best_starting_location_index`. The server sends each view's two start indices in the countdown so both cameras agree with tick zero. Nearby vehicle exclusion and exact retail random sequence parity remain unverified.

During the countdown the dedicated server echoes each valid acknowledgment once per seat. Each client measures the median round trip on its own clock. On the first snapshot it schedules inputs one tick beyond the whole number of measured ticks, clamped to 2–8 ticks. It allows another six pending ticks for gaps between snapshots, within the server’s 16-tick window. The lead stays fixed until the next match. Ad Hoc, relay and clients receiving no timing replies retain the original two-tick lead. The optional reply uses gameplay packet type 6 with no payload. Older clients ignore it.
