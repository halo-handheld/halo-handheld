# Dedicated Online Server & 3v3 Plan (PSP Infrastructure Mode)

> **Implemented on main** — [Dedicated 1v1 LAN server and direct IP setup](dedicated-server.md). The larger roadmap below includes future work.

**Halo Handheld PSP · Dedicated Server, In-Game IP Browser & 24/7 Budget Hosting Roadmap**

> Companion to [docs/multiplayer.md](multiplayer.md). Native PSP ↔ PSP Ad Hoc remains completely offline and plugin-free; this plan covers **Dedicated Online Play** over standard Infrastructure Wi-Fi (`sceNetApctl` + `sceNetInet`, full 64 MB RAM, zero `atpro.prx`) scaling from **two PSPs on your home Wi-Fi (laptop server)** → **3v3 (6-player) authoritative matches** → **cross-network internet play** → **24/7 budget cloud hosting**.

---

## 1. Rollout Phases (Step-by-Step Journey)

| Phase | Setup | What You Can Play | Goal & Exit Gate |
| --- | --- | --- | --- |
| **Phase 1 · In-Game IP UI + Laptop LAN** | 2 PSPs on home Wi-Fi → Mac laptop running `halo-relay` | 1v1 Slayer (Battle Creek & Blood Gulch) with **zero `relay.txt` USB edits** | Both PSPs enter your Mac's LAN IP directly in-game, save it as a favorite, join a room, finish a round, and rematch. Native Ad Hoc stays untouched on its own menu item. |
| **Phase 2 · Scale to 3v3 & Headless `halo-server`** | Mac laptop running authoritative `halo-server` (no PSP host) | Up to **3v3 Team Slayer** & **6-player FFA** + Blood Gulch Warthogs/Ghosts + Hang 'Em High + real PSP nicknames | Server owns `halo-sim` at 30 Hz; PSPs stay locked at 30 fps with `< 1 ms` net work and `<= 1,200 B` UDP snapshots; host quit never kills a match. |
| **Phase 3 · Cross-Network Internet Play** | PSP #1 (home Wi-Fi) ↔ PSP #2 (phone hotspot / friend's Wi-Fi) | Same 3v3 / FFA over real internet (50–150 ms RTT) | Single UDP port (`27400/udp`), zero player-side router port forwarding, ping indicator, lag-compensated hit-reg, DNS hostname support, and rate limiting. |
| **Phase 4 · 24/7 Budget Cloud Server** | Cheap Linux VPS ($0–$5/mo) running static Rust `halo-server` 24/7 | Always-on community rooms anyone with a PSP can join anytime | `systemd` service, firewall (`ufw`), auto-restart, health metrics, and optional default community server bookmark. |

---

## 2. New In-Game UI: `ONLINE SERVER` & Direct IP Join (480 × 272)

Today, [radio.rs](../crates/halo-psp/src/radio.rs) switches between Ad Hoc and Online based on whether `ms0:/PSP/GAME/HALO/relay.txt` exists on the Memory Stick. That requires plugging into a PC via USB whenever the server IP changes or when switching back to offline PSP ↔ PSP Ad Hoc.

### Clean Separation in the `MULTIPLAYER` Menu
Replace the implicit `relay.txt` toggle with explicit menu choices:

1. **LOCAL PRACTICE** — Offline bot matches (Blood Gulch, Battle Creek, Hang 'Em High)
2. **HOST AD HOC** — Native PSP ↔ PSP wireless (never touches Wi-Fi / `relay.txt`)
3. **JOIN AD HOC** — Native PSP ↔ PSP wireless room scan
4. **ONLINE SERVER** — Native Infrastructure Wi-Fi UDP to a dedicated server (laptop or 24/7 cloud)
5. **BACK**

### Screen Flow at 480 × 272

| Screen | Layout & Controls | Behavior |
| --- | --- | --- |
| **1. Server List (`SERVERS.TXT`)** | Left panel: saved bookmarks (up to 8 entries, e.g. `LOCAL LAPTOP`, `PUBLIC 24/7`, `+ ADD / DIRECT IP`, `WIFI AP: <SLOT 1>`). Right panel: selected server's IP:port, live UDP ping (`24 MS`), active rooms/players (`2/6 · BLOOD GULCH`), and status. | `[X]` Connect · `[TRIANGLE]` Edit/Delete · `[SQUARE]` Ping Refresh · `[L/R]` Switch saved XMB Wi-Fi profile (`1..=10`) · `[O]` Back. Persists to `ms0:/PSP/GAME/HALO/SERVERS.TXT`. |
| **2. Direct IP & Port Entry** | Dedicated thumb-friendly **IPv4 Octet + Port Spinner**: `[ 192 ] . [ 168 ] . [ 001 ] . [ 178 ] : [ 27400 ]` + optional `[USE KEYBOARD / DNS]` row (Sony `sceUtilityOsk` for hostnames like `play.halohandheld.org`). | `[LEFT/RIGHT]` Select octet/digit · `[UP/DOWN]` +/- 1 · `[L/R]` +/- 10 · `[X]` Connect & Save · `[O]` Cancel. Takes ~5 seconds to enter an IP on a PSP D-pad with zero QWERTY pain. |
| **3. Online Room Browser** | Left panel: active rooms on the server (`ROOM NAME · MAP · 3/6 · SLAYER` + `+ CREATE ROOM`). Right panel: authentic Bungie `mp_map_grafix` preview thumbnail for the highlighted room's map, mode, score limit, and ping. | `[X]` One-click Join (straight into lobby — or direct drop-in if match allows JIP) · `[SQUARE]` Refresh · `[O]` Back to Server List. |
| **4. 3v3 Online Lobby** | Left panel: **RED TEAM (3 slots)** & **BLUE TEAM (3 slots)** showing real PSP nicknames, Ready badges, and live ping dots. Right panel: map preview thumbnail + `READY`, `SWITCH TEAM`, `EDIT RULES` (room leader), `START MATCH`, `LEAVE`. | Supports 1v1, 2v2, 3v3 Team Slayer, and 2–6 player FFA Slayer. Minimum 2 players to start; late joiners can enter open seats between rounds (and optionally mid-match in Phase 2b). |

### Persistent Server Bookmarks Format (`ms0:/PSP/GAME/HALO/SERVERS.TXT`)
Plain-text human-editable file (backwards-compatible with existing `relay.txt` as fallback migration on first boot):
```text
# label|host_or_ip:port|ap_slot(0=auto)
LOCAL LAPTOP|192.0.2.10:27400|0
PUBLIC 24/7|play.halohandheld.org:27400|0
```

---

## 3. Technical Architecture: Scaling 1v1 Relay → 3v3 Headless Dedicated Server

### Why Move Off Seat-0 Host for 3v3?
Our current [halo-relay](../crates/halo-relay/src/lib.rs) forwards UDP packets while **Seat 0 (a PSP)** runs the authoritative `halo-sim` simulation. That works great for 1v1, but hits three hard walls at **3v3 (6 players)**:
1. **PSP 802.11b Upload & CPU Wall:** A hosting PSP would have to simulate 6 players + vehicles and transmit `5 × 15 = 75` packets/sec over slow 802.11b Wi-Fi while rendering 30 fps.
2. **Host Advantage & Host-Quit:** Seat 0 has 0 ms ping while everyone else has `2×` relay RTT; if Seat 0 sleeps or exits, the match dies for all 5 other players.
3. **24/7 Always-On Rooms:** A dedicated server can keep rooms alive 24/7 with automatic map rotation and zero dependency on any single PSP staying awake.

### Headless Rust Dedicated Server (`crates/halo-server`)
Because `halo-sim` and `halo-net` are already `#![no_std]` pure Rust with zero graphics/audio dependencies, we can compile a **single ~2 MB static Linux/macOS binary** (`halo-server`) that runs the exact same physics, collision, weapon, pickup, and vehicle logic headless:

- **Server Map Data:** Loads only `bsp0.hpak` (collision + Slayer/Team spawn tables) and `props.hpak` (pickup placements + prop collision) for Battle Creek, Blood Gulch, and Hang 'Em High — **< 10 MB total on disk**, zero textures or audio required.
- **Per-Room Footprint:** ~15–25 MB RAM per active room, `< 0.3 ms` CPU per 30 Hz tick (< 1% of 1 vCPU per full 3v3 room).
- **Symmetric PSP Load:** Every PSP — whether 1v1 or 3v3 — sends **1 input stream** (~1.9 KB/s) and receives **1 snapshot stream** (~9 KB/s).

### Wire Protocol Upgrade (`HPGM v1 → HPGM v2`) & 3v3 Packet Budget
Currently [halo-net/src/play.rs](../crates/halo-net/src/play.rs) encodes `PLAYER = 89` bytes (`2 × 89 = 178 B`). Scaling naively to 6 players would consume `534 B` before projectiles, pickups, vehicles, and effects.

For **3v3 (`MAX_PLAYERS = 6`)**, `HPGM v2` packs each player into **~48 bytes** (quantized `i16` velocity, `u16` yaw/pitch, bit-packed flags/shields/health/weapon/anim phase, delta-only ammo counters):

| Snapshot Component (`HPGM v2`) | Worst-Case Budget | Notes |
| --- | --- | --- |
| Header + tick + room/team scores + ack | 36 B | Includes 6-bit last-input-ack per client |
| 6 Players (`6 × 48 B`) | 288 B | Positions, velocity, aim, anim, health/shield, weapon, kills/deaths |
| Vehicles (up to 4: 2 Warthogs + 2 Ghosts) | 128 B | Pos, quat/ypr, vel, turret yaw, seat occupant bitmask (Blood Gulch) |
| Active Projectiles (up to 20) | 220 B | Rockets, needles, sniper tracers, grenades |
| Map Pickups & Drops (delta-encoded) | 140 B | Changed slots only + periodic full refresh |
| Impact Effects & Spatial Audio Events | 120 B | Ring-buffered with sequence numbers |
| **Total Peak Datagram** | **~932 B** | Safely under `1,200 B` cap & `1,472 B` IPv4 MTU (zero fragmentation!) |

### PSP 3v3 Client-Side Checks (64 MB Budget)
- **3P Spartan Rendering:** Up to 5 remote Spartans visible at once (`5 × 2,016 tris = ~10k tris` worst-case when all 5 are within 24 wu; auto-LOD1 beyond 24 wu keeps GE well under 30 fps frame budget — profile on real PSP with 5 bots/remote players).
- **Nickname Table:** Exchanged once on room join (`6 × 16 B = 96 B`), never repeated inside 15 Hz gameplay snapshots; drives 3D head-anchored nametags, kill feed, and 6-row Team/FFA scoreboard.
- **Internet Tolerance (50–150 ms RTT):**
  - Keep existing local client-side movement prediction + reconciliation.
  - Interpolate remote Spartans with a configurable `66–100 ms` render buffer (2–3 snapshots) for smooth motion under Wi-Fi jitter.
  - Add server-side **history rewind (up to 150 ms)** for hitscan/fast-projectile hit validation so shooting a moving Spartan at 100 ms ping feels crisp and fair.

---

## 4. 24/7 Server Sizing & Budget Hosting Analysis (VPS vs. Bare Metal)

### Exact Resource & Bandwidth Math for a Max 3v3 Server
| Metric | 1 Full 3v3 Room (6 Players) | 5 Concurrent 3v3 Rooms (30 Players) |
| --- | --- | --- |
| **Inbound traffic** (30 Hz × ~64 B × 6) | ~11.5 KB/s (~0.09 Mbps) | ~58 KB/s (~0.46 Mbps) |
| **Outbound traffic** (15 Hz × ~600 B avg × 6) | ~54 KB/s (~0.43 Mbps) | ~270 KB/s (~2.16 Mbps) |
| **Monthly transfer (4 hrs/day active)** | **~28 GB / month** | ~140 GB / month |
| **Monthly transfer (100% full 24/7/365)** | **~170 GB / month** | ~850 GB / month |
| **RAM usage** (Rust binary + OS + rooms) | ~120 MB total (~25 MB server) | ~250 MB total |
| **CPU usage** (30 Hz `halo-sim`) | < 1% of 1 vCPU | ~3–5% of 1 vCPU |
| **Disk usage** (OS + binary + 3 map packs) | < 2 GB | < 2 GB |

> **Key Takeaway:** Because the server is a zero-dependency native Rust UDP binary with no GPU and tiny map collision slabs, **even a 1 vCPU / 512 MB–1 GB VPS easily runs 5–10 simultaneous 3v3 matches!** You do **not** need a bare-metal server for 3v3.

### Real Budget Cloud VPS vs. Bare-Metal Comparison (US Regions, Late 2026)

| Option | Type | Monthly Cost | Specs & Transfer | Static IPv4 | Pros / Cons for PSP UDP Gaming |
| --- | --- | --- | --- | --- | --- |
| **Oracle Cloud Always Free** | Cloud VPS (ARM64) | **$0 / mo** | Up to 2 Ampere OCPUs, 12 GB RAM, 10 TB/mo | **Included free** | Unbeatable $0 cost & huge headroom. *Caveats:* US regions can be out of free-tier ARM stock at signup, and Oracle may reclaim instances flagged as idle (keep active metrics/health activity or upgrade to Pay-As-You-Go while staying inside free limits). |
| **RackNerd KVM (Annual Promo)** | Budget VPS | **~$1–$2 / mo** ($10–$25/yr upfront) | 1 vCPU, 1 GB RAM, 20 GB SSD, 2–3 TB/mo (LA, NY, Chicago, Dallas) | **Included** | Absolute cheapest reliable US paid box with locked renewal rate. Older SolusVM panel; annual prepay required. |
| **AWS Lightsail** | Cloud VPS | **$3.50–$5 / mo** | 1–2 vCPU, 512 MB–1 GB RAM, 1–2 TB/mo | **Included** | Flat predictable AWS billing, great US routing, simple firewall UI for `27400/udp`. |
| **OVHcloud VPS Starter** | Cloud VPS | **~$4.50–$5 / mo** | 2 vCPU, 2–4 GB RAM, unmetered/high cap | **Included** | **Best paid value for public UDP game servers:** includes enterprise **Arbor/Corero anti-DDoS** (crucial if you publish the IP publicly so UDP floods don't knock it offline). |
| **DigitalOcean / Linode (Akamai) / Vultr** | Cloud VPS | **$4–$5 / mo** | 1 vCPU, 512 MB (DO $4) or 1 GB (Linode/Vultr $5), 500 GB–1 TB/mo | **Included** | Cleanest dashboards, hourly billing (spin up/down freely for pennies during testing), rock-solid US pings with zero UDP throttling. |
| **Hetzner Cloud (US)** | Cloud VPS | **~$7–$20+ / mo** | 2 vCPU, 1 TB US traffic | Extra (~$0.60/mo) | After 2026 structural price increases in US locations, Hetzner US is no longer the cheapest US pick (still decent in EU). |
| **OVH Kimsufi (US)** | Bare Metal | **~$20–$24 / mo** (+ ~$20 setup) | 4-core Xeon-D, 16–32 GB RAM, 500 Mbps | **Included** | Dedicated physical CPU (zero noisy neighbors), **but 4–10× overkill** for a 3v3 Rust server (99% of RAM/CPU sits idle). |
| **Hetzner Server Auction** | Bare Metal (EU only) | **~€40–€55 / mo** | Refurbished i7/i9/Xeon, 64 GB RAM | **Included** | Amazing raw hardware per euro, **but EU-only** (+80–120 ms added latency for US players) and massive overkill for 3v3. |

### Recommended Budget Path
1. **Now (Testing on Home Network): $0/mo** — Run `halo-relay` / `halo-server` directly on your Mac laptop while testing your two PSPs on home Wi-Fi.
2. **First Cross-Network & 24/7 Trial: $0/mo or $4.50–$5/mo**
   - Try **Oracle Cloud Always Free** first if US East/Central ARM capacity is available (set a Pay-As-You-Go billing upgrade with a $1 budget alert so your free-tier VM is never idle-reclaimed).
   - If you want zero signup friction and built-in **UDP DDoS protection** for a public 24/7 IP, pick **OVHcloud VPS Starter (~$4.50–$5/mo)** or **Linode Nanode / Vultr ($5/mo)** in a central US region (Dallas / Chicago / Virginia) so East & West Coast players both stay under ~45–60 ms!
   - If you want the absolute lowest paid yearly bill: **RackNerd ~$12–$18/year** (~1.25/mo) in Chicago or Dallas.
3. **Optional Domain Name (~$10/yr via Cloudflare Registrar at-cost):** Point an `A` record (e.g. `play.halohandheld.org`) to your server's IPv4 so if you ever switch VPS providers, existing PSPs keep connecting without re-entering a new IP.
4. **Skip Bare Metal** unless the community grows to 50+ concurrent 3v3 rooms (300+ simultaneous players) on a single machine.

---

## 5. Step-by-Step Engineering Milestones

### Milestone `ONL-01` · Separate Online Menu & In-Game IP Entry UI (Laptop LAN Ready!)
- **Crates:** `halo-menu`, `halo-psp` (`menu_ui.rs`, `inet.rs`, `radio.rs`, `main.rs`)
- **Deliverables:**
  1. Add **`ONLINE SERVER`** to `MULTIPLAYER` menu; make `HOST AD HOC` / `JOIN AD HOC` always use native `adhoc::Radio` and `ONLINE SERVER` always use `inet::OnlineRadio` (retiring the `relay.txt` mode override hack, while keeping one-time migration from `relay.txt` into `SERVERS.TXT`).
  2. Implement `SERVERS.TXT` persistence (`ms0:/PSP/GAME/HALO/SERVERS.TXT`) with up to 8 saved servers + Wi-Fi AP slot selector (`AUTO` or XMB slots `1..=10`).
  3. Build the 480×272 **Server List** and **IPv4 Octet + Port Spinner** screens (plus live UDP `Ping` / `Pong` query to `halo-relay` showing latency in `ms` and active room count).
  4. **Verification Gate:** Two physical PSPs on home Wi-Fi connect to your Mac laptop (`./target/release/halo-relay --bind 0.0.0.0:27400`) by entering the Mac's IP on-screen — zero USB cable edits, full 1v1 Battle Creek + Blood Gulch match completes and rematches cleanly.

### Milestone `ONL-02` · Headless Authoritative Dedicated Server (`halo-server`) for 1v1
- **Crates:** new `crates/halo-server`, `halo-net`, `halo-sim`
- **Deliverables:**
  1. Extract simulation hosting out of Seat 0 so `halo-server` loads `bsp0.hpak` + `props.hpak`, ticks `halo-sim` at 30 Hz, and treats ALL PSPs identically as thin predicted clients.
  2. Add multi-room lifecycle, automatic lobby return / rematch, clean player leave without killing the room, and server-side `--maps-dir` CLI flag.
  3. **Verification Gate:** Host-free 2-instance PPSSPP + 2-PSP laptop LAN test where either player can quit and rejoin while the room stays alive.

### Milestone `ONL-03` · Scale Protocol & Simulation to 3v3 (6 Players) + Team Slayer + Real Names
- **Crates:** `halo-net` (`HPGM v2`), `halo-sim`, `halo-server`, `halo-menu`, `halo-psp`
- **Deliverables:**
  1. Upgrade `halo-sim` multiplayer slots from `[Seat; 2]` → `MAX_PLAYERS = 6` with **Team Slayer (3v3 Red vs Blue)** and **FFA Slayer (2–6 players)**.
  2. Implement `HPGM v2` compact ~48 B/player snapshots (`<= 1,200 B` ceiling) + room-join nickname sync (`6 × 16 B`) driving 3D head nametags, kill feed, and 6-row scoreboard.
  3. Add **Hang 'Em High** (`hangemhigh`) to online map rotation + cook its Slayer/Team start table into `bsp0.hpak`.
  4. Upgrade Online Lobby UI to 6-slot Red/Blue team roster + `SWITCH TEAM` + map preview thumbnails.
  5. **Verification Gate:** Automated 6-client headless stress test (3v3 Team Slayer + 6-player FFA) + real PSP 30 fps frame-pacing & RAM profile with 5 remote Spartans visible.

### Milestone `ONL-04` · Networked Blood Gulch Vehicles (Warthogs & Ghosts)
- **Crates:** `halo-sim`, `halo-net`, `halo-server`, `halo-psp`
- **Deliverables:**
  1. Replicate Warthog & Ghost rigid-body state (`pos`, orientation, `vel`, chaingun turret aim, driver/gunner/passenger seat indices) inside `HPGM v2`.
  2. Server-authoritative seat entry/exit, flip ejection, turret firing, and roadkill/splatter credit across all 6 players.
  3. **Verification Gate:** 3v3 Blood Gulch match with simultaneous driver + gunner in a Warthog verified across clients with zero desync.

### Milestone `ONL-05` · Cross-Network Internet Hardening & DNS Support
- **Crates:** `halo-psp` (`inet.rs`), `halo-server`, `halo-net`
- **Deliverables:**
  1. Add `sceNetResolver` DNS lookup on PSP so players can enter either raw IPv4 or a domain name (`play.halohandheld.org`) via `sceUtilityOsk`.
  2. Add server-side lag-compensated hit validation (up to 150 ms rewind buffer), adaptive client interpolation jitter buffer, and HUD ping/packet-loss indicator.
  3. Add per-IP UDP rate limiting, handshake challenge/cookie (prevents spoofed UDP amplification), and malformed-packet drop counters in `halo-server`.
  4. **Verification Gate:** Real PSP #1 (home Wi-Fi) ↔ Real PSP #2 (phone hotspot / remote Wi-Fi) play a full 3v3-ready match over the internet (tested under synthetic 50 / 100 / 200 ms RTT + 2–5% loss).

### Milestone `ONL-06` · 24/7 Cloud Deployment & Ops Kit
- **Files:** `deploy/halo-server.service`, `deploy/setup-vps.sh`, cross-compile build target (`x86_64-unknown-linux-musl` / `aarch64-unknown-linux-musl`)
- **Deliverables:**
  1. One-command static Linux release build for `halo-server`.
  2. Minimal `systemd` unit (unprivileged `halo` user, automatic restart on crash, log rotation) + `ufw` firewall allowing only SSH (`22/tcp`) and Halo UDP (`27400/udp`).
  3. Lightweight HTTP/CLI status readout (active rooms, player count, uptime, packet loss) so you can check server health from your phone or laptop.
  4. **Verification Gate:** 72-hour soak test on your chosen $0–$5/mo VPS with real PSPs joining from separate networks anytime without manual restarts.

---

## 6. Immediate Next Step (Start Today!)
Begin with **`ONL-01`** right on `main`:
1. Split `MULTIPLAYER` into clean **Ad Hoc** vs. **`ONLINE SERVER`**.
2. Build the **Saved Servers + IPv4 Octet Spinner UI** (`SERVERS.TXT`) and UDP Ping probe.
3. Test **PSP #1 + PSP #2 on your home Wi-Fi** connecting directly to your Mac laptop's `halo-relay` — completely cable-free!
