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

### Current implementation

[Run the browser locally or disable discovery](dedicated-server.md#server-browser). Discovery is enabled by default. No public directory is hardcoded. The portable UDP client uses bounded storage. A single list packet holds 16 servers in 574 bytes. Query and probe requests are padded so a response fits within the size of the request.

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
Use `--master` to register a game server. Replace the example hostname with your own directory address.

```bash
./target/release/halo-server \
  --bind 0.0.0.0:27400 \
  --name "NYC SLAYER #1" \
  --region us-east \
  --map beavercreek \
  --max-players 6 \
  --master master.yourdomain.com:27450
```

- The directory records the source IPv4 address and port. A new 64-bit challenge must be answered from that endpoint for each registration. The directory never accepts a client-supplied address override.
- Heartbeats run every 15 seconds and verified listings expire after 45 seconds. A direct probe updates availability, map, mode, players, version and simulation revision before selection. The server uses the same opening rules as the room list.
- The PSP reads an IPv4 endpoint from `master.txt`. A server can resolve its configured directory hostname at startup. Public hosting, client DNS and listing access controls remain future work.

### 480×272 PSP Server Browser UI

```text
SERVER BROWSER
SERVER             REGION   MAP            PLR   PING MS
> EAST COAST       US-EAST  BATTLE CREEK   0/6        25
  PACIFIC TEAM     US-WEST  BLOOD GULCH    0/6        25
  EURO CLASSIC     EU-WEST  HANG EM HIGH   0/6    UPDATE

ALL             SLAYER          [X] JOIN LOBBY
[TRIANGLE] FILTER    [R] FAVORITE    [SQUARE] REFRESH
[SELECT] DIRECT IP   [O] BACK           127.0.0.1:27401
```

- The PSP sends a 43-byte UDP probe to each listed server. Round-trip time is green up to 80 ms, yellow up to 160 ms and red above that.
- A newer required version or an incompatible simulation revision shows `UPDATE` and prevents selection.
- Select returns to the existing IP, port and Wi-Fi profile editor.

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
- [x] Shared `HDIR` protocol and portable scan state in `crates/halo-net`.
- [x] `halo-directory` binary in the `halo-server` package with bounded listings, endpoint challenges and expiry.
- [x] Game server registration, direct probes, LAN replies, names and regions. Build and runtime switches preserve Direct IP.
- [x] PSP browser with live ping, version and map checks, favorites, region filter and Direct IP fallback.
- [x] Local PPSSPP check with three regions and a fourth direct-only server. Run `python3 tools/dev.py pair directory-check`.
- [ ] Test real PSP LAN broadcast and cross-network play. Decide on registration controls before public rollout. Track the directory domain and client DNS in [Phase 3B](#phase-3b-directory-domain-and-dns).

### Phase 3 · Online Arena Gameplay Completeness
- [x] **Real player callsigns in MP kill feed & personal kill/death banners** (fixed in `crates/halo-psp/src/hud.rs` & `crates/halo-sim/src/multiplayer/network.rs` — replaces hardcoded `Master Chief` / `Host` / `Guest` / bot names with actual Player Profile callsigns across Local Practice, Ad Hoc, and Dedicated Arena).
- [ ] **Synced Vehicles on Blood Gulch:** Add compact Warthog + Ghost state (~32 B/vehicle for up to 4 vehicles) inside `ArenaSnapshot` while staying under the `1,200 B` UDP ceiling.
- [ ] **Map Rotation & Team Switching:** Add `--rotate beavercreek,bloodgulch,hangemhigh` (auto-cycling or post-match lobby vote) and a `SWITCH TEAM` lobby button in Team Slayer.
- [ ] **AFK Auto-Kick:** Release seats after ~90s of zero input so idle players don't hold public slots.

### Phase 3B Directory domain and DNS

**Required before the first public multiplayer build.** Private tests can continue with numeric IPv4 addresses. Players should be able to find the directory after a hosting move without installing another EBOOT or editing a file.

- [ ] **3B.1 · Choose the domain.** Register a domain or use one already owned. Point a stable hostname such as `master.example.com` at the directory’s public IPv4 address with a DNS A record. Document the owner, renewal and rollback steps. The example is a placeholder.
- [ ] **3B.2 · Add portable resolution.** Keep hostname, port, timeout and retry logic in `halo-net`. Provide a non-blocking PSP resolver adapter that can be replaced on Vita and 3DS. Keep navigation and cancellation responsive while DNS is slow.
- [ ] **3B.3 · Configure discovery.** Ship the chosen hostname and UDP port `27450` as the default. Let `master.txt` override it with a hostname or numeric IPv4 and port. Preserve Direct IP and LAN discovery during DNS outages. With discovery disabled, hide the browser and send no discovery DNS queries or probes.
- [ ] **3B.4 · Handle outages and moves.** Respect DNS TTLs. Cache the last verified directory address per hostname and port for a bounded fallback period. Retry DNS after expiry and after a failed connection. Have long-running game servers re-resolve `--master` so heartbeats follow a directory move.
- [ ] **3B.5 · Prove migration and rollback.** On a physical PSP and PPSSPP on separate networks, start with no `master.txt`, discover a laptop-hosted game, confirm a live ping and join. Move the DNS record to a second directory, wait for the TTL to expire and repeat with the same clients and running game server. Switch back and verify recovery. Test a cold DNS failure, cached fallback, expired cache, manual override and discovery off. Record results before Phase 4 sign-off.

### Phase 4 · Public Launch Security & Ops Hardening
- [ ] **UDP DoS & Spoofing Hardening:** Stateless return-address cookie before seat reservation, per-IP packet/join rate limits, and bounded reply amplification caps in `halo-server` & `halo-directory`.
- [ ] **Operator Metrics & Controls:** Periodic logging of tick p99, active occupancy, and outbound GB/day (bandwidth cap alerting), plus admin commands (kick, map switch, maintenance lock).
- [ ] **Public Release Cutoff:** Complete [Phase 3B](#phase-3b-directory-domain-and-dns) and a clean 72-hour soak test across real PSPs on separate networks before cutting the first public release. Then unlock future version increments past `ALPHA 1.0.0`.

### Phase 5 · Post-Launch Modes & Maps
- [ ] **Objective Modes:** 3v3 **Capture the Flag** (Blood Gulch) and **King of the Hill / Oddball**.
- [ ] **Additional Halo CE MP Maps:** Sidewinder, Chill Out, Wizard, Damnation.
