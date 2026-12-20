# Phase 4 · Public internet play and 24/7 hosting

**Start with one Akamai Cloud (Linode) Nanode 1 GB in Newark, New Jersey. Budget $5/month for the VM, or $0.54 for a 72-hour trial.** Start the billing clock only when a Linux release and two testers are ready. Keep the pilot invite-only. Open the game port to everyone after the public access checks below pass.

This recommendation assumes most players are in the eastern US. Compare [Akamai's regional test endpoints](https://techdocs.akamai.com/cloud-computing/docs/how-to-choose-a-data-center) from both players' networks first. Choose the core region with the lowest delay for the slower player. Verify stock, the local rate and the included transfer in checkout.

## Hosting decision

US list prices checked December 19, 2026. Prices are in USD before tax, optional services and transfer overages.

| Plan | Monthly VM | Memory | Included transfer | When to choose it |
| --- | ---: | ---: | ---: | --- |
| [Akamai Nanode 1 GB](https://www.akamai.com/cloud/pricing/cpu) | $5 | 1 GB | 1 TB | First choice. One shared vCPU, 25 GB SSD and hourly billing at $0.0075. |
| [DigitalOcean Basic](https://www.digitalocean.com/pricing/droplets) | $4 | 512 MiB | 500 GiB | Lowest monthly price here. Try it only if a full match plus Linux and monitoring fit comfortably. |
| [DigitalOcean Basic](https://www.digitalocean.com/pricing/droplets) | $6 | 1 GiB | 1,000 GiB | Fallback if the preferred Akamai region is unavailable or has worse latency. |
| [AWS Lightsail Linux, public IPv4](https://docs.aws.amazon.com/lightsail/latest/userguide/amazon-lightsail-bundles.html) | $5 | 0.5 GB | 1 TB | Useful if the team already operates AWS. Less memory at the same price. |

Use the [included public IPv4](https://techdocs.akamai.com/cloud-computing/docs/create-a-compute-instance) and [free Cloud Firewall](https://techdocs.akamai.com/cloud-computing/docs/cloud-firewall). The PSP already accepts a numeric address. Skip a domain, load balancer, database, paid backups and reserved IP for the pilot. The address can change if the VM is replaced. A continuously running instance costs **$60/year** at the quoted base rate. The trial costs 72 × $0.0075 if deleted after three days. Keeping the same instance counts those hours toward the monthly cap.

**Cost controls.** Check the [transfer pool](https://techdocs.akamai.com/cloud-computing/docs/network-transfer-usage-and-costs) after the first hour, daily during the pilot and weekly after launch. Allowances are prorated for partial months. The provider sends alerts at 80%, 90% and 100%. Charges can continue after an alert. At 80% investigate traffic and halt expansion. At 90% restrict access to testers until the cause is resolved. [Extra egress](https://www.akamai.com/products/cpu) is typically $0.005/GB in core regions. Confirm the actual regional rate. To end the trial, preserve deployment settings, then delete the trial instance and any billable extras. [Powering it off keeps charges running](https://techdocs.akamai.com/cloud-computing/docs/billing-faqs).

## What will run

Use [halo-server](../crates/halo-server/src/main.rs) for the public match. The server owns gameplay and keeps the lobby available after a player leaves. The earlier relay still depends on a player to simulate the match.

| Available on main | Still to implement or verify |
| --- | --- |
| One 1v1 Slayer arena per process, direct IPv4, UDP 27400, three maps, no bots | Physical PSP internet tests, Linux packaging, public admission controls, monitoring and reboot recovery |
| 30 simulation ticks per second, normally 15 snapshots per second | Six-player FFA and 3v3 Team Slayer, changing network conditions during play, lag compensation and capacity measurements |
| A player exit ends the current round and reopens the seat | A persistent public lobby, recovery after server restart and player-friendly errors. Mid-match restoration is outside this pilot. |

**Traffic estimate for one arena.** A full [gameplay snapshot](../crates/halo-net/src/play.rs) is at most 1,200 bytes. Add the [14-byte envelope](../crates/halo-net/src/relay.rs) and 28 bytes for standard IPv4 and UDP headers. Multiply 1,242 bytes by 15 snapshots per second, occupied seats and active seconds. These are decimal GB for 30 days. Control traffic, retries, updates and abuse can add more. Six-player figures assume the same per-client packet budget.

| Occupancy | 4 hours/day | 24 hours/day | 24 hours/day with 25% planning margin |
| --- | ---: | ---: | ---: |
| Two players | 16 GB | 97 GB | 121 GB |
| Six players, projected | 48 GB | 290 GB | 362 GB |

One busy arena fits the advertised full-month transfer budget under these assumptions. Measure actual CPU, memory, per-tick time and outbound bytes before adding rooms. A second region or larger VM needs a separate cost decision.

## Rollout and acceptance checks

### 4A · Prepare locally before renting

- [ ] Finish a 15-kill round and a rematch on a physical PSP and a second device using the [LAN guide](dedicated-server.md). Record the build, map digest, scores and disconnect behavior.
- [ ] Build a release on an x86-64 Linux build machine with the pinned Rust toolchain using `python3 tools/dev.py server --build-only`. Verify it boots on a clean matching Linux system. Keep the Mac executable and PSP EBOOT off the server.
- [ ] Package the Linux binary, a build identifier and checksums. Supply each map's `bsp0.hpak`, `shared.hpak` and `props.hpak` privately under `packs/<map>/`. Clients need matching packs. Keep game data out of public releases and web directories.
- [ ] Exercise the [input queue](../crates/halo-server/src/round.rs) under simulated round-trip delays of 50, 100 and 200 ms, with 0%, 2% and 5% loss. Measure late inputs and missed shots. Use the [two-emulator network test](dedicated-server.md#simulate-two-different-internet-connections-on-one-mac). Dedicated clients now [measure delay during countdown](../crates/halo-sim/src/multiplayer/network.rs) and choose a 2–8 tick lead. Check jitter and changes after countdown separately.

### 4B · Run a private 72-hour cloud pilot

- [ ] Create one Nanode with Ubuntu 24.04 LTS x86-64 and an SSH key. Follow the [provider setup guide](https://techdocs.akamai.com/cloud-computing/docs/set-up-and-secure-a-compute-instance). Start with inbound traffic denied. Allow administration on TCP 22 from the operator's IP and UDP 27400 only from the testers' current public IPs. Verify the [firewall rules](https://techdocs.akamai.com/cloud-computing/docs/manage-firewall-rules) before starting the game. Keep the console available during firewall changes.
- [ ] Deploy under a dedicated unprivileged account with read-only access to the binary and packs. Use a versioned release folder and keep the last working version. Run the existing server command from the release root.

```sh
./halo-server --bind 0.0.0.0:27400 --packs ./packs --map beavercreek --limit 15
```

- [ ] Add a systemd service enabled at boot, automatic restart on failure with backoff, a restart limit and bounded journal retention. Keep metrics private. Log the build, map, occupancy, tick delays, packet loss, dropped inputs, memory and egress. Avoid retaining raw packets, permanent player identifiers or full IP logs.
- [ ] Connect from separate internet connections, for example home Wi-Fi and a phone hotspot. Both testers enter the VM's public IPv4 and port in **Multiplayer → Dedicated Server**, select **SLAYER01** and ready up. No inbound router configuration is needed on the players' networks. If an address changes, update the tester rule.
- [ ] Test normal scoring, full rooms, leaving, a replacement player and a rematch on each map. Force a process restart and a VM reboot before the soak. Verify that the arena returns automatically and clients can rejoin. Then run 72 hours with periodic real matches and an external lobby health check from an allowed source.

**Proposed pass criteria** — zero unplanned restarts, matching final scores on both devices, automatic recovery within 60 seconds of boot, no accumulating memory growth, at least 25% available RAM under load, and 99% of simulation steps below 20 ms against a 33.3 ms tick budget. Aim for under 100 ms median round-trip time on both test networks. Compare regions before buying more CPU for a latency problem.

### 4C · Open public access

The current build is for trusted networks. Keep the allowlist until the following checks pass.

- [ ] Validate return addresses before assigning a seat. Add short-lived session credentials, replay protection, bounded replies, per-source and global packet limits, admission timeouts and clear rejection reasons. Test shared household IPs with two players. Use maintained security libraries for session authentication.
- [ ] Keep movement, damage, scoring and item ownership server-controlled. Test malformed traffic, duplicate inputs, stale sessions and reconnects in a controlled test environment. Add operator controls to remove disruptive players, restrict new joins and return to invite-only mode.
- [ ] Add a protocol-aware health check, alerts for restart loops, excessive packet drops and missed tick deadlines, plus a visible client version and map mismatch message. Validate reboot and rollback before announcing the address.
- [ ] Complete [Phase 3B directory domain and DNS](multiplayer-next.md#phase-3b-directory-domain-and-dns) before distributing the first public multiplayer build. Verify that a change of directory IP works without a client update.
- [ ] Allow UDP 27450 on the directory host and the chosen game port (default UDP 27400) on each game host. Keep SSH and monitoring restricted. Publish the directory hostname, required build, available map, player limit and maintenance contact.

### 4D · Expand after six-player gameplay is ready

Run the [six-player roadmap](dedicated-online-plan.md) locally first. Repeat the delay, bandwidth, full-round and 72-hour tests with six clients for both FFA and 3v3. Confirm team spawns, friendly fire rules, assists, team scores, projectile ownership and quit handling. Keep the $5 VM if the measured targets hold. If memory is tight, price the next RAM tier. If shared CPU scheduling causes repeated tick overruns, compare another host or dedicated CPU. Do not promise multiple arenas from traffic estimates alone.

## Recovery and handoff

On a failed release, close public joins, restrict the firewall to testers, restore the previous binary **and matching packs**, restart the service and verify a two-device join. Publish the working client version before reopening. If traffic or cost spikes, return to the allowlist first and review provider usage. For a clean shutdown of the project, remove public references, preserve the private release manifest and delete billable cloud resources.

Record the region, monthly quote, commit, map digest, results, 95th percentile latency, 99th percentile tick time, peak memory, projected monthly transfer and decision to keep, move or delete the VM. No server has been purchased or deployed as part of this plan.
