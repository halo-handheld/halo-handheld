//! In-memory registry. Only the observed source endpoint can be advertised.
//! Unverified heartbeats cannot overwrite or evict verified records.
//! Also answers `HDIR` `VersionQuery` with the latest GitHub Release & minimum
//! required version so PSP clients get instant update notifications (notify-only).
use halo_net::{
    directory::{self as wire, Info, Message::*, Proto, ReleaseNotice, LIMIT, MAX_PACKET},
    lobby::{GameVersion, GAME_VERSION, MIN_COMPAT_VERSION},
};
use std::{
    collections::BTreeMap,
    hash::{BuildHasher, RandomState},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    process::Command,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

const RATE_WINDOW_MS: u64 = 1_000;
const RATE_MAX_PPS: u16 = 20;
const RATE_MAX_IPS: usize = 1024;
const GITHUB_COOLDOWN_UNAUTH: Duration = Duration::from_secs(60);
const GITHUB_COOLDOWN_AUTH: Duration = Duration::from_secs(15);
const GITHUB_PERIODIC: Duration = Duration::from_secs(600);

/// Extract the highest non-draft `GameVersion` from a GitHub Releases API JSON array
/// (`GET /repos/<owner>/<repo>/releases?per_page=8`), without pulling in serde/json deps.
fn parse_github_releases_json(body: &str) -> Option<GameVersion> {
    let mut best: Option<GameVersion> = None;
    let mut rest = body;
    while let Some(pos) = rest.find("\"tag_name\"") {
        let after_key = &rest[pos + "\"tag_name\"".len()..];
        let Some(colon) = after_key.find(':') else { break };
        let after_colon = after_key[colon + 1..].trim_start();
        if !after_colon.starts_with('"') {
            rest = after_colon;
            continue;
        }
        let val_start = &after_colon[1..];
        let Some(end_q) = val_start.find('"') else { break };
        let tag = &val_start[..end_q];
        // Check whether this release object is marked `"draft":true` before the next `"tag_name"`.
        let next_obj_end = val_start[end_q..]
            .find("\"tag_name\"")
            .unwrap_or(val_start.len() - end_q);
        let snippet = &val_start[end_q..end_q + next_obj_end];
        let is_draft = snippet.contains("\"draft\":true") || snippet.contains("\"draft\": true");
        if !is_draft {
            if let Some(ver) = GameVersion::parse_tag(tag) {
                best = Some(match best {
                    Some(prev) if prev >= ver => prev,
                    _ => ver,
                });
            }
        }
        rest = &val_start[end_q + 1..];
    }
    best
}

struct TrackerInner {
    latest: GameVersion,
    last_fetch: Option<Instant>,
    refresh_requested: bool,
}

#[derive(Clone)]
struct ReleaseTracker {
    state: Arc<(Mutex<TrackerInner>, Condvar)>,
    cooldown: Duration,
    enabled: bool,
}

impl ReleaseTracker {
    fn new(floor: GameVersion, github_repo: Option<String>, token: Option<String>) -> Self {
        let cooldown = if token.is_some() {
            GITHUB_COOLDOWN_AUTH
        } else {
            GITHUB_COOLDOWN_UNAUTH
        };
        let state = Arc::new((
            Mutex::new(TrackerInner {
                latest: floor,
                last_fetch: None,
                refresh_requested: github_repo.is_some(),
            }),
            Condvar::new(),
        ));
        let enabled = github_repo.is_some();
        if let Some(repo) = github_repo {
            let bg = Arc::clone(&state);
            let _ = std::thread::Builder::new()
                .name("gh-releases".into())
                .spawn(move || github_poll_loop(bg, repo, token, cooldown));
        }
        Self { state, cooldown, enabled }
    }

    fn latest(&self) -> GameVersion {
        self.state.0.lock().map(|g| g.latest).unwrap_or(GAME_VERSION)
    }

    /// Wake the background GitHub Releases poller immediately if cooldown has elapsed.
    fn trigger_if_stale(&self) {
        if !self.enabled {
            return;
        }
        if let Ok(mut g) = self.state.0.lock() {
            let stale = g
                .last_fetch
                .is_none_or(|t| t.elapsed() >= self.cooldown);
            if stale && !g.refresh_requested {
                g.refresh_requested = true;
                self.state.1.notify_one();
            }
        }
    }
}

fn fetch_github_latest(repo: &str, token: Option<&str>) -> Option<GameVersion> {
    let url = format!("https://api.github.com/repos/{repo}/releases?per_page=8");
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fsSL",
        "--max-time",
        "4",
        "-H",
        "Accept: application/vnd.github+json",
        "-H",
        "User-Agent: halo-handheld-directory",
    ]);
    if let Some(tok) = token {
        cmd.arg("-H").arg(format!("Authorization: Bearer {tok}"));
    }
    cmd.arg(&url);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let body = String::from_utf8_lossy(&out.stdout);
    parse_github_releases_json(&body)
}

fn github_poll_loop(
    state: Arc<(Mutex<TrackerInner>, Condvar)>,
    repo: String,
    token: Option<String>,
    cooldown: Duration,
) {
    loop {
        {
            let Ok(mut g) = state.0.lock() else { return };
            if !g.refresh_requested {
                let wait = g
                    .last_fetch
                    .map(|t| GITHUB_PERIODIC.saturating_sub(t.elapsed()))
                    .unwrap_or(Duration::ZERO);
                if !wait.is_zero() {
                    let (ng, _) = state.1.wait_timeout(g, wait).unwrap_or_else(|e| e.into_inner());
                    g = ng;
                }
            }
            if let Some(last) = g.last_fetch {
                if last.elapsed() < cooldown {
                    g.refresh_requested = false;
                    continue;
                }
            }
            g.refresh_requested = false;
            g.last_fetch = Some(Instant::now());
        }
        if let Some(ver) = fetch_github_latest(&repo, token.as_deref()) {
            if let Ok(mut g) = state.0.lock() {
                if ver > g.latest {
                    let mut vbuf = [0u8; 20];
                    println!(
                        "Detected new GitHub Release for {repo}: {}",
                        ver.format_str(&mut vbuf)
                    );
                    g.latest = ver;
                }
            }
        }
    }
}

struct Registry {
    live: BTreeMap<SocketAddrV4, (Proto, u64, Info)>,
    pending: BTreeMap<SocketAddrV4, (Proto, u64, u64, Info)>,
    rates: BTreeMap<Ipv4Addr, (u64, u16)>,
    secret: Option<Vec<u8>>,
    tracker: ReleaseTracker,
    random: RandomState,
    sequence: u64,
}
impl Default for Registry {
    fn default() -> Self {
        Self {
            live: BTreeMap::new(),
            pending: BTreeMap::new(),
            rates: BTreeMap::new(),
            secret: None,
            tracker: ReleaseTracker::new(GAME_VERSION, None, None),
            random: RandomState::default(),
            sequence: 0,
        }
    }
}
impl Registry {
    fn with_config(secret: Option<Vec<u8>>, tracker: ReleaseTracker) -> Self {
        Self {
            secret: secret.filter(|s| !s.is_empty()),
            tracker,
            ..Self::default()
        }
    }

    #[cfg(test)]
    fn with_secret(secret: Option<Vec<u8>>) -> Self {
        Self::with_config(secret, ReleaseTracker::new(GAME_VERSION, None, None))
    }

    /// Compute the `ReleaseNotice` tailored to the querying client's directory protocol:
    /// - `HDIR\x01` (`<= BETA 1.0.1`): while any `V1` server is still online, reports the `V1`
    ///   minimum (so players see a non-blocking `NEW VERSION BETA 1.1.0 OUT!` banner and can still
    ///   play on `1.0.1` servers); once all `V1` servers retire, automatically switches `minimum`
    ///   to the `V2` minimum (`UPDATE REQUIRED: BETA 1.1.0`).
    /// - `HDIR\x02` (`>= BETA 1.1.0`): reports the `V2` minimum and latest release.
    fn release_notice_for(&self, proto: Proto) -> ReleaseNotice {
        let v2_min = self
            .live
            .values()
            .filter(|(p, _, _)| *p == Proto::V2)
            .map(|(_, _, info)| info.minimum)
            .min();
        match proto {
            Proto::V1 => {
                let v1_min = self
                    .live
                    .values()
                    .filter(|(p, _, _)| *p == Proto::V1)
                    .map(|(_, _, info)| info.minimum)
                    .min();
                let minimum = v1_min.or(v2_min).unwrap_or(MIN_COMPAT_VERSION);
                let latest = self
                    .tracker
                    .latest()
                    .max(v2_min.unwrap_or(minimum))
                    .max(minimum);
                ReleaseNotice { latest, minimum }
            }
            Proto::V2 => {
                let minimum = v2_min.unwrap_or(MIN_COMPAT_VERSION);
                let latest = self.tracker.latest().max(minimum);
                ReleaseNotice { latest, minimum }
            }
        }
    }

    fn allow_ip(&mut self, now: u64, ip: Ipv4Addr) -> bool {
        if let Some((start, count)) = self.rates.get_mut(&ip) {
            if now.saturating_sub(*start) >= RATE_WINDOW_MS {
                *start = now;
                *count = 1;
                return true;
            }
            if *count >= RATE_MAX_PPS {
                return false;
            }
            *count += 1;
            return true;
        }
        if self.rates.len() >= RATE_MAX_IPS {
            self.rates.retain(|_, (start, _)| now.saturating_sub(*start) < RATE_WINDOW_MS);
            if self.rates.len() >= RATE_MAX_IPS {
                return false;
            }
        }
        self.rates.insert(ip, (now, 1));
        true
    }

    fn expire(&mut self, now: u64) {
        self.live.retain(|_, (_, t, _)| now - *t < 45_000);
        self.pending.retain(|_, (_, t, _, _)| now - *t < 4_000);
        self.rates.retain(|_, (start, _)| now.saturating_sub(*start) < RATE_WINDOW_MS * 2);
    }

    fn receive<'a>(
        &mut self,
        now: u64,
        source: SocketAddrV4,
        packet: &[u8],
        out: &'a mut [u8; MAX_PACKET],
    ) -> Option<&'a [u8]> {
        if !wire::valid(source) || !self.allow_ip(now, *source.ip()) {
            return None;
        }
        self.expire(now);
        let (proto, id, msg) = wire::decode_any(packet)?;
        match msg {
            Register(info)
                if !self.pending.contains_key(&source)
                    && (self.live.contains_key(&source)
                        || (self.live.len() < LIMIT && self.pending.len() < 4 * LIMIT)) =>
            {
                self.sequence = self.sequence.wrapping_add(1);
                let token = self.random.hash_one((source, self.sequence, now));
                self.pending.insert(source, (proto, now, token, info));
                Some(wire::encode_proto(out, proto, token, Challenge))
            }
            Ack => {
                let &(pending_proto, _, token, info) = self.pending.get(&source)?;
                if pending_proto != proto {
                    return None;
                }
                let expected = match self.secret.as_deref() {
                    Some(sec) => wire::sign_challenge(token, sec),
                    None => token,
                };
                if expected == id {
                    self.pending.remove(&source);
                    if self.live.len() < LIMIT || self.live.contains_key(&source) {
                        let prev = self.live.insert(source, (proto, now, info));
                        if prev.is_none_or(|(p, _, _)| p != proto) {
                            let tag = if proto == Proto::V1 { "v1" } else { "v2" };
                            println!("Listed {} ({tag}) at {source}", info.title());
                        }
                    }
                }
                None
            }
            Query => {
                self.tracker.trigger_if_stale();
                match proto {
                    Proto::V2 => Some(wire::encode_list_proto(
                        out,
                        Proto::V2,
                        id,
                        self.live
                            .iter()
                            .filter(|(_, (p, _, _))| *p == Proto::V2)
                            .map(|(&addr, &(_, _, info))| (addr, info)),
                    )),
                    // Dual-stack rollout for BETA 1.0.0 / 1.0.1 clients:
                    // 1) List every live `V1` server first (fully joinable & prioritized in Quick Join).
                    // 2) Follow with classic-map/mode `V2` servers (shown dimmed with gold `UPDATE`
                    //    so players never think the directory is offline during or after cutover).
                    Proto::V1 => {
                        let v1_rows = self
                            .live
                            .iter()
                            .filter(|(_, (p, _, _))| *p == Proto::V1)
                            .map(|(&addr, &(_, _, info))| (addr, info));
                        let v2_upgrade_rows = self
                            .live
                            .iter()
                            .filter(|(_, (p, _, info))| *p == Proto::V2 && info.v1_representable())
                            .map(|(&addr, &(_, _, info))| (addr, info));
                        Some(wire::encode_list_proto(
                            out,
                            Proto::V1,
                            id,
                            v1_rows.chain(v2_upgrade_rows),
                        ))
                    }
                }
            }
            VersionQuery => {
                self.tracker.trigger_if_stale();
                Some(wire::encode_proto(
                    out,
                    proto,
                    id,
                    VersionReply(self.release_notice_for(proto)),
                ))
            }
            _ => None,
        }
    }
}

fn main() -> Result<(), String> {
    let mut bind = "127.0.0.1:27450".to_owned();
    let mut secret = std::env::var("HALO_DIRECTORY_SECRET")
        .ok()
        .map(|s| s.trim().as_bytes().to_vec())
        .filter(|s| !s.is_empty());
    let mut github_repo = std::env::var("HALO_GITHUB_REPO")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let github_token = std::env::var("GITHUB_TOKEN")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let mut latest_floor = GAME_VERSION;
    let mut args = std::env::args().skip(1);
    let mut enabled =
        wire::ENABLED && !std::env::var("HALO_DISCOVERY").is_ok_and(|v| wire::disabled(&v));
    while let Some(k) = args.next() {
        match k.as_str() {
            "--bind" => bind = args.next().ok_or("Missing --bind IP:PORT")?,
            "--secret" => {
                let s = args.next().ok_or("Missing --secret TOKEN")?;
                secret = (!s.trim().is_empty()).then(|| s.trim().as_bytes().to_vec());
            }
            "--github-repo" => {
                let r = args.next().ok_or("Missing --github-repo OWNER/REPO")?;
                github_repo = (!r.trim().is_empty()).then(|| r.trim().to_owned());
            }
            "--latest-version" => {
                let v = args.next().ok_or("Missing --latest-version VERSION")?;
                latest_floor = GameVersion::parse_tag(&v)
                    .ok_or("Invalid --latest-version (use e.g. ALPHA:1.1.0 or alpha-v1.1.0)")?;
            }
            "--no-discovery" => enabled = false,
            _ => {
                return Err(
                    "Usage: halo-directory [--bind IP:PORT] [--secret TOKEN] [--github-repo OWNER/REPO] [--latest-version VER] [--no-discovery]"
                        .into(),
                )
            }
        }
    }
    if !enabled {
        println!("Discovery disabled");
        return Ok(());
    }
    let address: SocketAddrV4 = bind.parse().map_err(|_| "Expected IPv4:PORT")?;
    let socket = UdpSocket::bind(address).map_err(|e| e.to_string())?;
    socket
        .set_read_timeout(Some(Duration::from_secs(1)))
        .map_err(|e| e.to_string())?;
    let mut vbuf = [0u8; 20];
    println!(
        "Directory listening {address} (auth={} rate_limit={}pps/ip github={} floor={})",
        if secret.is_some() { "required" } else { "open" },
        RATE_MAX_PPS,
        github_repo.as_deref().unwrap_or("off"),
        latest_floor.format_str(&mut vbuf),
    );
    let tracker = ReleaseTracker::new(latest_floor, github_repo, github_token);
    let mut registry = Registry::with_config(secret, tracker);
    let origin = Instant::now();
    let mut buf = [0; MAX_PACKET + 1];
    let mut out = [0; MAX_PACKET];
    loop {
        let result = socket.recv_from(&mut buf);
        let now = origin.elapsed().as_millis() as u64;
        match result {
            Ok((n, SocketAddr::V4(src))) => {
                if let Some(bytes) = registry.receive(now, src, &buf[..n], &mut out) {
                    let _ = socket.send_to(bytes, src);
                }
            }
            Ok(_) => (),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::BrokenPipe
                ) =>
            {
                registry.expire(now)
            }
            Err(e) => {
                eprintln!("Directory recv_from transient error (continuing): {e}");
                registry.expire(now);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halo_net::lobby::*;
    #[test]
    fn source_challenge_expiry_and_refresh() {
        let mut r = Registry::default();
        let a = "127.0.0.1:27400".parse().unwrap();
        let b = "127.0.0.1:27401".parse().unwrap();
        let info = Info {
            name: *b"COVENANT FIREFIGHT  ",
            region: 0,
            map: Map::BattleCreek,
            players: 1,
            capacity: 2,
            mode: pack_format::campaign::MpMode::SlayerFfa,
            variant: pack_format::campaign::MpVariant::Classic,
            playing: false,
            open: true,
            minimum: GAME_VERSION,
            simulation: SIMULATION_REVISION,
            locked: false,
        };
        let mut tx = [0; MAX_PACKET];
        let mut rx = [0; MAX_PACKET];
        let mut register = [0; MAX_PACKET];
        let reg = wire::encode(&mut register, 0, Register(info));
        let (id, Challenge) = wire::decode(r.receive(0, a, reg, &mut rx).unwrap()).unwrap() else {
            panic!()
        };
        r.receive(1, b, wire::encode(&mut tx, id, Ack), &mut rx);
        r.receive(1, a, wire::encode(&mut tx, !id, Ack), &mut rx);
        assert!(r.live.is_empty());
        r.receive(2, a, wire::encode(&mut tx, id, Ack), &mut rx);
        let reply = r
            .receive(3, b, wire::encode(&mut tx, 456, Query), &mut rx)
            .unwrap();
        let Some((456, List(bytes))) = wire::decode(reply) else {
            panic!()
        };
        assert!(wire::entries(bytes).eq([(a, info)]));
        let (fresh, Challenge) = wire::decode(r.receive(15000, a, reg, &mut rx).unwrap()).unwrap()
        else {
            panic!()
        };
        r.receive(15001, a, wire::encode(&mut tx, id, Ack), &mut rx);
        assert_eq!(r.live[&a].1, 2);
        r.receive(15002, a, wire::encode(&mut tx, fresh, Ack), &mut rx);
        r.expire(60001);
        assert_eq!(r.live.len(), 1);
        r.expire(60002);
        assert!(r.live.is_empty());
        r.receive(60003, a, reg, &mut rx);
        r.expire(64003);
        assert!(r.pending.is_empty());
    }

    #[test]
    fn registration_secret_blocks_unauthorized_servers_and_rate_limits_floods() {
        let secret = b"super-secret-token";
        let mut r = Registry::with_secret(Some(secret.to_vec()));
        let srv = "127.0.0.1:27400".parse().unwrap();
        let client = "127.0.0.2:50000".parse().unwrap();
        let info = Info {
            name: *b"PROTECTED           ",
            region: 1,
            map: Map::BloodGulch,
            players: 0,
            capacity: 6,
            mode: pack_format::campaign::MpMode::TeamSlayer,
            variant: pack_format::campaign::MpVariant::Classic,
            playing: false,
            open: true,
            minimum: GAME_VERSION,
            simulation: SIMULATION_REVISION,
            locked: false,
        };
        let mut tx = [0; MAX_PACKET];
        let mut rx = [0; MAX_PACKET];
        let mut reg_buf = [0; MAX_PACKET];
        let reg = wire::encode(&mut reg_buf, 0, Register(info));

        let (token, Challenge) = wire::decode(r.receive(10, srv, reg, &mut rx).unwrap()).unwrap()
        else {
            panic!()
        };
        // Unsigned ack and wrong-secret ack must be rejected.
        r.receive(11, srv, wire::encode(&mut tx, token, Ack), &mut rx);
        r.receive(12, srv, wire::encode(&mut tx, wire::sign_challenge(token, b"wrong"), Ack), &mut rx);
        assert!(r.live.is_empty());

        // Correctly signed ack registers the server.
        let sig = wire::sign_challenge(token, secret);
        r.receive(13, srv, wire::encode(&mut tx, sig, Ack), &mut rx);
        assert_eq!(r.live.len(), 1);

        // Per-IP rate limiter caps queries at RATE_MAX_PPS within 1 second.
        let mut allowed = 0;
        for i in 0..(RATE_MAX_PPS as u64 + 10) {
            if r.receive(100 + i, client, wire::encode(&mut tx, i, Query), &mut rx).is_some() {
                allowed += 1;
            }
        }
        assert_eq!(allowed, RATE_MAX_PPS);
        // After the 1-second window resets, queries succeed again.
        assert!(r.receive(1200, client, wire::encode(&mut tx, 999, Query), &mut rx).is_some());
    }

    #[test]
    fn github_releases_parser_and_version_query_reply() {
        let sample = r#"[
            {"tag_name":"beta-v9.3.0","draft":true,"prerelease":true},
            {"tag_name":"beta-v9.2.0","draft":false,"prerelease":true},
            {"tag_name":"beta-v9.1.0","draft":false,"prerelease":true}
        ]"#;
        let parsed = parse_github_releases_json(sample).unwrap();
        assert_eq!(
            parsed,
            GameVersion { phase: ReleasePhase::Beta, major: 9, minor: 2, patch: 0 }
        );
        let tracker = ReleaseTracker::new(parsed, None, None);
        let mut r = Registry::with_config(None, tracker);
        let client = "127.0.0.2:50000".parse().unwrap();
        let mut tx = [0; MAX_PACKET];
        let mut rx = [0; MAX_PACKET];
        let reply = r
            .receive(10, client, wire::encode(&mut tx, 777, VersionQuery), &mut rx)
            .unwrap();
        let Some((777, VersionReply(notice))) = wire::decode(reply) else {
            panic!("expected VersionReply");
        };
        assert_eq!(notice.latest, parsed);
        assert_eq!(notice.minimum, MIN_COMPAT_VERSION);
    }

    #[test]
    fn dual_stack_v1_and_v2_rollout_keeps_legacy_clients_online_with_update_notice() {
        let v1_ver = GameVersion { phase: ReleasePhase::Beta, major: 1, minor: 0, patch: 0 };
        let v2_ver = GameVersion { phase: ReleasePhase::Beta, major: 1, minor: 1, patch: 0 };
        let tracker = ReleaseTracker::new(v2_ver, None, None);
        let mut r = Registry::with_config(None, tracker);

        let srv_v1 = "198.51.100.10:27400".parse().unwrap();
        let srv_v2_pvp = "198.51.100.10:27401".parse().unwrap();
        let srv_v2_ff = "198.51.100.10:27404".parse().unwrap();
        let client_v1 = "203.0.113.5:50001".parse().unwrap();
        let client_v2 = "203.0.113.6:50002".parse().unwrap();

        let info_v1 = Info {
            name: *b"LOBBY WITH BOTS     ",
            region: 1,
            map: Map::BloodGulch,
            players: 3,
            capacity: 8,
            mode: pack_format::campaign::MpMode::TeamSlayer,
            variant: pack_format::campaign::MpVariant::Classic,
            playing: true,
            open: true,
            minimum: v1_ver,
            simulation: 21,
            locked: false,
        };
        let info_v2_pvp = Info {
            name: *b"TEAM SLAYER 4V4     ",
            region: 1,
            map: Map::ChillOut,
            players: 2,
            capacity: 8,
            mode: pack_format::campaign::MpMode::TeamSlayer,
            variant: pack_format::campaign::MpVariant::Classic,
            playing: false,
            open: true,
            minimum: v2_ver,
            simulation: SIMULATION_REVISION,
            locked: false,
        };
        let info_v2_ff = Info {
            name: *b"COVENANT FIREFIGHT  ",
            region: 1,
            map: Map::FirefightHalo,
            players: 1,
            capacity: 4,
            mode: pack_format::campaign::MpMode::Firefight,
            variant: pack_format::campaign::MpVariant::Classic,
            playing: true,
            open: true,
            minimum: v2_ver,
            simulation: SIMULATION_REVISION,
            locked: false,
        };

        let mut tx = [0; MAX_PACKET];
        let mut rx = [0; MAX_PACKET];
        let mut reg = [0; MAX_PACKET];

        // Register legacy 1.0.1 (HDIR v1) server.
        let p = wire::encode_proto(&mut reg, Proto::V1, 0, Register(info_v1));
        let (Proto::V1, tok1, Challenge) =
            wire::decode_any(r.receive(10, srv_v1, p, &mut rx).unwrap()).unwrap()
        else {
            panic!("expected V1 challenge");
        };
        r.receive(11, srv_v1, wire::encode_proto(&mut tx, Proto::V1, tok1, Ack), &mut rx);

        // Register two 1.1.0 (HDIR v2) servers: classic PvP + Firefight.
        for (idx, (addr, info)) in [(srv_v2_pvp, info_v2_pvp), (srv_v2_ff, info_v2_ff)].into_iter().enumerate() {
            let p = wire::encode(&mut reg, 0, Register(info));
            let (Proto::V2, tok, Challenge) =
                wire::decode_any(r.receive(20 + idx as u64 * 2, addr, p, &mut rx).unwrap()).unwrap()
            else {
                panic!("expected V2 challenge");
            };
            r.receive(21 + idx as u64 * 2, addr, wire::encode(&mut tx, tok, Ack), &mut rx);
        }

        // 1) Legacy 1.0.1 client Query: gets V1 server first (joinable), then classic V2 server
        //    (shows gold UPDATE badge), and skips Firefight so 1.0.1 never rejects the List packet.
        let q1 = wire::encode_proto(&mut tx, Proto::V1, 101, Query);
        let reply1 = r.receive(30, client_v1, q1, &mut rx).unwrap();
        let Some((Proto::V1, 101, List(bytes1))) = wire::decode_any(reply1) else {
            panic!("expected V1 List reply");
        };
        let rows1: Vec<_> = wire::entries_v1(bytes1).collect();
        assert_eq!(rows1.len(), 2);
        assert_eq!(rows1[0].0, srv_v1);
        assert_eq!(rows1[0].1.minimum, v1_ver);
        assert_eq!(rows1[1].0, srv_v2_pvp);
        assert_eq!(rows1[1].1.minimum, v2_ver);

        // 2) Legacy 1.0.1 client VersionQuery while V1 server is alive: non-blocking notice!
        let vq1 = wire::encode_proto(&mut tx, Proto::V1, 102, VersionQuery);
        let vr1 = r.receive(31, client_v1, vq1, &mut rx).unwrap();
        let Some((Proto::V1, 102, VersionReply(notice1))) = wire::decode_any(vr1) else {
            panic!("expected V1 VersionReply");
        };
        assert_eq!(notice1.latest, v2_ver);
        assert_eq!(notice1.minimum, v1_ver);

        // 3) 1.1.0 client Query: sees ONLY V2 servers (including COVENANT FIREFIGHT).
        let q2 = wire::encode(&mut tx, 201, Query);
        let reply2 = r.receive(32, client_v2, q2, &mut rx).unwrap();
        let Some((Proto::V2, 201, List(bytes2))) = wire::decode_any(reply2) else {
            panic!("expected V2 List reply");
        };
        let rows2: Vec<_> = wire::entries(bytes2).collect();
        assert_eq!(rows2.len(), 2);
        assert_eq!(rows2[0].0, srv_v2_pvp);
        assert_eq!(rows2[1].0, srv_v2_ff);

        // 4) Once V1 server retires (expires) while V2 servers stay fresh, V1 client automatically
        //    switches to `UPDATE REQUIRED: BETA 1.1.0` and still sees classic V2 rows (`UPDATE`).
        for (idx, (addr, info)) in [(srv_v2_pvp, info_v2_pvp), (srv_v2_ff, info_v2_ff)].into_iter().enumerate() {
            let p = wire::encode(&mut reg, 0, Register(info));
            let (Proto::V2, tok, Challenge) =
                wire::decode_any(r.receive(30_000 + idx as u64 * 2, addr, p, &mut rx).unwrap()).unwrap()
            else {
                panic!();
            };
            r.receive(30_001 + idx as u64 * 2, addr, wire::encode(&mut tx, tok, Ack), &mut rx);
        }
        let vq_after = wire::encode_proto(&mut tx, Proto::V1, 103, VersionQuery);
        let vr_after = r.receive(50_000, client_v1, vq_after, &mut rx).unwrap();
        let Some((Proto::V1, 103, VersionReply(notice_after))) = wire::decode_any(vr_after) else {
            panic!("expected V1 VersionReply after V1 retirement");
        };
        assert_eq!(notice_after.latest, v2_ver);
        assert_eq!(notice_after.minimum, v2_ver);

        let q_after = wire::encode_proto(&mut tx, Proto::V1, 104, Query);
        let reply_after = r.receive(50_001, client_v1, q_after, &mut rx).unwrap();
        let Some((Proto::V1, 104, List(bytes_after))) = wire::decode_any(reply_after) else {
            panic!("expected V1 List reply after V1 retirement");
        };
        let rows_after: Vec<_> = wire::entries_v1(bytes_after).collect();
        assert_eq!(rows_after.len(), 1);
        assert_eq!(rows_after[0].0, srv_v2_pvp);
        assert_eq!(rows_after[0].1.minimum, v2_ver);
    }
}
