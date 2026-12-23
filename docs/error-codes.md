# Halo Handheld — Multiplayer Error Codes

All multiplayer errors display their code directly in-game (Server Browser footer, Direct IP screen, Online/Ad Hoc Lobby banner, and Multiplayer Home) and are mirrored into `mp_trace.txt` and `halo-server` logs.

---

## `E1xx` — Local Map Packs / Preflight

| Code | In-Game Message | Meaning & Fix |
|---|---|---|
| **`E101`** | `E101: CANNOT OPEN BSP0.HPAK` | Missing or unreadable map geometry file (`packs/<map>/bsp0.hpak`). Re-run Setup and copy `packs/` to your PSP. |
| **`E102`** | `E102: CANNOT OPEN SHARED.HPAK` | Missing or unreadable `packs/<map>/shared.hpak`. Re-run Setup and copy `packs/`. |
| **`E103`** | `E103: CANNOT OPEN PROPS.HPAK` | Missing or unreadable `packs/<map>/props.hpak`. Re-run Setup and copy `packs/`. |
| **`E104`** | `E104: UPDATE BSP0.HPAK STARTS` | Outdated `bsp0.hpak` spawn-table footer. Re-run Setup to re-cook `packs/`. |
| **`E105`** | `E105: CHECK BSP0.HPAK DATA` | Truncated or corrupt `bsp0.hpak` header/size. Re-cook and re-copy `packs/`. |
| **`E106`** | `E106: CHECK SHARED.HPAK DATA` | Truncated or corrupt `shared.hpak` header/size. Re-cook and re-copy `packs/`. |
| **`E107`** | `E107: CHECK PROPS.HPAK DATA` | Truncated or corrupt `props.hpak` header/size. Re-cook and re-copy `packs/`. |
| **`E108`** | `E108: MAP READ ERROR` | Memory Stick I/O error reading cooked map packs. Check Memory Stick health/space and re-copy `packs/`. |
| **`E109`** | `E109: NO COMPATIBLE MAPS` | None of the multiplayer maps in `packs/` passed validation. Run the Setup Wizard to cook your Xbox `.map` files. |
| **`E110`** | `E110: INCOMPATIBLE BUILD` | Invalid client simulation revision. Re-install an official release build. |

---

## `E2xx` — Server Admission / Lobby Refusals

| Code | In-Game Message | Meaning & Fix |
|---|---|---|
| **`E201`** | `E201: ROOM FULL` | All player seats on the server/room are occupied. Pick another lobby or wait for a slot. |
| **`E202`** | `E202: ROOM CLOSED` | The room is locked or mid-launch and not accepting new joins. Retry after launch or pick another lobby. |
| **`E203`** | `E203: GAME VERSIONS DIFFER` | Client and server simulation revisions differ. Update `EBOOT.PBP` (and `packs/` if needed) to match the server. |
| **`E204`** | `E204: MAP MISMATCH - RE-RUN SETUP` | Your `packs/<map>/` digest doesn’t match the server (most commonly updating `EBOOT.PBP` without re-cooking `packs/`). Re-run Setup and copy the refreshed `packs/` to your PSP. |
| **`E205`** | `E205: ROOM RULES NOT SUPPORTED` | The server’s active game mode/rules require a newer client build. Update `EBOOT.PBP`. |
| **`E206`** | `E206: <VER> REQUIRED` / `E206: SERVER ON <VER>` | Explicit game version mismatch between your `EBOOT.PBP` and the server. Install the required version. |
| **`E207`** | `E207: SERVER TIMED OUT` / `HOST TIMED OUT` | No lobby handshake response within 5 seconds. Check Wi-Fi signal or try another region/server. |
| **`E208`** | `E208: LOBBY CLOSED` | The lobby or host closed while joining/playing. Return to the Server Browser to pick another room. |
| **`E209`** | `E209: FAILED TO JOIN` | Local lobby session setup failed. Retry joining from the Server Browser. |

---

## `E3xx` — Match Launch / Load Barrier

| Code | In-Game Message | Meaning & Fix |
|---|---|---|
| **`E301`** | `E301: MATCH LOAD CANCELLED` | Match launch was cancelled before all players finished loading. Ready up again to launch. |
| **`E302`** | `E302: MAP FILE READ ERROR` | Failed to read or allocate RAM for the map during launch. Check `packs/` and ensure 64 MB mode (PSP-2000/3000/Go). |
| **`E303`** | `E303: MAP FILES DIFFER - RE-RUN SETUP` | Map bytes read from storage during launch didn’t match the server’s digest. Re-run Setup and re-copy `packs/`. |
| **`E304`** | `E304: MATCH LOAD TIMED OUT` | A player failed to finish loading within the 30-second barrier. Ready up again to retry. |
| **`E305`** | `E305: OTHER PLAYER LEFT` | Another player disconnected during match load. Wait for players and ready up again. |

---

## `E4xx` — Wi-Fi / Relay / UDP Transport

| Code | In-Game Message | Meaning & Fix |
|---|---|---|
| **`E401`** | `E401: SWITCH WLAN ON AND RETRY` | Physical PSP WLAN hardware switch is turned off. Flip the WLAN switch on and retry. |
| **`E402`** | `E402: NETWORK BUSY - RETRY` | Previous Wi-Fi/Ad Hoc teardown is still finishing. Wait a moment and retry. |
| **`E403`** | `E403: CONNECTION TIMED OUT` | Timed out connecting to Wi-Fi or receiving a server reply. Verify 2.4 GHz Wi-Fi works in PSP Network Settings → Test Connection. |
| **`E404`** | `E404: CONNECTION LOST` | Active server/peer link dropped mid-session. Check Wi-Fi stability and rejoin. |
| **`E405`** | `E405: SERVER FULL` | Relay room is at maximum player capacity. Pick another server. |
| **`E406`** | `E406: SERVER STOPPED RESPONDING` | Server stopped replying during room discovery. Refresh the Server Browser (`SQUARE`). |
| **`E407`** | `E407: CHECK WI-FI PROFILE` | PSP Wi-Fi profile failed to associate. Check Infrastructure Mode settings (2.4 GHz, ARK-4 WPA2 if needed). |
| **`E408`** | `E408: PORT REFUSED - CHECK SERVER` | UDP ICMP port unreachable (`errno 111`). Server process is offline or wrong port in Direct IP. |
| **`E409`** | `E409: SERVER UNREACHABLE - CHECK WI-FI` | Host/network unreachable (`errno 117`). Check router internet access or Wi-Fi connection. |
| **`E410`** | `E410: NO ROUTE - CHECK WI-FI` | No IP route (`errno 114/115/118`). Reconnect Wi-Fi in PSP Network Settings. |
| **`E411`** | `E411: UDP SEND/RECEIVE/SOCKET FAILED` | Low-level PSP UDP socket error. Check `mp_trace.txt` if persistent. |
| **`E412`** | `E412: NETWORK SETUP/SEARCH FAILED` | General PSP net stack, Ad Hoc scan, or protocol error. Retry or restart the game. |
