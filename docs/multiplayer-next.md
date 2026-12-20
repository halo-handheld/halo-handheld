# Halo Handheld PSP · Multiplayer Next Phases & Global Server Discovery Plan

> **Baseline on `main` (`84f7038`, frozen `ALPHA 1.0.0`, `SIMULATION_REVISION = 14`)**
> Companion to [dedicated-online-plan.md](dedicated-online-plan.md) and [public-server-hosting-plan.md](public-server-hosting-plan.md).

---

## 1. What Is Already Shipped on `main`

- **Dual Native Networking (Zero `atpro.prx` / Full 64 MB RAM):**
  - Offline 1v1 PSP ↔ PSP **Ad Hoc** (`HOST AD HOC` / `JOIN AD HOC`)
  - Online 2–6 player authoritative headless **`halo-server`** (FFA Slayer & 3v3 Team Slayer across **Battle Creek**, **Blood Gulch**, and **Hang 'Em High**)
- **Netcode & Combat Parity:**
  - 30 Hz authoritative server simulation, 15 Hz `<= 1,200 B` UDP snapshots, client-side prediction & reconciliation, remote interpolation, automatic latency lead recovery, and server-side hit rewind up to 133 ms
- **Lobby, Identity, Versioning & Mid-Match Polish:**
  - **5-second pre-load lobby countdown** (`--countdown-secs 5`), staying open in discovery and cancelling immediately if a player joins, unreadies, or leaves
  - **Frozen `ALPHA 1.0.0` version stamp** on Main Menu + protocol-gated `Message::RejectVersion` telling outdated clients the exact required version (`OUT OF DATE - UPDATE TO ALPHA 1.0.1`)
  - **Color-coded live per-player ping** (`XXms` Green `<= 80 ms`, Yellow `81–160 ms`, Red `> 160 ms`, cyan `BOT`, `LEFT`) on `HOLD SELECT` scoreboard
  - **Option C mid-match leave handling**: Halo 2/3 classic default (continue as long as 2+ FFA humans or both teams have 1+ player) + optional `--bot-backfill` (navmesh-guided AI Spartan takes over until a human joins) + live HUD notices (`<NAME> LEFT THE GAME`, `<NAME> LEFT - BOT JOINED`, `<NAME> JOINED THE GAME`)
  - **Full Join-in-Progress (JIP)**: rooms stay open until within 2 kills of score limit; late joiners load independently without pausing active players and spawn straight into open or bot-backfilled seats with live mid-match roster/callsign sync
  - **Player Profile**: custom callsign and default FFA armor color reflected across lobbies, 3D head nametags, kill feed, and scoreboards

---

## 2. Real-Hardware Field Note (Hotspot & Guest Wi-Fi Behavior)

From real PSP `mp_trace.txt` testing on iPhone Personal Hotspot (`198.51.100.4` → Mac `198.51.100.3:27400`):
- **Why hotspot laptop-hosting can be fickle:** iOS frequently sleeps/throttles direct client-to-client UDP between two devices on the same Personal Hotspot (and reassigns DHCP IPs when the phone locks). Additionally, `inet apctl already GotIp (warm reuse)` can hold onto a stale hotspot association across network drops.
- **Why moving `halo-server` to a public VPS fixes local Wi-Fi headaches:** When the server sits on a public IPv4 address, PSPs only open **outbound internet UDP** connections (never LAN client-to-client). **Guest 2.4 GHz Wi-Fi Wi-Fi works cleanly** (client isolation only blocks LAN-to-LAN), and phone hotspots are much more reliable outbound.

---

## 3. Global Server Discovery Architecture (`halo-directory`)

### Why Plain UDP (Not HTTPS / REST API)?
Real PSP hardware ships with 2005 SSLv3 / TLS 1.0 (`sceSsl`), which modern HTTPS servers reject. Our PSP client already has proven, zero-allocation non-blocking UDP (`sceNetApctl` + `sceNetInet` `SOCK_DGRAM` in `crates/halo-psp/src/inet.rs`). A compact binary UDP directory protocol:
- Fetches up to 16 live servers in **one `< 1,000 B` UDP packet**
- Requires **zero TLS stack, zero extra PSP modules, and zero heap allocations**
- Lets the PSP **directly ping every listed server** before you join, just like Halo CE PC

### Three-Tier Discovery Flow

```text
  [halo-server: US-EAST]  ── 15s UDP heartbeat ──┐
  [halo-server: EU-WEST]  ── 15s UDP heartbeat ──┼──► [halo-directory] (Master Server)
  [halo-server: Baremetal] ─ 15s UDP heartbeat ──┘       master.yourdomain.com:27450
                                                               ▲
                                               1. UDP Query    │ (returns live server list + regions)
                                                               │
                                                      [PSP / PPSSPP]
                                                       │          │
                   2. Direct UDP ProbePing (per row) ──┘          └── 2b. LAN Broadcast (255.255.255.255:27400)
                      (live ms: 28ms, 74ms, 118ms)                        (auto-discovers local Mac/PC servers!)
```

### Server Self-Registration (Cloud VPS, Baremetal, or Cloud VPN)
Servers self-register with zero manual configuration on the master directory:

```bash
./target/release/halo-server \
  --bind 0.0.0.0:27400 \
  --name "NYC SLAYER #1" \
  --region us-east \
  --map beavercreek \
  --max-players 6 \
  --master master.yourdomain.com:27450
```

- **Auto-IP Detection:** `halo-directory` reads the server's public IP from the incoming UDP packet source address.
- **Cloud VPN / WireGuard Baremetal Hosting:** Pass `--advertise-ip <vpn-public-ip>` (or send the heartbeat over the WireGuard exit tunnel) so home baremetal servers advertise their VPN exit IP cleanly.
- **15s Heartbeat / 45s TTL:** Each ~64-byte heartbeat carries `name` (16 B), `region` (`US-EAST`, `US-WEST`, `US-CENT`, `EU-WEST`, `EU-EAST`, `AP-EAST`, `SA-EAST`, `LAN`), `port`, `map`, `mode`, `players`, `max_players`, `in_progress`, `accepts_jip`, `min_version`, and `simulation_revision`. Dead servers vanish automatically after 45 seconds.
- **Reachability Challenge (Anti-Spoofing & Firewall Proof):** Before listing a new server, `halo-directory` sends a random 64-bit `nonce` challenge back to `(ip, port)` and requires `ChallengeAck(nonce)`. This verifies port forwarding actually works and blocks spoofed listings / UDP amplification.
- **Alpha Access Control:** Optional `--master-key <secret>` lets you restrict listings to your own official servers during Alpha, then open community hosting later with an `[OFFICIAL]` badge.

### DNS Resolution (Never Re-Flash PSPs When IPs Change)
- Bake a domain name (e.g., `master.halohandheld.org:27450`) into the client, with optional `ms0:/PSP/GAME/HALO/master.txt` override for local testing.
- Resolve once when opening the Server Browser via non-blocking UDP DNS A-record lookup (`sceNetResolver` or ~45-line `no_std` RFC-1035 query over our existing `sceNetInet` UDP socket to `1.1.1.1:53` / `8.8.8.8:53`).
- Migrating VPS providers or moving baremetal boxes becomes a 1-line DNS `A` record change.

### 480×272 PSP Server Browser UI

```text
SERVER BROWSER                                      REGION: ALL
NAME               REGION   MAP            PLR    PING
> NYC SLAYER #1    US-EAST  BATTLE CREEK   2/6    28ms   (green)
  WEST BIG TEAM    US-WEST  BLOOD GULCH    4/6*   74ms   (green, * = live JIP)
  EU CLASSIC       EU-WEST  HANG EM HIGH   0/6   118ms   (yellow)
  HOME LAPTOP      LAN      BATTLE CREEK   1/6     4ms   (green)

[X] JOIN   [SQUARE] REFRESH   [TRIANGLE] REGION   [SELECT] DIRECT IP   [O] BACK
```

- **Pre-join Live Ping:** PSP sends one 8-byte `ProbePing` directly to each listed server and color-codes the RTT (`<= 80` green, `81–160` yellow, `> 160` red).
- **Version Awareness:** Servers requiring a newer version than the PSP's `ALPHA 1.0.0` show dimmed `UPDATE` in the ping column.
- **Direct IP Fallback:** `[SELECT] DIRECT IP` jumps straight to the existing IP/Port/Wi-Fi Profile editor for private matches.

### Budget Hosting Cost
- **`halo-directory` costs \$0 extra:** It uses ~10 KB RAM and <0.1% CPU — run it as a second `systemd` service right alongside your first `halo-server` on the same **\$4–\$5/month VPS** (Akamai Nanode 1 GB Newark, Hetzner, DigitalOcean, or Oracle Always Free). One 1-vCPU / 1 GB VM can host `halo-directory` plus 3–4 concurrent 6-player `halo-server` rooms.
- **Domain:** ~\$10/year (Cloudflare Registrar / Porkbun) or **\$0** via DuckDNS during Alpha.

---

## 4. Phased Implementation Roadmap

### Phase 1 · Cloud VPS Pilot & Wi-Fi Reconnect Resilience
- [x] **Warm Wi-Fi stale-link recovery** reconnects once on the same profile if a reused link fails during discovery. [Repeatable PPSSPP check](dedicated-server.md#check-discovery-recovery) covers recovery and stale room expiry. Physical PSP verification remains open.
- [ ] **Linux x86-64 release build & packaging** of `halo-server` + `systemd` unit + UFW firewall (UDP `27400` only) on a \$5/month `us-east` VPS (see [public-server-hosting-plan.md](public-server-hosting-plan.md)).
- [ ] **Real-hardware cross-network soak:** Test PSP #1 on Guest 2.4 GHz Wi-Fi + PSP #2 on phone hotspot + PPSSPP on Mac in live 3-player matches (verify 30 FPS, hit-reg, pings, JIP, rematch, and reboot recovery).

### Phase 2 · Global Server Discovery (`halo-directory` + Server Browser)
- [ ] **Wire protocol (`crates/halo-net/src/directory.rs`):** Fixed-size `no_std` `HDIR` packets (`Register`, `Challenge`, `ChallengeAck`, `Query`, `ServerList`, `ProbePing`, `ProbePong`).
- [ ] **Master server binary (`crates/halo-directory`):** In-memory registry with 45s TTL expiration, reachability challenge, optional `--master-key`, and region filtering.
- [ ] **`halo-server` registration & LAN reply:** Add `--master`, `--name`, `--region`, `--advertise-ip`, `ProbePing` handler, and LAN broadcast discovery reply.
- [ ] **PSP DNS & Server Browser UI (`crates/halo-psp/src/inet.rs`, `crates/halo-menu`):** Non-blocking UDP DNS lookup + parallel `halo-directory` + LAN broadcast + direct per-server ping + 480×272 Server Browser screen with `[TRIANGLE]` region filter, `[SQUARE]` refresh, and `[SELECT]` Direct IP fallback.
- [ ] **Verification:** Local multi-region test (1 `halo-directory` + 3 `halo-server` instances in `us-east`/`us-west`/`eu-west` + PPSSPP screenshots) followed by live VPS deployment.

### Phase 3 · Online Arena Gameplay Completeness
- [x] **Real player callsigns in MP kill feed & personal kill/death banners** (fixed in `crates/halo-psp/src/hud.rs` & `crates/halo-sim/src/multiplayer/network.rs` — replaces hardcoded `Master Chief` / `Host` / `Guest` / bot names with actual Player Profile callsigns across Local Practice, Ad Hoc, and Dedicated Arena).
- [ ] **Synced Vehicles on Blood Gulch:** Add compact Warthog + Ghost state (~32 B/vehicle for up to 4 vehicles) inside `ArenaSnapshot` while staying under the `1,200 B` UDP ceiling.
- [ ] **Map Rotation & Team Switching:** Add `--rotate beavercreek,bloodgulch,hangemhigh` (auto-cycling or post-match lobby vote) and a `SWITCH TEAM` lobby button in Team Slayer.
- [ ] **AFK Auto-Kick:** Release seats after ~90s of zero input so idle players don't hold public slots.

### Phase 4 · Public Launch Security & Ops Hardening
- [ ] **UDP DoS & Spoofing Hardening:** Stateless return-address cookie before seat reservation, per-IP packet/join rate limits, and bounded reply amplification caps in `halo-server` & `halo-directory`.
- [ ] **Operator Metrics & Controls:** Periodic logging of tick p99, active occupancy, and outbound GB/day (bandwidth cap alerting), plus admin commands (kick, map switch, maintenance lock).
- [ ] **Public Release Cutoff:** After a clean 72-hour soak test across real PSPs on separate networks, cut the first public release and unlock future version increments past `ALPHA 1.0.0`.

### Phase 5 · Post-Launch Modes & Maps
- [ ] **Objective Modes:** 3v3 **Capture the Flag** (Blood Gulch) and **King of the Hill / Oddball**.
- [ ] **Additional Halo CE MP Maps:** Sidewinder, Chill Out, Wizard, Damnation.
