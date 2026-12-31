//! Persistent 2..=6 player LAN/dedicated arena server.
//! The relay envelope is used for discovery and framing only.
//! Clients can never send packets directly to one another.
#[cfg(test)]
mod match_check;
mod round;
mod advertise;
use advertise::Advertiser;
use halo_net::directory;
use halo_net::{
    lobby::{
        protocol::{self, Admission},
        *,
    },
    play::{self, MAX_PLAYERS},
    relay::*,
};
use halo_sim::{multiplayer::Duel, World};
use pack_format::{
    campaign::{mission_by_id, MpMode, PlayerProfile},
    slayer,
};
use round::{Round, Step};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};
const ID: u32 = 0x53525652;
const ROOM: [u8; 8] = *b"SLAYER01";
const CONTROL_RATE_WINDOW_MS: u32 = 1_000;
const CONTROL_RATE_MAX_PPS: u16 = 30;
const CONTROL_RATE_MAX_IPS: usize = 1024;
const CHAT_COOLDOWN_MS: u32 = 2_000;
const BANLIST_POLL_MS: u32 = 1_000;
const KICK_COOLDOWN_MS: u32 = 60_000;
const DEFAULT_AUTO_START_MS: u32 = 25_000;
// No AFK kick while waiting in the lobby; AFK enforcement runs only once the round begins (`round.rs`).
const DEFAULT_LOBBY_AFK_MS: u32 = 0;

struct BanList {
    path: Option<PathBuf>,
    ips: BTreeSet<IpAddr>,
    stamp: Option<(Option<SystemTime>, u64)>,
    last_check_ms: u32,
}

impl BanList {
    #[cfg(test)]
    fn disabled() -> Self {
        Self {
            path: None,
            ips: BTreeSet::new(),
            stamp: None,
            last_check_ms: 0,
        }
    }

    fn from_path(path: Option<PathBuf>) -> Self {
        let mut bl = Self {
            path,
            ips: BTreeSet::new(),
            stamp: None,
            last_check_ms: 0,
        };
        let _ = bl.reload_now();
        bl
    }

    fn parse(contents: &str) -> BTreeSet<IpAddr> {
        let mut out = BTreeSet::new();
        for raw in contents.lines() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Ok(ip) = line.parse::<IpAddr>() {
                out.insert(ip);
            }
        }
        out
    }

    fn reload_now(&mut self) -> bool {
        let Some(path) = self.path.as_ref() else {
            return false;
        };
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let changed = !self.ips.is_empty() || self.stamp.is_some();
                self.ips.clear();
                self.stamp = None;
                if changed {
                    println!("[BAN] banlist removed ({}) — cleared active bans", path.display());
                }
                return changed;
            }
            Err(e) => {
                eprintln!("[BAN] failed to stat {}: {e}", path.display());
                return false;
            }
        };
        let new_stamp = Some((meta.modified().ok(), meta.len()));
        if new_stamp == self.stamp {
            return false;
        }
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let parsed = Self::parse(&text);
                let changed = parsed != self.ips || self.stamp.is_none();
                self.ips = parsed;
                self.stamp = new_stamp;
                if changed {
                    println!("[BAN] loaded {} IP(s) from {}", self.ips.len(), path.display());
                }
                changed
            }
            Err(e) => {
                eprintln!("[BAN] failed to read {}: {e}", path.display());
                false
            }
        }
    }

    fn maybe_reload(&mut self, now: u32) -> bool {
        if self.path.is_none() || now.wrapping_sub(self.last_check_ms) < BANLIST_POLL_MS {
            return false;
        }
        self.last_check_ms = now;
        self.reload_now()
    }

    fn is_banned(&self, ip: IpAddr) -> bool {
        self.ips.contains(&ip)
    }
}

struct Client {
    id: u32,
    addr: SocketAddr,
    admission: Admission<u32>,
    lobby: Lobby,
    last: u32,
    lobby_active_ms: u32,
    last_chat_ms: u32,
    // Admission clears the lobby profile on Leave and timeout. Keep the
    // accepted identity until this client slot is actually released.
    joined: Option<PlayerProfile>,
    team: u8,
    wants_warmup: bool,
}
fn send(socket: &UdpSocket, to: SocketAddr, msg: ServerMsg<'_>) {
    let mut buf = [0; MAX_FRAME];
    if let Some(bytes) = encode_server(&msg, &mut buf) {
        let _ = socket.send_to(bytes, to);
    }
}
impl Client {
    fn data(&self, socket: &UdpSocket, bytes: &[u8]) {
        send(
            socket,
            self.addr,
            ServerMsg::Data {
                src_id: ID,
                dst_id: self.id,
                payload: bytes,
            },
        );
    }
    fn reply(&self, socket: &UdpSocket, pkt: protocol::Packet) {
        let mut buf = [0; protocol::MAX_PACKET];
        if let Ok(bytes) = pkt.encode(&mut buf) {
            self.data(socket, bytes)
        }
    }

    fn cancel_midmatch_join(&mut self, socket: &UdpSocket) {
        self.lobby.cancel_load(self.lobby.revision());
        let _ = self.lobby.set_ready(Seat::Guest, self.lobby.revision(), false);
        if let Ok(pkt) = self.admission.snapshot(&self.lobby) {
            self.reply(socket, pkt);
        }
    }
}

/// Default seed bot count when `--seed-bots` is enabled without an explicit count:
/// populates 5 bot slots excluding the 1st human player (6 total = 3v3 / 6p FFA in an 8p lobby,
/// swapping out 1-for-1 as humans join until 6+ humans make it 100% PvP).
const DEFAULT_SEED_BOTS: usize = 5;

/// Transparent bot identities (`SARGE [BOT]`, `CABOOSE [BOT]`, ...) rendered cleanly via
/// `PlayerProfile::service_tag = "BOT"` on every client without breaking wire compatibility.
const SEED_BOT_ROSTER: [(&[u8], u8, u8, u8); 7] = [
    (b"SARGE", 0, 0, 0),   // Red, Mark V, Gold visor
    (b"CABOOSE", 1, 1, 1), // Blue, EVA, Silver visor
    (b"TUCKER", 4, 2, 2),  // Cyan, CQB, Cyan visor
    (b"CHURCH", 5, 3, 1),  // Cobalt, Recon, Silver visor
    (b"SIMMONS", 6, 4, 3), // Maroon, Hayabusa, Crimson visor
    (b"GRIF", 2, 5, 0),    // Orange/Gold, Rogue, Gold visor
    (b"DONUT", 7, 6, 4),   // Pink, Scout, Emerald visor
];

fn seed_bot_profile(idx: usize, team: u8, is_team: bool) -> PlayerProfile {
    let (name, ffa_color, helmet, visor) = SEED_BOT_ROSTER[idx % SEED_BOT_ROSTER.len()];
    let color = if is_team { team & 1 } else { ffa_color };
    let mut p = PlayerProfile::from_bytes(name, color);
    p.helmet = helmet;
    p.visor_color = visor;
    p.service_tag = pack_format::campaign::sanitize_service_tag(b"BOT");
    p
}

#[derive(Clone, Copy)]
struct Launch {
    /// Active seats loaded into the round (humans + any `--seed-bots` seats; `1` for solo Warmup).
    count: usize,
    /// Unscored Warmup round (`count` may be 1) instead of a Live match.
    warmup: bool,
    team_mask: u8,
    /// Bitmask of AI seed-bot seats present at round launch.
    bot_mask: u8,
    slots: [Option<usize>; MAX_PLAYERS],
    tickets: [Option<LoadTicket>; MAX_PLAYERS],
}

#[derive(Clone, Copy)]
struct ActiveVote {
    options: [u8; 3],
    votes: [u8; MAX_PLAYERS],
    started_ms: u32,
    duration_ms: u32,
    last_sent_sec: u8,
}

impl ActiveVote {
    fn new(playlist: &[Map], start_idx: usize, now: u32) -> Option<Self> {
        if playlist.len() < 2 {
            return None;
        }
        // `MapVoteState` displays up to 3 choices on the 480x272 screen; slide the
        // window across the full `playlist` starting at `start_idx` so every map
        // rotates into the vote and option 0 stays the scheduled tie-break map.
        let mut options = [u8::MAX; 3];
        let count = options.len().min(playlist.len());
        let start = start_idx % playlist.len();
        for i in 0..count {
            options[i] = playlist[(start + i) % playlist.len()] as u8;
        }
        Some(Self {
            options,
            votes: [u8::MAX; MAX_PLAYERS],
            started_ms: now,
            duration_ms: 15_000,
            last_sent_sec: u8::MAX,
        })
    }

    fn option_count(&self) -> usize {
        self.options.iter().take_while(|&&id| id != u8::MAX).count()
    }

    fn state_for(&self, slot: usize, seconds_left: u8) -> MapVoteState {
        let mut counts = [0u8; 3];
        for &v in &self.votes {
            if (v as usize) < 3 {
                counts[v as usize] = counts[v as usize].saturating_add(1);
            }
        }
        let my_vote = self.votes.get(slot).copied().unwrap_or(u8::MAX);
        MapVoteState {
            options: self.options,
            counts,
            my_vote,
            seconds_left,
        }
    }
}

struct Arena {
    // Opt-in private lobby. `None` (the default) keeps the server public. Never logged or echoed.
    password: Option<Vec<u8>>,
    advertiser: Option<Advertiser>,
    socket: UdpSocket,
    clients: [Option<Client>; MAX_PLAYERS],
    max_players: usize,
    last_discovery: Option<(SocketAddr, u32)>,
    manifest: Manifest,
    rules: Rules,
    seed: u32,
    countdown_ms: u32,
    auto_start_ms: u32,
    countdown_started: Option<u32>,
    countdown_fast: bool,
    lobby_afk_ms: u32,
    /// Number of ready AI Spartan seed bots excluding the 1st human (`0` = disabled; e.g. `5` => 6 total).
    seed_bots: usize,
    required_version: GameVersion,
    loading: bool,
    loading_slots: [Option<usize>; MAX_PLAYERS],
    loading_count: usize,
    /// Warmup Arena: the first ready human starts an unscored, always-joinable Warmup round.
    warmup_enabled: bool,
    /// The current load will start a Warmup round (not a classic all-ready Live launch).
    loading_warmup: bool,
    /// A Warmup round is running (joins never cancel its countdown).
    warmup_active: bool,
    /// Warmup -> Live countdown shown to clients through the roster (`0` = none).
    warmup_countdown_secs: u8,
    /// Broadcast chat lines still to be fanned out to round clients as `Body::Chat`.
    round_chat_out: Vec<LobbyChat>,
    round_seats: [Option<usize>; MAX_PLAYERS],
    seat_profiles: [PlayerProfile; MAX_PLAYERS],
    roster_resends: [u8; MAX_PLAYERS],
    last_roster_resend_ms: u32,
    last_winner: u8,
    last_kills: [u16; MAX_PLAYERS],
    carnage_seq: u32,
    last_carnage: Option<CarnageStats>,
    chat_seq: u32,
    chat_history: [Option<LobbyChat>; LOBBY_CHAT_HISTORY],
    vote: Option<ActiveVote>,
    kick_votes: [u8; MAX_PLAYERS],
    kick_bans: BTreeMap<IpAddr, u32>,
    control_rates: BTreeMap<IpAddr, (u32, u16)>,
    banlist: BanList,
}

fn ip_tag(ip: IpAddr) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    let bytes: &[u8] = match ip {
        IpAddr::V4(v4) => &v4.octets(),
        IpAddr::V6(v6) => &v6.octets(),
    };
    for &b in bytes {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

impl Arena {
    /// Fresh per-client admission; carries the private-lobby password when one is configured.
    fn new_admission(&self) -> Admission<u32> {
        let admission = Admission::new(self.manifest, self.seed).with_required_version(self.required_version);
        match self.password.as_deref() {
            Some(password) => admission.with_password(password),
            None => admission,
        }
    }

    fn allow_control_ip(&mut self, now: u32, ip: IpAddr) -> bool {
        if let Some((start, count)) = self.control_rates.get_mut(&ip) {
            if now.wrapping_sub(*start) >= CONTROL_RATE_WINDOW_MS {
                *start = now;
                *count = 1;
                return true;
            }
            if *count >= CONTROL_RATE_MAX_PPS {
                return false;
            }
            *count += 1;
            return true;
        }
        if self.control_rates.len() >= CONTROL_RATE_MAX_IPS {
            self.control_rates
                .retain(|_, (start, _)| now.wrapping_sub(*start) < CONTROL_RATE_WINDOW_MS);
            if self.control_rates.len() >= CONTROL_RATE_MAX_IPS {
                return false;
            }
        }
        self.control_rates.insert(ip, (now, 1));
        true
    }

    fn occupied_count(&self) -> usize {
        self.clients[..self.max_players].iter().flatten().count()
    }

    /// Target total active combatants (humans + seed bots) when at least 1 human is in the room.
    /// With `seed_bots = 5` in an 8-player lobby, populates 5 bots excluding the 1st human (6 total),
    /// swapping 1-for-1 as humans join until 6+ humans make the match 100% PvP.
    fn seed_target_count(&self) -> usize {
        if self.seed_bots == 0 {
            0
        } else {
            (1 + self.seed_bots).min(self.max_players)
        }
    }

    fn desired_seed_bots(&self, humans: usize) -> usize {
        if self.seed_bots == 0 || humans == 0 {
            0
        } else {
            self.seed_target_count().saturating_sub(humans)
        }
    }

    fn lobby_team_counts(&self, exclude_slot: Option<usize>) -> (usize, usize) {
        let mut red = 0usize;
        let mut blue = 0usize;
        for (slot, entry) in self.clients[..self.max_players].iter().enumerate() {
            if Some(slot) == exclude_slot {
                continue;
            }
            let Some(c) = entry.as_ref().filter(|c| c.joined.is_some() && c.lobby.has_guest()) else {
                continue;
            };
            if c.team == 1 {
                blue += 1;
            } else {
                red += 1;
            }
        }
        (red, blue)
    }

    fn balanced_team_for_join(&self, exclude_slot: usize) -> u8 {
        if !self.rules.mode.is_team() {
            return 0;
        }
        let (red, blue) = self.lobby_team_counts(Some(exclude_slot));
        if red <= blue { 0 } else { 1 }
    }

    fn balanced_team_for_jip(&self, exclude_slot: usize, g: &Round<'_>) -> u8 {
        if !self.rules.mode.is_team() {
            return 0;
        }
        let mut red = 0usize;
        let mut blue = 0usize;
        let active_n = g.player_count().min(self.max_players);
        let hmask = g.human_mask();
        let tmask = g.team_mask();
        for s in 0..active_n {
            if (hmask & (1 << s)) == 0 {
                continue;
            }
            if (tmask & (1 << s)) != 0 {
                blue += 1;
            } else {
                red += 1;
            }
        }
        for (slot, entry) in self.clients[..self.max_players].iter().enumerate() {
            if slot == exclude_slot || self.round_seats.contains(&Some(slot)) {
                continue;
            }
            let Some(c) = entry.as_ref().filter(|c| c.joined.is_some() && c.lobby.has_guest()) else {
                continue;
            };
            if c.team == 1 {
                blue += 1;
            } else {
                red += 1;
            }
        }
        if red <= blue { 0 } else { 1 }
    }

    fn lobby_teams_balanced(&self) -> bool {
        if !self.rules.mode.is_team() {
            return true;
        }
        let (mut red, mut blue) = self.lobby_team_counts(None);
        let bots = self.desired_seed_bots(red + blue);
        for _ in 0..bots {
            if red <= blue {
                red += 1;
            } else {
                blue += 1;
            }
        }
        red >= 1 && blue >= 1 && red.abs_diff(blue) <= 1
    }

    // A round can also evict a player internally after input loss or AFK.
    // Release the client exactly once without dropping the round seat twice.
    fn release_client(&mut self, slot: usize) -> bool {
        if slot >= self.max_players {
            return false;
        }
        let Some(dropped) = self.clients[slot].take() else {
            return false;
        };
        self.roster_resends[slot] = 0;
        self.kick_votes[slot] = u8::MAX;
        for kv in &mut self.kick_votes {
            if *kv == slot as u8 {
                *kv = u8::MAX;
            }
        }
        if let Some(vote) = &mut self.vote {
            if vote.votes[slot] != u8::MAX {
                vote.votes[slot] = u8::MAX;
                vote.last_sent_sec = u8::MAX;
            }
        }
        if let Some(profile) = dropped.joined {
            let active = self.clients[..self.max_players]
                .iter()
                .filter(|c| c.as_ref().is_some_and(|c| c.joined.is_some()))
                .count();
            println!(
                "[STATS] leave seat={} active={}/{} client={:08x} name=\"{}\"",
                slot + 1,
                active,
                self.max_players,
                ip_tag(dropped.addr.ip()),
                profile.as_str()
            );
        }
        true
    }

    fn pick_unused_seed_bot_profile(&self, fallback_idx: usize, team: u8) -> PlayerProfile {
        let is_team = self.rules.mode.is_team();
        let chosen = (0..SEED_BOT_ROSTER.len())
            .find(|&idx| {
                let candidate = SEED_BOT_ROSTER[idx].0;
                !self.seat_profiles[..self.max_players]
                    .iter()
                    .any(|p| p.as_str().as_bytes() == candidate && p.service_tag_str() == "BOT")
            })
            .unwrap_or(fallback_idx);
        seed_bot_profile(chosen, team, is_team)
    }

    fn disconnect(&mut self, slot: usize, game: Option<&mut Round<'_>>) {
        if !self.release_client(slot) {
            return;
        }
        self.countdown_started = None;
        self.countdown_fast = false;
        if let Some(g) = game {
            if let Some(r) = self.round_seats.iter().position(|&s| s == Some(slot)) {
                self.round_seats[r] = None;
                let keep_going = g.drop_seat(r);
                if keep_going {
                    if (g.bot_mask() & (1 << r)) != 0 {
                        let bteam = ((g.team_mask() >> r) & 1) as u8;
                        self.seat_profiles[r] = self.pick_unused_seed_bot_profile(r, bteam);
                        self.broadcast_live_roster(g, 0);
                        println!(
                            "Left seat {} mid-match (replaced by bot). {} humans / {} active remain — match continues.",
                            r + 1,
                            g.human_count(),
                            g.active_count(),
                        );
                    } else {
                        println!(
                            "Left seat {} mid-match. {} players remain — match continues.",
                            r + 1,
                            g.active_count()
                        );
                    }
                    return;
                }
                self.last_winner = u8::MAX;
                self.last_kills = [0; MAX_PLAYERS];
                println!(
                    "Left seat {}. Not enough players remain — stopping round.",
                    r + 1
                );
                self.reset();
            } else {
                println!(
                    "Waiting join-in-progress client left (slot {}). Active match continues.",
                    slot + 1
                );
            }
        } else if (self.loading && self.loading_slots[..self.loading_count].contains(&Some(slot)))
            || self.round_seats.contains(&Some(slot))
        {
            self.last_winner = u8::MAX;
            self.last_kills = [0; MAX_PLAYERS];
            println!("Left seat {} during match launch — cancelling.", slot + 1);
            self.reset();
        } else {
            self.last_winner = u8::MAX;
            self.last_kills = [0; MAX_PLAYERS];
            println!("Left seat {}. Arena remains online.", slot + 1);
            // Preserve remaining players' Ready states and any unrelated active load.
            // `countdown_started` was already cleared above so countdown re-evaluates cleanly.
        }
    }

    fn reset(&mut self) {
        self.countdown_started = None;
        self.countdown_fast = false;
        self.loading = false;
        self.loading_warmup = false;
        self.warmup_active = false;
        self.warmup_countdown_secs = 0;
        self.round_chat_out.clear();
        self.loading_slots = [None; MAX_PLAYERS];
        self.loading_count = 0;
        self.round_seats = [None; MAX_PLAYERS];
        self.roster_resends = [0; MAX_PLAYERS];
        for c in self.clients[..self.max_players].iter_mut().flatten() {
            c.wants_warmup = false;
            c.lobby.cancel_load(c.lobby.revision());
            for seat in [Seat::Host, Seat::Guest] {
                let _ = c.lobby.set_ready(seat, c.lobby.revision(), false);
            }
        }
    }

    fn build_roster_for(
        &self,
        target_slot: usize,
        countdown_secs: u8,
    ) -> (ArenaRoster, PlayerProfile, bool) {
        let mut roster = ArenaRoster {
            count: 0,
            max_players: self.max_players as u8,
            local_seat: 0,
            ready_mask: 0,
            team_mask: 0,
            slots: [PlayerProfile::DEFAULT; MAX_PLAYERS],
            last_winner: self.last_winner,
            last_kills: self.last_kills,
            countdown_secs,
            in_progress: false,
            warmup: self.warmup_enabled && self.seed_bots == 0 && self.vote.is_none(),
        };
        let mut first_other = None;
        let mut others_ready = true;
        let mut red_cnt = 0usize;
        let mut blue_cnt = 0usize;
        for (slot, entry) in self.clients[..self.max_players].iter().enumerate() {
            let Some(c) = entry.as_ref().filter(|c| c.lobby.has_guest()) else {
                continue;
            };
            let idx = roster.count as usize;
            let prof = c.lobby.profile(Seat::Guest);
            roster.slots[idx] = prof;
            if c.lobby.is_ready(Seat::Guest) {
                roster.ready_mask |= 1 << idx;
            }
            if self.rules.mode.is_team() {
                if c.team == 1 {
                    roster.team_mask |= 1 << idx;
                    blue_cnt += 1;
                } else {
                    red_cnt += 1;
                }
            }
            if slot == target_slot {
                roster.local_seat = idx as u8;
            } else {
                if first_other.is_none() {
                    first_other = Some(prof);
                }
                if !c.lobby.is_ready(Seat::Guest) {
                    others_ready = false;
                }
            }
            roster.count += 1;
        }
        // Populate ready AI seed bots transparently (`SARGE [BOT]`, etc.) so a solo human sees
        // all bots already READY and is the only player not ready yet!
        let bots_needed = self.desired_seed_bots(roster.count as usize);
        let is_team = self.rules.mode.is_team();
        for b_idx in 0..bots_needed {
            let idx = roster.count as usize;
            if idx >= self.max_players {
                break;
            }
            let bteam = if is_team {
                if red_cnt <= blue_cnt {
                    red_cnt += 1;
                    0
                } else {
                    blue_cnt += 1;
                    1
                }
            } else {
                0
            };
            let prof = seed_bot_profile(b_idx, bteam, is_team);
            roster.slots[idx] = prof;
            roster.ready_mask |= 1 << idx;
            if is_team && bteam == 1 {
                roster.team_mask |= 1 << idx;
            }
            if first_other.is_none() {
                first_other = Some(prof);
            }
            roster.count += 1;
        }
        let other_ready = (roster.count >= 2 || self.rules.mode.is_firefight()) && others_ready;
        (roster, first_other.unwrap_or(self.manifest.profile), other_ready)
    }

    fn build_jip_roster_for(
        &self,
        target_slot: usize,
        g: &Round<'_>,
    ) -> (ArenaRoster, PlayerProfile) {
        let mut count = g.player_count().min(self.max_players);
        let mut slots = self.seat_profiles;
        let mut ready_mask = g.human_mask() | g.bot_mask();
        let mut team_mask = g.team_mask();
        let mut local_idx = count.saturating_sub(1);
        let bot_mask = g.bot_mask();
        let human_mask = g.human_mask();
        let mut claimed_mask: u8 = 0;

        // Include ALL waiting lobby joiners (not only `target_slot`) so everyone in the room
        // sees the real player count, names, ready flags, and balanced team prefixes.
        for (slot, entry) in self.clients[..self.max_players].iter().enumerate() {
            if self.round_seats.contains(&Some(slot)) {
                continue;
            }
            let Some(c) = entry.as_ref().filter(|c| c.lobby.has_guest() && (slot == target_slot || c.joined.is_some())) else {
                continue;
            };
            let idx = (0..count)
                .find(|&s| {
                    (bot_mask & (1 << s)) != 0
                        && (claimed_mask & (1 << s)) == 0
                        && (!self.rules.mode.is_team() || ((team_mask >> s) & 1) == (c.team & 1))
                })
                .or_else(|| {
                    (0..count).find(|&s| (bot_mask & (1 << s)) != 0 && (claimed_mask & (1 << s)) == 0)
                })
                .or_else(|| {
                    (0..count).find(|&s| (human_mask & (1 << s)) == 0 && (claimed_mask & (1 << s)) == 0)
                })
                .unwrap_or_else(|| {
                    if count < self.max_players {
                        let next = count;
                        count += 1;
                        next
                    } else {
                        count.saturating_sub(1)
                    }
                });
            claimed_mask |= 1 << idx;
            slots[idx] = c.lobby.profile(Seat::Guest);
            if c.lobby.is_ready(Seat::Guest) {
                ready_mask |= 1 << idx;
            } else {
                ready_mask &= !(1 << idx);
            }
            if self.rules.mode.is_team() && c.team == 1 {
                team_mask |= 1 << idx;
            } else {
                team_mask &= !(1 << idx);
            }
            if slot == target_slot {
                local_idx = idx;
            }
        }
        let mask = ((1u16 << count) - 1) as u8;
        let roster = ArenaRoster {
            count: count as u8,
            max_players: self.max_players as u8,
            local_seat: local_idx as u8,
            ready_mask: ready_mask & mask,
            team_mask: team_mask & mask,
            slots,
            last_winner: u8::MAX,
            last_kills: [0; MAX_PLAYERS],
            countdown_secs: if g.is_warmup() { self.warmup_countdown_secs } else { 0 },
            in_progress: true,
            warmup: g.is_warmup(),
        };
        let host_prof = (0..count)
            .find(|&i| i != local_idx)
            .map_or(self.manifest.profile, |i| slots[i]);
        (roster, host_prof)
    }

    fn build_live_roster_for(&self, round_seat: usize, g: &Round<'_>) -> ArenaRoster {
        let count = g.player_count().min(self.max_players).max(1);
        let mask = ((1u16 << count) - 1) as u8;
        ArenaRoster {
            count: count as u8,
            max_players: self.max_players as u8,
            local_seat: (round_seat.min(count - 1)) as u8,
            ready_mask: (g.human_mask() | g.bot_mask()) & mask,
            team_mask: g.team_mask() & mask,
            slots: self.seat_profiles,
            last_winner: u8::MAX,
            last_kills: [0; MAX_PLAYERS],
            countdown_secs: if g.is_warmup() { self.warmup_countdown_secs } else { 0 },
            in_progress: true,
            warmup: g.is_warmup(),
        }
    }

    fn broadcast_live_roster(&mut self, g: &Round<'_>, now: u32) {
        self.last_roster_resend_ms = now;
        for r in 0..g.player_count() {
            let Some(slot) = self.round_seats[r] else {
                continue;
            };
            let roster = self.build_live_roster_for(r, g);
            if let Some(c) = self.clients[slot].as_mut() {
                c.lobby.set_arena_roster(Some(roster));
                if let Ok(pkt) = c.admission.live_roster_packet(&c.lobby) {
                    c.reply(&self.socket, pkt);
                }
                self.roster_resends[slot] = 2;
            }
        }
    }

    fn join(&mut self, id: u32, addr: SocketAddr, now: u32, locked: bool) {
        if self.is_ip_blocked(now, addr.ip()) {
            return;
        }
        let existing = self.clients[..self.max_players]
            .iter()
            .position(|c| c.as_ref().is_some_and(|c| c.id == id && c.addr == addr));
        if existing.is_none() {
            if locked || self.loading {
                return send(
                    &self.socket,
                    addr,
                    ServerMsg::Error {
                        code: ERR_ROOM_FULL,
                    },
                );
            }
            if id == ID || id == 0 {
                return send(
                    &self.socket,
                    addr,
                    ServerMsg::Error {
                        code: ERR_BAD_REQUEST,
                    },
                );
            }
            // If a player crashed/cancelled with a dropped Leave packet and quickly reconnects
            // from the exact same NAT address with a fresh `client_id`, evict the stale ghost
            // lobby slot instead of rejecting them with `ERR_BAD_REQUEST`.
            if let Some(stale) = self.clients[..self.max_players].iter().position(|c| {
                c.as_ref().is_some_and(|c| {
                    c.addr == addr
                        && c.id != id
                        && (c.joined.is_none() || now.wrapping_sub(c.last) >= 2_500)
                })
            }) {
                if !self.round_seats.contains(&Some(stale)) {
                    println!(
                        "Replacing stale ghost slot {} for quick reconnect from {addr}.",
                        stale + 1
                    );
                    self.disconnect(stale, None);
                }
            }
            if self.clients[..self.max_players]
                .iter()
                .flatten()
                .any(|c| c.id == id || c.addr == addr)
            {
                return send(
                    &self.socket,
                    addr,
                    ServerMsg::Error {
                        code: ERR_BAD_REQUEST,
                    },
                );
            }
            let Some(i) = self.clients[..self.max_players].iter().position(Option::is_none) else {
                return send(
                    &self.socket,
                    addr,
                    ServerMsg::Error {
                        code: ERR_ROOM_FULL,
                    },
                );
            };
            self.seed = self.seed.wrapping_add(1).max(1);
            // Warmup is always joinable: a newcomer never cancels an in-flight warmup countdown.
            if !self.warmup_active && self.countdown_started.take().is_some() {
                self.countdown_fast = false;
                println!("Lobby countdown cancelled — new player joined.");
            }
            let mut lobby = Lobby::new();
            lobby.apply_rules(Seat::Host, self.rules).unwrap();
            self.clients[i] = Some(Client {
                id,
                addr,
                lobby,
                admission: self.new_admission(),
                last: now,
                lobby_active_ms: now,
                last_chat_ms: now.wrapping_sub(CHAT_COOLDOWN_MS),
                joined: None,
                team: 0,
                wants_warmup: false,
            });
            println!("Reserved seat {}/{}", i + 1, self.max_players);
        }
        let mut peers = [PeerEntry::default(); MAX_PEERS];
        peers[0] = PeerEntry {
            client_id: ID,
            name: *b"DEDICATED       ",
        };
        send(
            &self.socket,
            addr,
            ServerMsg::RoomOk {
                client_id: id,
                code: ROOM,
                peer_count: 1,
                peers,
            },
        );
    }

    fn broadcast_lobby_chat(&mut self, msg: LobbyChat) {
        for slot in &mut self.chat_history {
            if slot.is_none() {
                *slot = Some(msg);
                break;
            }
        }
        if !self.chat_history.iter().flatten().any(|m| m.seq == msg.seq) {
            self.chat_history.rotate_left(1);
            self.chat_history[LOBBY_CHAT_HISTORY - 1] = Some(msg);
        }
        // One history ring, two transports: lobby-state clients get `Message::Chat`, clients
        // inside a round get `Body::Chat` (queued here, drained by `pump_round_chat`).
        if self.round_seats.iter().any(Option::is_some) {
            if self.round_chat_out.len() >= 16 {
                self.round_chat_out.remove(0);
            }
            self.round_chat_out.push(msg);
        }
        for (slot, entry) in self.clients[..self.max_players].iter_mut().enumerate() {
            if self.round_seats.contains(&Some(slot)) {
                continue;
            }
            let Some(c) = entry.as_mut().filter(|c| c.joined.is_some() && c.lobby.has_guest()) else {
                continue;
            };
            c.lobby.push_chat(msg);
            if let Ok(pkt) = c.admission.chat_packet(&c.lobby, msg) {
                c.reply(&self.socket, pkt);
            }
        }
    }

    /// Bridge in-round chat both ways: `Body::ChatSend` from round clients joins the shared
    /// history/lobby fan-out, and every queued broadcast line goes out to round clients as `Body::Chat`.
    fn pump_round_chat(&mut self, g: &mut Round<'_>, now: u32) {
        let incoming = g.take_chat();
        for r in 0..MAX_PLAYERS {
            let (Some(chat), Some(slot)) = (incoming[r], self.round_seats[r]) else { continue };
            let Some(c) = self.clients[slot].as_mut() else { continue };
            if !chat.valid() || now.wrapping_sub(c.last_chat_ms) < CHAT_COOLDOWN_MS {
                continue;
            }
            c.last_chat_ms = now;
            let sender = c.lobby.profile(Seat::Guest);
            self.chat_seq = self.chat_seq.wrapping_add(1).max(1);
            let entry = LobbyChat::from_profile(self.chat_seq, sender, chat);
            println!("[CHAT] {}: {}", entry.sender_str(), entry.text_str());
            self.broadcast_lobby_chat(entry);
        }
        for msg in core::mem::take(&mut self.round_chat_out) {
            let packets = g.chat_packets(msg);
            for r in 0..g.player_count() {
                let Some(pkt) = packets[r] else { continue };
                let Some(slot) = self.round_seats[r] else { continue };
                let Some(c) = self.clients[slot].as_ref() else { continue };
                let Some(t) = g.tickets[r] else { continue };
                let mut buf = [0; play::MAX_BYTES];
                if let Some(bytes) = pkt.encode(t, &mut buf) {
                    c.data(&self.socket, bytes);
                }
            }
        }
    }

    /// Warmup countdown / Warmup -> Live transition. Mirrors the lobby timing: every human ready
    /// -> `countdown_ms` (5 s default), otherwise the 25 s auto-start. Needs >= 2 humans and
    /// balanced teams; joins never cancel it. At zero the round flips to Live once every human seat
    /// has answered at least one ping (otherwise it holds on `1`).
    fn warmup_tick(&mut self, now: u32, g: &mut Round<'_>) {
        if !g.is_warmup() {
            return;
        }
        let hmask = g.human_mask();
        let (mut humans, mut ready) = (0usize, 0usize);
        for r in 0..g.player_count() {
            if (hmask & (1 << r)) == 0 {
                continue;
            }
            humans += 1;
            let seat_ready = self.round_seats[r]
                .and_then(|slot| self.clients[slot].as_ref())
                .is_some_and(|c| c.lobby.is_ready(Seat::Guest));
            ready += usize::from(seat_ready);
        }
        let balanced = !self.rules.mode.is_team() || g.humans_balanced();
        let (mut secs, mut go) = (0u8, false);
        if humans >= 2 && balanced {
            let all_ready = ready == humans;
            let (window, fast) = if all_ready { (self.countdown_ms, true) } else { (self.auto_start_ms, false) };
            if window == 0 {
                go = all_ready;
                if !go {
                    self.countdown_started = None;
                    self.countdown_fast = false;
                }
            } else {
                let started = match (self.countdown_started, self.countdown_fast) {
                    (Some(t), f) if f == fast => t,
                    // Auto-start -> everyone ready: shrink the remaining time to the fast window.
                    (Some(t), false) => {
                        let rem_ms = self.auto_start_ms.saturating_sub(now.wrapping_sub(t));
                        if rem_ms <= self.countdown_ms { now.wrapping_sub(self.countdown_ms - rem_ms) } else { now }
                    }
                    _ => now,
                };
                if self.countdown_started.is_none() {
                    println!("Warmup countdown started for {humans} players ({}s)...", window.div_ceil(1000));
                }
                self.countdown_started = Some(started);
                self.countdown_fast = fast;
                let elapsed = now.wrapping_sub(started);
                if elapsed >= window {
                    go = true;
                } else {
                    secs = (window - elapsed).div_ceil(1000).clamp(1, 60) as u8;
                }
            }
        } else if self.countdown_started.take().is_some() {
            self.countdown_fast = false;
            println!("Warmup countdown cancelled.");
        }
        if go {
            secs = 1;
            let nonce = now.wrapping_add(self.seed);
            if g.begin_live(nonce) {
                println!("Warmup over — {humans} players go Live (epoch {}).", g.epoch());
                println!(
                    "[STATS] match_start map={:?} mode={:?} players={}",
                    self.rules.map,
                    self.rules.mode,
                    g.player_count()
                );
                self.countdown_started = None;
                self.countdown_fast = false;
                self.warmup_active = false;
                self.warmup_countdown_secs = 0;
                self.broadcast_live_roster(g, now);
                return;
            }
        }
        if secs != self.warmup_countdown_secs {
            self.warmup_countdown_secs = secs;
            self.broadcast_live_roster(g, now);
        }
    }

    fn is_ip_blocked(&mut self, now: u32, ip: IpAddr) -> bool {
        if self.banlist.is_banned(ip) {
            return true;
        }
        if let Some(&kicked_at) = self.kick_bans.get(&ip) {
            if now.wrapping_sub(kicked_at) < KICK_COOLDOWN_MS {
                return true;
            }
            self.kick_bans.remove(&ip);
        }
        false
    }

    fn broadcast_system_chat(&mut self, text: &str) {
        let Some(ct) = ChatText::from_str(text) else {
            return;
        };
        self.chat_seq = self.chat_seq.wrapping_add(1).max(1);
        let sys_prof = PlayerProfile::from_bytes(b"SERVER", 3);
        let entry = LobbyChat::from_profile(self.chat_seq, sys_prof, ct);
        self.broadcast_lobby_chat(entry);
    }

    fn handle_kick_vote(&mut self, voter_slot: usize, target_roster_seat: u8, now: u32, game: Option<&mut Round<'_>>) {
        if game.is_some() || self.loading {
            return;
        }
        // Map roster seat (0..active) back to server client slot (matching build_roster_for order).
        let mut active_slots = [0usize; MAX_PLAYERS];
        let mut active_count = 0usize;
        for (idx, entry) in self.clients[..self.max_players].iter().enumerate() {
            if entry.as_ref().is_some_and(|c| c.joined.is_some() && c.lobby.has_guest()) {
                active_slots[active_count] = idx;
                active_count += 1;
            }
        }
        if active_count < 3 || (target_roster_seat as usize) >= active_count {
            return;
        }
        let target_slot = active_slots[target_roster_seat as usize];
        if target_slot == voter_slot {
            return;
        }
        self.kick_votes[voter_slot] = target_slot as u8;
        let votes = active_slots[..active_count]
            .iter()
            .filter(|&&s| self.kick_votes[s] == target_slot as u8)
            .count();
        let needed = active_count / 2 + 1;
        let (target_name, target_ip) = {
            let Some(tc) = self.clients[target_slot].as_ref() else { return };
            (tc.lobby.profile(Seat::Guest).as_str().to_owned(), tc.addr.ip())
        };
        if votes >= needed {
            println!(
                "[VOTE] kicking seat={} name=\"{}\" ({votes}/{needed} votes) tag={:08x}",
                target_slot + 1,
                target_name,
                ip_tag(target_ip),
            );
            self.kick_bans.insert(target_ip, now);
            self.disconnect(target_slot, None);
            let msg = format!("{target_name} WAS KICKED");
            self.broadcast_system_chat(&msg);
        } else {
            let msg = format!("KICK {target_name}? ({votes}/{needed})");
            self.broadcast_system_chat(&msg);
        }
    }

    fn kick_banned(&mut self, mut game: Option<&mut Round<'_>>) {
        for slot in 0..self.max_players {
            let banned_addr = self.clients[slot]
                .as_ref()
                .filter(|c| self.banlist.is_banned(c.addr.ip()))
                .map(|c| c.addr);
            if let Some(addr) = banned_addr {
                println!(
                    "[BAN] kicking connected banned client seat={} tag={:08x}",
                    slot + 1,
                    ip_tag(addr.ip())
                );
                self.disconnect(slot, game.as_deref_mut());
            }
        }
    }

    fn receive(&mut self, now: u32, mut game: Option<&mut Round<'_>>) -> io::Result<()> {
        let playing = game.is_some();
        if self.banlist.maybe_reload(now) {
            self.kick_banned(game.as_deref_mut());
        }
        self.heartbeat(now, playing, game.as_deref().is_some_and(|g| g.accepts_jip()));
        let mut buf = [0; MAX_FRAME + 1];
        for _ in 0..192 {
            let (n, addr) = match self.socket.recv_from(&mut buf) {
                Ok(pair) => pair,
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionRefused
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::Interrupted
                            | io::ErrorKind::BrokenPipe
                    ) =>
                {
                    continue
                }
                Err(e) => {
                    eprintln!("Arena recv_from transient error (continuing): {e}");
                    break;
                }
            };
            if n > MAX_FRAME || self.is_ip_blocked(now, addr.ip()) {
                continue;
            }
            if buf[..n].starts_with(b"HDIR") {
                if self.allow_control_ip(now, addr.ip()) {
                    self.discovery_reply(now, addr, &buf[..n], playing, game.as_deref().is_some_and(|g| g.accepts_jip()));
                }
                continue;
            }
            let Some(msg) = decode_client(&buf[..n]) else {
                continue;
            };
            match msg {
                ClientMsg::ListRooms { .. } => {
                    if !self.allow_control_ip(now, addr.ip()) {
                        continue;
                    }
                    let mut rooms = [RoomEntry::default(); MAX_ROOMS];
                    let occupied = self.occupied_count();
                    let map_str = match self.rules.map {
                        Map::BattleCreek => "BATTLE CREEK",
                        Map::BloodGulch => "BLOOD GULCH",
                        Map::HangEmHigh => "HANG EM HIGH",
                        Map::ChillOut => "CHILL OUT",
                        Map::Wizard => "WIZARD",
                        Map::Damnation => "DAMNATION",
                        Map::Sidewinder => "SIDEWINDER",
                        Map::FirefightHalo => "HALO",
                        Map::FirefightSpark => "343 SPARK",
                    };
                    let text = format!("{occupied}/{} {map_str}", self.max_players);
                    let mut label = [0u8; 16];
                    let bytes = text.as_bytes();
                    let len = bytes.len().min(label.len());
                    label[..len].copy_from_slice(&bytes[..len]);
                    rooms[0] = RoomEntry {
                        code: ROOM,
                        host_id: ID,
                        host_name: label,
                    };
                    let jip_open = game.as_deref().is_some_and(|g| g.accepts_jip());
                    let open = self.has_open_seat(playing, jip_open, occupied);
                    let count = usize::from(open);
                    if self.last_discovery.map_or(true, |(prev, t)| {
                        now.wrapping_sub(t) >= if prev == addr { 30_000 } else { 500 }
                    }) {
                        println!(
                            "Room list request from {addr}, rooms={count} ({occupied}/{}{})",
                            self.max_players,
                            if jip_open { " JIP" } else { "" }
                        );
                        self.last_discovery = Some((addr, now));
                    }
                    send(&self.socket, addr, ServerMsg::RoomList { count, rooms });
                }
                ClientMsg::JoinRoom {
                    client_id, code, ..
                } if code == ROOM => {
                    if !self.allow_control_ip(now, addr.ip()) {
                        continue;
                    }
                    let locked = match game.as_deref() {
                        Some(g) => !g.accepts_jip(),
                        None => self.loading,
                    };
                    self.join(client_id, addr, now, locked);
                }
                ClientMsg::Data {
                    src_id,
                    dst_id: ID,
                    payload,
                } => {
                    let Some(slot) = self.clients[..self.max_players].iter().position(|s| {
                        s.as_ref()
                            .is_some_and(|c| c.id == src_id && c.addr == addr)
                    }) else {
                        continue;
                    };
                    if play::Packet::is_game(payload) {
                        if let Some(g) = game.as_deref_mut() {
                            if let Some(r) = self.round_seats.iter().position(|&s| s == Some(slot))
                            {
                                let Some(c) = self.clients[slot].as_ref() else { continue };
                                if let Some(t) = g.tickets[r] {
                                    if c.lobby
                                        .load_status()
                                        .is_some_and(|s| s.confirmed && s.ticket == t)
                                    {
                                        if let Some(reply) = g.receive(r, payload, now) {
                                            let mut buf = [0; play::MAX_BYTES];
                                            if let Some(data) = reply.encode(t, &mut buf) {
                                                c.data(&self.socket, data);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        let Some(c) = self.clients[slot].as_mut() else { continue };
                        let prev_ready = c.lobby.is_ready(Seat::Guest);
                        if let Ok(reply) = c.admission.receive(&mut c.lobby, src_id, now, payload) {
                            if let Some(ref pkt) = reply {
                                match pkt.message {
                                    protocol::Message::Reject(reason) => {
                                        let code = match reason {
                                            protocol::Refusal::Full => "E201",
                                            protocol::Refusal::Closed => "E202",
                                            protocol::Refusal::Simulation => "E203",
                                            protocol::Refusal::Map => "E204",
                                            protocol::Refusal::UnsupportedRules => "E205",
                                            protocol::Refusal::Password => "E210",
                                        };
                                        println!(
                                            "Rejected seat {} from {}: {code} {:?} (map={:?} srv_digest={:08x})",
                                            slot + 1,
                                            c.addr,
                                            reason,
                                            self.rules.map,
                                            self.manifest.maps[self.rules.map]
                                        );
                                    }
                                    protocol::Message::RejectVersion { required, revision } => {
                                        let mut vbuf = [0u8; 20];
                                        let req = required.format_str(&mut vbuf);
                                        println!(
                                            "Rejected seat {} from {}: E206 VersionMismatch (required={req} srv_sim={revision})",
                                            slot + 1,
                                            c.addr
                                        );
                                    }
                                    _ => {}
                                }
                            }
                            // Process a protocol leave before the vote tally and
                            // before a reconnect can reuse the same endpoint.
                            if c.joined.is_some() && !c.lobby.has_guest() {
                                self.disconnect(slot, game.as_deref_mut());
                                continue;
                            }
                            let just_joined = c.joined.is_none() && c.lobby.has_guest();
                            let req_team = c.lobby.take_team_request();
                            let req_vote = c.lobby.take_vote_request();
                            let req_kick = c.lobby.take_kick_request();
                            let req_warmup = c.lobby.take_warmup_request();
                            let req_chat = c.lobby.take_chat_request();
                            if !c.lobby.is_ready(Seat::Guest) {
                                c.wants_warmup = false;
                            } else if req_warmup && self.warmup_enabled {
                                c.wants_warmup = true;
                            }
                            if c.lobby.has_guest() {
                                c.last = now;
                                if just_joined {
                                    c.joined = Some(c.lobby.profile(Seat::Guest));
                                }
                            }
                            if just_joined
                                || c.lobby.is_ready(Seat::Guest) != prev_ready
                                || req_team.is_some()
                                || req_vote.is_some()
                                || req_kick.is_some()
                                || req_chat.is_some()
                            {
                                c.lobby_active_ms = now;
                            }
                            if just_joined {
                                {
                                    let (name, tag) = {
                                        let Some(c) = self.clients[slot].as_ref() else { continue };
                                        (
                                            c.lobby.profile(Seat::Guest).as_str().to_owned(),
                                            ip_tag(c.addr.ip()),
                                        )
                                    };
                                    let active = self.clients[..self.max_players]
                                        .iter()
                                        .filter(|c| c.as_ref().is_some_and(|c| c.joined.is_some()))
                                        .count();
                                    println!(
                                        "[STATS] join seat={} active={}/{} client={:08x} name=\"{}\"",
                                        slot + 1,
                                        active,
                                        self.max_players,
                                        tag,
                                        name
                                    );
                                }
                                if let Some(g) = game.as_deref() {
                                    // Assign balanced team for waiting JIP joiners and never auto-ready.
                                    let assigned_team = self.balanced_team_for_jip(slot, g);
                                    if let Some(c) = self.clients[slot].as_mut() {
                                        c.team = assigned_team;
                                    }
                                    let (roster, host_prof) = self.build_jip_roster_for(slot, g);
                                    let Some(c) = self.clients[slot].as_mut() else { continue };
                                    c.lobby.set_arena_roster(Some(roster));
                                    c.lobby.set_profile(Seat::Host, host_prof);
                                    let _ = c.lobby.set_ready(Seat::Host, c.lobby.revision(), true);
                                    if let Ok(pkt) = c.admission.snapshot(&c.lobby) {
                                        c.reply(&self.socket, pkt);
                                    }
                                    for msg in self.chat_history.iter().copied().flatten() {
                                        c.lobby.push_chat(msg);
                                        if let Ok(pkt) = c.admission.chat_packet(&c.lobby, msg) {
                                            c.reply(&self.socket, pkt);
                                        }
                                    }
                                } else if !self.loading {
                                    let assigned_team = self.balanced_team_for_join(slot);
                                    if let Some(c) = self.clients[slot].as_mut() { c.team = assigned_team; }
                                    // Never auto-ready joiners in Warmup: players click JOIN WARMUP themselves.
                                    self.countdown_started = None;
                                    self.countdown_fast = false;
                                    let (roster, other_prof, other_ready) =
                                        self.build_roster_for(slot, 0);
                                    let Some(c) = self.clients[slot].as_mut() else { continue };
                                    c.lobby.set_arena_roster(Some(roster));
                                    c.lobby.set_profile(Seat::Host, other_prof);
                                    let _ = c
                                        .lobby
                                        .set_ready(Seat::Host, c.lobby.revision(), other_ready);
                                    if let Ok(pkt) = c.admission.snapshot(&c.lobby) {
                                        c.reply(&self.socket, pkt);
                                    }
                                    for msg in self.chat_history.iter().copied().flatten() {
                                        c.lobby.push_chat(msg);
                                        if let Ok(pkt) = c.admission.chat_packet(&c.lobby, msg) {
                                            c.reply(&self.socket, pkt);
                                        }
                                    }
                                } else if let Some(pkt) = reply {
                                    if let Some(c) = self.clients[slot].as_ref() { c.reply(&self.socket, pkt); }
                                }
                            } else if let Some(target_seat) = req_kick {
                                if let Some(pkt) = reply {
                                    if let Some(c) = self.clients[slot].as_ref() { c.reply(&self.socket, pkt); }
                                }
                                self.handle_kick_vote(slot, target_seat, now, game.as_deref_mut());
                            } else if let Some(chat) = req_chat {
                                let (allowed, sender_prof) = {
                                    let Some(c) = self.clients[slot].as_mut() else { continue };
                                    let ok = !self.loading
                                        && chat.valid()
                                        && now.wrapping_sub(c.last_chat_ms) >= CHAT_COOLDOWN_MS;
                                    if ok {
                                        c.last_chat_ms = now;
                                    }
                                    (ok, c.lobby.profile(Seat::Guest))
                                };
                                if allowed {
                                    self.chat_seq = self.chat_seq.wrapping_add(1).max(1);
                                    let entry = LobbyChat::from_profile(self.chat_seq, sender_prof, chat);
                                    println!(
                                        "[CHAT] {}: {}",
                                        entry.sender_str(),
                                        entry.text_str()
                                    );
                                    self.broadcast_lobby_chat(entry);
                                } else if let Some(pkt) = reply {
                                    if let Some(c) = self.clients[slot].as_ref() { c.reply(&self.socket, pkt); }
                                }
                            } else if let Some(target_team) = req_team {
                                if game.is_none()
                                    && !self.loading
                                    && self.rules.mode.is_team()
                                    && target_team <= 1
                                {
                                    let Some(current_team) = self.clients[slot].as_ref().map(|c| c.team) else { continue };
                                    let (red, blue) = self.lobby_team_counts(None);
                                    let target_count = if target_team == 1 { blue } else { red };
                                    // Cap each team at ceil(max_players/2) (min 2 so 1v1 players can swap).
                                    let team_cap = self.max_players.div_ceil(2).max(2);
                                    if target_team != current_team && target_count < team_cap {
                                        self.countdown_started = None;
                                        self.countdown_fast = false;
                                        let Some(c) = self.clients[slot].as_mut() else { continue };
                                        c.team = target_team;
                                        let _ = c.lobby.set_ready(Seat::Guest, c.lobby.revision(), false);
                                    }
                                    let (roster, other_prof, other_ready) =
                                        self.build_roster_for(slot, 0);
                                    let Some(c) = self.clients[slot].as_mut() else { continue };
                                    c.lobby.set_arena_roster(Some(roster));
                                    c.lobby.set_profile(Seat::Host, other_prof);
                                    let _ = c
                                        .lobby
                                        .set_ready(Seat::Host, c.lobby.revision(), other_ready);
                                    if let Ok(pkt) = c.admission.snapshot(&c.lobby) {
                                        c.reply(&self.socket, pkt);
                                    }
                                } else if let Some(pkt) = reply {
                                    if let Some(c) = self.clients[slot].as_ref() { c.reply(&self.socket, pkt); }
                                }
                            } else if let Some(opt) = req_vote {
                                if let Some(vote) = self.vote.as_mut() {
                                    if (opt as usize) < vote.option_count() {
                                        vote.votes[slot] = opt;
                                        vote.last_sent_sec = u8::MAX; // force immediate broadcast
                                    }
                                }
                                if let Some(pkt) = reply {
                                    if let Some(c) = self.clients[slot].as_ref() { c.reply(&self.socket, pkt); }
                                }
                            } else if let Some(pkt) = reply {
                                if let Some(c) = self.clients[slot].as_ref() { c.reply(&self.socket, pkt); }
                            }
                        }
                    }
                }
                ClientMsg::Leave { client_id } => {
                    if let Some(i) = self.clients[..self.max_players].iter().position(|c| {
                        c.as_ref()
                            .is_some_and(|c| c.id == client_id && c.addr == addr)
                    }) {
                        self.disconnect(i, game.as_deref_mut());
                    }
                }
                _ => send(
                    &self.socket,
                    addr,
                    ServerMsg::Error {
                        code: ERR_BAD_REQUEST,
                    },
                ),
            }
        }
        Ok(())
    }

    fn tick_vote(&mut self, now: u32, in_game: bool) -> Option<Map> {
        if in_game || self.loading {
            self.vote = None;
            return None;
        }
        let vote = self.vote.as_mut()?;
        let elapsed = now.wrapping_sub(vote.started_ms);
        let mut active_slots = 0usize;
        let mut voted_slots = 0usize;
        for (slot, entry) in self.clients[..self.max_players].iter().enumerate() {
            if entry.as_ref().is_some_and(|c| c.joined.is_some() && c.lobby.has_guest()) {
                active_slots += 1;
                if (vote.votes[slot] as usize) < vote.option_count() {
                    voted_slots += 1;
                }
            }
        }
        if active_slots == 0 {
            self.vote = None;
            return None;
        }
        let done = elapsed >= vote.duration_ms || voted_slots >= active_slots;
        if done {
            let final_state = vote.state_for(0, 0);
            let winner = final_state.winner();
            for slot in 0..self.max_players {
                if let Some(c) = self.clients[slot].as_mut() {
                    let st = vote.state_for(slot, 0);
                    c.lobby.set_map_vote(None);
                    if let Ok(pkt) = c.admission.vote_state_packet(&c.lobby, st) {
                        c.reply(&self.socket, pkt);
                    }
                }
            }
            self.vote = None;
            return winner;
        }
        let secs = (vote.duration_ms - elapsed).div_ceil(1000).clamp(1, 60) as u8;
        if secs != vote.last_sent_sec {
            vote.last_sent_sec = secs;
            for slot in 0..self.max_players {
                if let Some(c) = self.clients[slot].as_mut() {
                    let st = vote.state_for(slot, secs);
                    c.lobby.set_map_vote(Some(st));
                    if let Ok(pkt) = c.admission.vote_state_packet(&c.lobby, st) {
                        c.reply(&self.socket, pkt);
                    }
                }
            }
        }
        None
    }

    fn poll(&mut self, now: u32, mut game: Option<&mut Round<'_>>) -> Option<Launch> {
        let in_game = game.is_some();

        // Kick players who sit in the lobby without readying up or interacting for 60s.
        if self.lobby_afk_ms > 0 {
            for i in 0..self.max_players {
                if let Some(c) = self.clients[i].as_mut() {
                    if c.lobby.loading()
                        || c.lobby.is_ready(Seat::Guest)
                        || (in_game && self.round_seats.contains(&Some(i)))
                    {
                        c.lobby_active_ms = now;
                    }
                }
            }
            for i in 0..self.max_players {
                let kick = !self.loading
                    && self.clients[i].as_ref().is_some_and(|c| {
                        c.joined.is_some()
                            && c.lobby.has_guest()
                            && !c.lobby.loading()
                            && !c.lobby.is_ready(Seat::Guest)
                            && (!in_game || !self.round_seats.contains(&Some(i)))
                            && now.wrapping_sub(c.lobby_active_ms) >= self.lobby_afk_ms
                    });
                if kick {
                    let name = self.clients[i]
                        .as_ref()
                        .map(|c| c.lobby.profile(Seat::Guest).as_str().to_owned())
                        .unwrap_or_default();
                    println!(
                        "Idle lobby AFK kick seat={} name=\"{}\" ({}s without ready/interaction).",
                        i + 1,
                        name,
                        self.lobby_afk_ms / 1000
                    );
                    self.disconnect(i, game.as_deref_mut());
                }
            }
        }

        // Pre-compute lobby countdown state before broadcasting rosters so every client
        // receives the live countdown tick immediately:
        // - 25s auto-start once >= 2 joined players are present and teams are balanced.
        // - Drops immediately to `countdown_ms` (5s) once all players press Ready.
        // - Resets/cancels whenever players join, leave, unready, or unbalance teams.
        let mut countdown_secs = 0u8;
        let mut launch_now = false;
        let mut auto_launch = false;
        let mut warmup_launch = false;
        if !in_game && !self.loading {
            let mut joined_count = 0usize;
            let mut ready_count = 0usize;
            let mut warmup_req_count = 0usize;
            let mut all_ready = true;
            let mut any_connecting = false;
            for entry in &self.clients[..self.max_players] {
                let Some(c) = entry else { continue };
                if c.joined.is_none() || !c.lobby.has_guest() {
                    any_connecting = true;
                    all_ready = false;
                    continue;
                }
                if c.lobby.loading() {
                    all_ready = false;
                    continue;
                }
                joined_count += 1;
                if c.lobby.is_ready(Seat::Guest) {
                    ready_count += 1;
                    if c.wants_warmup {
                        warmup_req_count += 1;
                    }
                } else {
                    all_ready = false;
                }
            }
            let bots_needed = self.desired_seed_bots(joined_count);
            let effective_count = joined_count + bots_needed;
            let min_start = if self.rules.mode.is_firefight() { 1 } else { 2 };
            if self.warmup_enabled && !self.rules.mode.is_firefight() && self.seed_bots == 0 && warmup_req_count >= 1 && self.vote.is_none() {
                // Opt-in Warmup Arena: only load once a player explicitly presses READY -> WARMUP.
                launch_now = true;
                warmup_launch = true;
            } else if joined_count >= 1 && effective_count >= min_start && !any_connecting && self.lobby_teams_balanced() {
                if all_ready && ready_count == joined_count && self.vote.is_none() {
                    if self.countdown_ms == 0 {
                        launch_now = true;
                        self.countdown_started = None;
                        self.countdown_fast = false;
                    } else {
                        let started = match (self.countdown_started, self.countdown_fast) {
                            (Some(t), true) => t,
                            (Some(t), false) => {
                                let rem_ms = self.auto_start_ms.saturating_sub(now.wrapping_sub(t));
                                let adjusted = if rem_ms <= self.countdown_ms {
                                    now.wrapping_sub(self.countdown_ms - rem_ms)
                                } else {
                                    now
                                };
                                self.countdown_started = Some(adjusted);
                                self.countdown_fast = true;
                                println!(
                                    "All {} players ready ({} bots) — starting in {}s...",
                                    effective_count,
                                    bots_needed,
                                    rem_ms.min(self.countdown_ms).div_ceil(1000)
                                );
                                adjusted
                            }
                            (None, _) => {
                                self.countdown_started = Some(now);
                                self.countdown_fast = true;
                                println!(
                                    "All {} players ready ({} bots) — starting in {}s...",
                                    effective_count,
                                    bots_needed,
                                    self.countdown_ms.div_ceil(1000)
                                );
                                now
                            }
                        };
                        let elapsed = now.wrapping_sub(started);
                        if elapsed >= self.countdown_ms {
                            launch_now = true;
                            self.countdown_started = None;
                            self.countdown_fast = false;
                        } else {
                            let rem_ms = self.countdown_ms - elapsed;
                            countdown_secs = rem_ms.div_ceil(1000).clamp(1, 60) as u8;
                        }
                    }
                } else if joined_count >= 2 && self.auto_start_ms > 0 && self.vote.is_none() {
                    let started = match (self.countdown_started, self.countdown_fast) {
                        (Some(t), false) => t,
                        (Some(_), true) => {
                            self.countdown_started = Some(now);
                            self.countdown_fast = false;
                            println!(
                                "All-ready countdown cancelled — resetting auto-start to {}s.",
                                self.auto_start_ms.div_ceil(1000)
                            );
                            now
                        }
                        (None, _) => {
                            self.countdown_started = Some(now);
                            self.countdown_fast = false;
                            println!(
                                "Auto-start countdown started for {} players ({}s)...",
                                joined_count,
                                self.auto_start_ms.div_ceil(1000)
                            );
                            now
                        }
                    };
                    let elapsed = now.wrapping_sub(started);
                    if elapsed >= self.auto_start_ms {
                        launch_now = true;
                        auto_launch = true;
                        self.countdown_started = None;
                        self.countdown_fast = false;
                    } else {
                        let rem_ms = self.auto_start_ms - elapsed;
                        countdown_secs = rem_ms.div_ceil(1000).clamp(1, 60) as u8;
                    }
                } else if self.countdown_started.take().is_some() {
                    self.countdown_fast = false;
                    println!("Lobby countdown cancelled.");
                }
            } else if self.countdown_started.take().is_some() {
                self.countdown_fast = false;
                println!("Lobby countdown cancelled.");
            }
        }

        for i in 0..self.max_players {
            if !self.loading
                && !in_game
                && self.clients[i].as_ref().is_some_and(|c| c.lobby.has_guest())
            {
                let (roster, other_prof, other_ready) = self.build_roster_for(i, countdown_secs);
                let Some(c) = self.clients[i].as_mut() else { continue };
                let changed = c.lobby.arena_roster() != Some(roster)
                    || c.lobby.profile(Seat::Host) != other_prof
                    || c.lobby.is_ready(Seat::Host) != other_ready;
                c.lobby.set_arena_roster(Some(roster));
                c.lobby.set_profile(Seat::Host, other_prof);
                let _ = c.lobby.set_ready(Seat::Host, c.lobby.revision(), other_ready);
                if changed {
                    if let Ok(pkt) = c.admission.snapshot(&c.lobby) {
                        c.reply(&self.socket, pkt);
                    }
                }
            } else if let Some(g) = game.as_deref() {
                let is_active_player = self.round_seats.contains(&Some(i));
                if !is_active_player
                    && self.clients[i]
                        .as_ref()
                        .is_some_and(|c| c.lobby.has_guest() && !c.lobby.loading())
                {
                    let (roster, host_prof) = self.build_jip_roster_for(i, g);
                    let Some(c) = self.clients[i].as_mut() else { continue };
                    let host_ready = g.accepts_jip();
                    let changed = c.lobby.arena_roster() != Some(roster)
                        || c.lobby.profile(Seat::Host) != host_prof
                        || c.lobby.is_ready(Seat::Host) != host_ready;
                    c.lobby.set_arena_roster(Some(roster));
                    c.lobby.set_profile(Seat::Host, host_prof);
                    let _ = c.lobby.set_ready(Seat::Host, c.lobby.revision(), host_ready);
                    if changed {
                        if let Ok(pkt) = c.admission.snapshot(&c.lobby) {
                            c.reply(&self.socket, pkt);
                        }
                    }
                }
            }
            let drop_client = if let Some(c) = &mut self.clients[i] {
                if let Ok(Some((_, pkt))) = c.admission.poll(&mut c.lobby, now) {
                    c.reply(&self.socket, pkt);
                }
                (c.joined.is_some() && !c.lobby.has_guest())
                    || (c.joined.is_none() && now.wrapping_sub(c.last) > 6000)
            } else {
                false
            };
            if drop_client {
                self.disconnect(i, game.as_deref_mut());
            }
        }

        if let Some(g) = game.as_deref_mut() {
            self.warmup_active = g.is_warmup();
            // Advance any Join-in-Progress clients independently without pausing the live round.
            let mut jip_joined = false;
            for slot in 0..self.max_players {
                if self.round_seats.contains(&Some(slot)) {
                    continue;
                }
                let Some(c) = self.clients[slot].as_mut() else {
                    continue;
                };
                if c.joined.is_none() || !c.lobby.has_guest() {
                    continue;
                }
                if !c.lobby.loading() {
                    // Wait until joiner clicks READY (and WARMUP when entering a Warmup round).
                    let warmup_ok = !g.is_warmup() || c.wants_warmup;
                    if c.lobby.is_ready(Seat::Guest) && warmup_ok && (g.accepts_jip() || g.joins_queued()) {
                        let _ = c.lobby.set_ready(Seat::Host, c.lobby.revision(), true);
                        if c.admission.begin_load(&mut c.lobby, now).is_ok() {
                            if let Ok(Some((_, pkt))) = c.admission.poll(&mut c.lobby, now) {
                                c.reply(&self.socket, pkt);
                            }
                            println!(
                                "JIP loading {:?} for '{}' (slot {})",
                                self.rules.map,
                                c.lobby.profile(Seat::Guest).as_str(),
                                slot + 1
                            );
                        }
                    }
                } else if let Some(st) = c.lobby.load_status() {
                    if !g.accepts_jip() && !g.joins_queued() {
                        c.cancel_midmatch_join(&self.socket);
                    } else if st.confirmed {
                        if !g.accepts_jip() {
                            // Queued behind the Live countdown; stay confirmed and wait.
                            continue;
                        }
                        let prof = c.lobby.profile(Seat::Guest);
                        if let Some(r) = g.join_in_progress(st.ticket, prof, now) {
                            self.round_seats[r] = Some(slot);
                            self.seat_profiles[r] = prof;
                            jip_joined = true;
                            println!(
                                "JIP '{}' entered seat {}/{} mid-match!",
                                prof.as_str(),
                                r + 1,
                                self.max_players
                            );
                        } else {
                            // No safe start. Return the waiting client to an unready lobby.
                            c.cancel_midmatch_join(&self.socket);
                        }
                    } else if st.peer_loaded && !st.local_loaded {
                        if let Some(t) = c.lobby.take_load() {
                            let content = LoadedMap {
                                map: self.rules.map,
                                digest: self.manifest.maps[self.rules.map],
                            };
                            c.lobby.finish_load(t, Ok(content), now);
                            if let Ok(Some((_, pkt))) = c.admission.poll(&mut c.lobby, now) {
                                c.reply(&self.socket, pkt);
                            }
                        }
                    }
                }
            }
            if jip_joined {
                self.broadcast_live_roster(g, now);
            } else if now.wrapping_sub(self.last_roster_resend_ms) >= 200
                && self.roster_resends[..self.max_players].iter().any(|&n| n > 0)
            {
                self.last_roster_resend_ms = now;
                for r in 0..g.player_count() {
                    let Some(slot) = self.round_seats[r] else {
                        continue;
                    };
                    if self.roster_resends[slot] > 0 {
                        self.roster_resends[slot] -= 1;
                        let roster = self.build_live_roster_for(r, g);
                        if let Some(c) = self.clients[slot].as_mut() {
                            c.lobby.set_arena_roster(Some(roster));
                            if let Ok(pkt) = c.admission.live_roster_packet(&c.lobby) {
                                c.reply(&self.socket, pkt);
                            }
                        }
                    }
                }
            }

            if !g.can_continue() {
                return None;
            }
            self.warmup_tick(now, g);
            return Some(Launch {
                warmup: g.is_warmup(),
                count: g.player_count(),
                team_mask: g.team_mask(),
                bot_mask: g.bot_mask(),
                slots: self.round_seats,
                tickets: g.tickets,
            });
        }

        if !self.loading && launch_now && warmup_launch {
            // Warmup launch: only clients that explicitly pressed READY -> WARMUP load into Warmup.
            let mut active = [None; MAX_PLAYERS];
            let mut count = 0usize;
            for (slot, entry) in self.clients[..self.max_players].iter_mut().enumerate() {
                let Some(c) = entry else { continue };
                if c.joined.is_none()
                    || !c.lobby.has_guest()
                    || c.lobby.loading()
                    || !c.lobby.is_ready(Seat::Guest)
                    || !c.wants_warmup
                {
                    continue;
                }
                let rev = c.lobby.revision();
                let _ = c.lobby.set_ready(Seat::Host, rev, true);
                if c.lobby.can_start(Seat::Host).is_err() {
                    continue;
                }
                active[count] = Some(slot);
                count += 1;
            }
            if count >= 1 {
                let mut ok = true;
                for slot in active[..count].iter().copied().flatten() {
                    let Some(c) = self.clients[slot].as_mut() else { continue };
                    if c.admission.begin_load(&mut c.lobby, now).is_err() {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    self.reset();
                    return None;
                }
                self.loading = true;
                self.loading_warmup = true;
                self.loading_slots = active;
                self.loading_count = count;
                println!("Loading {:?} for {} players (Warmup)", self.rules.map, count);
                println!(
                    "[STATS] warmup_start map={:?} mode={:?} players={}",
                    self.rules.map, self.rules.mode, count
                );
            }
        }
        if !self.loading && launch_now && !warmup_launch {
            let mut active = [None; MAX_PLAYERS];
            let mut count = 0usize;
            let mut all_ready = true;
            for (slot, entry) in self.clients[..self.max_players].iter_mut().enumerate() {
                let Some(c) = entry else { continue };
                if c.joined.is_none() || !c.lobby.has_guest() {
                    all_ready = false;
                    break;
                }
                if auto_launch {
                    let rev = c.lobby.revision();
                    let _ = c.lobby.set_ready(Seat::Host, rev, true);
                    let _ = c.lobby.set_ready(Seat::Guest, rev, true);
                }
                if c.lobby.can_start(Seat::Host).is_err() {
                    all_ready = false;
                    break;
                }
                active[count] = Some(slot);
                count += 1;
            }
            let min_humans = if self.rules.mode.is_firefight() || self.seed_bots > 0 { 1 } else { 2 };
            if count >= min_humans && all_ready {
                let mut ok = true;
                for slot in active[..count].iter().copied().flatten() {
                    let Some(c) = self.clients[slot].as_mut() else { continue };
                    if c.admission.begin_load(&mut c.lobby, now).is_err() {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    self.reset();
                    return None;
                }
                self.loading = true;
                self.loading_slots = active;
                self.loading_count = count;
                let seed_n = self.desired_seed_bots(count);
                if seed_n > 0 {
                    println!(
                        "Loading {:?} for {} human(s) + {} seed bot(s)",
                        self.rules.map, count, seed_n
                    );
                } else {
                    println!("Loading {:?} for {} players", self.rules.map, count);
                }
                println!(
                    "[STATS] match_start map={:?} mode={:?} players={}",
                    self.rules.map, self.rules.mode, count
                );
            }
        }
        if !self.loading {
            return None;
        }

        let count = self.loading_count;
        let min_load = if self.rules.mode.is_firefight() || self.loading_warmup || self.seed_bots > 0 { 1 } else { 2 };
        if count < min_load {
            self.reset();
            return None;
        }
        let mut statuses = [None; MAX_PLAYERS];
        for r in 0..count {
            let Some(slot) = self.loading_slots[r] else {
                self.reset();
                return None;
            };
            let Some(c) = self.clients[slot].as_ref() else {
                self.reset();
                return None;
            };
            let Some(st) = c.lobby.load_status() else {
                self.reset();
                return None;
            };
            statuses[r] = Some(st);
        }

        if statuses[..count].iter().all(|s| s.is_some_and(|st| st.confirmed)) {
            let mut tickets = [None; MAX_PLAYERS];
            let mut team_mask = 0u8;
            let mut bot_mask = 0u8;
            let mut red_cnt = 0usize;
            let mut blue_cnt = 0usize;
            self.seat_profiles = [PlayerProfile::DEFAULT; MAX_PLAYERS];
            for r in 0..count {
                tickets[r] = Some(statuses[r].unwrap().ticket);
                if let Some(slot) = self.loading_slots[r] {
                    if let Some(c) = self.clients[slot].as_ref() {
                        self.seat_profiles[r] = c.lobby.profile(Seat::Guest);
                        if self.rules.mode.is_team() {
                            if c.team == 1 {
                                team_mask |= 1 << r;
                                blue_cnt += 1;
                            } else {
                                red_cnt += 1;
                            }
                        }
                    }
                }
            }
            let warmup = core::mem::take(&mut self.loading_warmup);
            let bots_needed = if warmup { 0 } else { self.desired_seed_bots(count) };
            let total_count = (count + bots_needed).min(self.max_players);
            let is_team = self.rules.mode.is_team();
            for b_idx in 0..bots_needed {
                let r = count + b_idx;
                if r >= total_count {
                    break;
                }
                bot_mask |= 1 << r;
                let bteam = if is_team {
                    if red_cnt <= blue_cnt {
                        red_cnt += 1;
                        0
                    } else {
                        blue_cnt += 1;
                        1
                    }
                } else {
                    0
                };
                if is_team && bteam == 1 {
                    team_mask |= 1 << r;
                }
                self.seat_profiles[r] = seed_bot_profile(b_idx, bteam, is_team);
            }
            self.round_seats = self.loading_slots;
            self.loading = false;
            self.loading_slots = [None; MAX_PLAYERS];
            self.loading_count = 0;
            return Some(Launch {
                warmup,
                count: total_count,
                team_mask,
                bot_mask,
                slots: self.round_seats,
                tickets,
            });
        }

        if statuses[..count].iter().all(|s| s.is_some_and(|st| st.peer_loaded)) {
            for r in 0..count {
                let Some(slot) = self.loading_slots[r] else { continue };
                let Some(c) = self.clients[slot].as_mut() else { continue };
                if let Some(t) = c.lobby.take_load() {
                    let content = LoadedMap {
                        map: self.rules.map,
                        digest: self.manifest.maps[self.rules.map],
                    };
                    c.lobby.finish_load(t, Ok(content), now);
                }
            }
        }
        None
    }
}

struct LoadedPack {
    map: Map,
    bsp: Vec<u8>,
    props: Vec<u8>,
    nav_offset: usize,
    nav_len: usize,
    digest: u32,
}

struct ServerConfig {
    advertiser: Option<Advertiser>,
    bind: String,
    packs: PathBuf,
    rules: Rules,
    rotation: Vec<Map>,
    max_players: usize,
    countdown_secs: u8,
    bot_backfill: bool,
    seed_bots: usize,
    required_version: GameVersion,
    banlist: Option<PathBuf>,
    password: Option<Vec<u8>>,
    /// Warmup Arena (default on): unscored always-joinable round until a Live match starts.
    warmup: bool,
}

/// Private lobby password: `--password` wins over `HALO_SERVER_PASSWORD`; empty means public.
/// Errors never echo the supplied value.
fn resolve_password(flag: Option<String>, env: Option<String>) -> Result<Option<Vec<u8>>, String> {
    let raw = flag.or(env).map(|s| s.trim_end_matches(['\r', '\n']).to_owned());
    let Some(raw) = raw.filter(|s| !s.is_empty()) else { return Ok(None) };
    if protocol::valid_password(raw.as_bytes()) {
        Ok(Some(raw.into_bytes()))
    } else {
        Err(format!(
            "Server password must be 1-{} printable ASCII characters",
            protocol::PASSWORD_MAX
        ))
    }
}

fn parse_version(raw: &str) -> Result<GameVersion, String> {
    let trimmed = raw.trim();
    let (phase_str, nums) = if let Some((p, n)) = trimmed.split_once(':') {
        (p.trim(), n.trim())
    } else if let Some((p, n)) = trimmed.split_once(' ') {
        (p.trim(), n.trim())
    } else {
        ("RELEASE", trimmed)
    };
    let phase = match phase_str.to_ascii_uppercase().as_str() {
        "ALPHA" => ReleasePhase::Alpha,
        "BETA" => ReleasePhase::Beta,
        "RELEASE" => ReleasePhase::Release,
        _ => return Err(format!("Unknown release phase '{phase_str}' (use ALPHA, BETA, or RELEASE)")),
    };
    let mut parts = nums.split('.');
    let major: u8 = parts
        .next()
        .ok_or("Version must be PHASE:MAJOR.MINOR.PATCH")?
        .parse()
        .map_err(|_| "Invalid major version")?;
    let minor: u8 = parts
        .next()
        .ok_or("Version must be PHASE:MAJOR.MINOR.PATCH")?
        .parse()
        .map_err(|_| "Invalid minor version")?;
    let patch: u8 = parts
        .next()
        .ok_or("Version must be PHASE:MAJOR.MINOR.PATCH")?
        .parse()
        .map_err(|_| "Invalid patch version")?;
    if parts.next().is_some() {
        return Err("Version must be PHASE:MAJOR.MINOR.PATCH".into());
    }
    Ok(GameVersion {
        phase,
        major,
        minor,
        patch,
    })
}

fn run() -> Result<(), String> {
    let mut discover = directory::ENABLED
        && !std::env::var("HALO_DISCOVERY").is_ok_and(|v| directory::disabled(&v));
    let mut master = None;
    let mut master_secret = std::env::var("HALO_DIRECTORY_SECRET")
        .ok()
        .map(|s| s.trim().as_bytes().to_vec())
        .filter(|s| !s.is_empty());
    let mut name = String::from("SLAYER01");
    let mut name_set = false;
    let mut max_players_set = false;
    let mut region = String::from("LAN");
    let mut cfg = ServerConfig {
        advertiser: None,
        bind: "127.0.0.1:27400".to_owned(),
        packs: PathBuf::from("target/ppsspp-pair/host/PSP/GAME/HALO/packs"),
        rules: Rules::DUEL,
        rotation: Vec::new(),
        max_players: MAX_PLAYERS,
        countdown_secs: 5,
        bot_backfill: false,
        seed_bots: 0,
        required_version: MIN_COMPAT_VERSION,
        banlist: None,
        password: None,
        warmup: true,
    };
    let mut password_flag: Option<String> = None;
    let mut args = std::env::args().skip(1).peekable();
    while let Some(k) = args.next() {
        if k == "--no-discovery" {
            discover = false;
            continue;
        }
        if k == "--bot-backfill" {
            cfg.bot_backfill = true;
            continue;
        }
        if k == "--seed-bots" {
            let n = if args.peek().is_some_and(|next| !next.starts_with('-')) {
                let raw = args.next().unwrap();
                raw.parse::<usize>().map_err(|_| "Invalid --seed-bots count (0..=7)")?
            } else {
                DEFAULT_SEED_BOTS
            };
            if n >= MAX_PLAYERS {
                return Err(format!("--seed-bots must be between 0 and {}", MAX_PLAYERS - 1));
            }
            cfg.seed_bots = n;
            continue;
        }
        if k == "--no-warmup" {
            cfg.warmup = false;
            continue;
        }
        if k == "--friendly-fire" {
            cfg.rules.friendly_fire = true;
            continue;
        }
        if k == "--no-friendly-fire" {
            cfg.rules.friendly_fire = false;
            continue;
        }
        let v = args.next().ok_or(
            "Expected --bind IP:PORT, --packs DIR, --map NAME, --limit 15|25|50, --max-players 2..=8, --mode ffa|team|ctf|koth|crazy|oddball|team-oddball, --variant classic|shotty-snipers|rockets|pistols|swat, --countdown-secs 0..=10, --bot-backfill, --seed-bots [N], --no-warmup, --friendly-fire, --no-friendly-fire, --require-version BETA:1.0.0, --banlist FILE, --password SECRET, --master HOST:PORT, --name NAME, --region REGION, or --no-discovery (skip public --master registration; LAN/direct Ping replies stay on)",
        )?;
        match k.as_str() {
            "--master" => master = Some(v),
            "--master-secret" => {
                master_secret = (!v.trim().is_empty()).then(|| v.trim().as_bytes().to_vec());
            }
            "--banlist" => cfg.banlist = Some(v.into()),
            "--password" => password_flag = Some(v),
            "--name" => { name = v; name_set = true; }
            "--region" => region = v,
            "--bind" => cfg.bind = v,
            "--packs" => cfg.packs = v.into(),
            "--map" => {
                cfg.rules.map = Map::ALL
                    .into_iter()
                    .find(|m| mission_by_id(*m as u8).code == v)
                    .ok_or("Unknown map")?;
                if cfg.rules.map.is_firefight() {
                    cfg.rules.mode = MpMode::Firefight;
                    cfg.rules.score_limit = 0;
                }
            }
            "--rotation" => {
                cfg.rotation.clear();
                for part in v.split(',') {
                    let code = part.trim();
                    if code.is_empty() { continue; }
                    let m = Map::ALL
                        .into_iter()
                        .find(|m| mission_by_id(*m as u8).code == code)
                        .ok_or_else(|| format!("Unknown map in --rotation: {code}"))?;
                    if !cfg.rotation.contains(&m) {
                        cfg.rotation.push(m);
                    }
                }
                if cfg.rotation.is_empty() {
                    return Err("--rotation must list at least one valid map".into());
                }
            }
            "--limit" => cfg.rules.score_limit = v.parse().map_err(|_| "Invalid score")?,
            "--max-players" => {
                cfg.max_players = v.parse().map_err(|_| "Invalid max-players")?;
                max_players_set = true;
                if !(2..=MAX_PLAYERS).contains(&cfg.max_players) {
                    return Err(format!("--max-players must be between 2 and {MAX_PLAYERS}"));
                }
            }
            "--mode" => {
                cfg.rules.mode = match v.as_str() {
                    "ffa" | "slayer" => MpMode::SlayerFfa,
                    "team" | "teamslayer" => MpMode::TeamSlayer,
                    "ctf" | "flag" => MpMode::CaptureTheFlag,
                    "koth" | "hill" | "king" => MpMode::KingOfTheHill,
                    "crazy" | "crazyking" | "crazy-king" | "ckoth" => MpMode::CrazyKing,
                    "oddball" | "ball" => MpMode::Oddball,
                    "team-oddball" | "teamoddball" | "tball" => MpMode::TeamOddball,
                    "firefight" | "ff" | "coop" => MpMode::Firefight,
                    _ => return Err("Mode must be ffa, team, ctf, koth, crazy, oddball, team-oddball, or firefight".into()),
                };
                if cfg.rules.mode.is_firefight() && !cfg.rules.map.is_firefight() {
                    cfg.rules.map = Map::FirefightHalo;
                }
                if !cfg.rules.mode.valid_score_limit(cfg.rules.score_limit) {
                    cfg.rules.score_limit = cfg.rules.mode.default_score_limit();
                }
            }
            "--variant" => {
                cfg.rules.variant = pack_format::campaign::MpVariant::parse_cli(&v)
                    .ok_or("Variant must be classic, shotty-snipers, rockets, pistols, or swat")?;
            }
            "--countdown-secs" => {
                cfg.countdown_secs = v.parse().map_err(|_| "Invalid countdown-secs")?;
                if cfg.countdown_secs > 10 {
                    return Err("--countdown-secs must be between 0 and 10".into());
                }
            }
            "--require-version" => {
                cfg.required_version = parse_version(&v)?;
            }
            _ => return Err(format!("Unknown option {k}")),
        }
    }
    if cfg.rules.mode.is_firefight() {
        if !cfg.rules.map.is_firefight() {
            cfg.rules.map = Map::FirefightHalo;
        }
        cfg.rules.score_limit = 0;
        cfg.rules.friendly_fire = false;
        cfg.warmup = false;
        cfg.seed_bots = 0;
        cfg.bot_backfill = false;
        if !name_set {
            name = String::from(if cfg.rules.map == Map::FirefightSpark {
                "FLOOD FIREFIGHT"
            } else {
                "COVENANT FIREFIGHT"
            });
        }
        if !max_players_set {
            cfg.max_players = halo_net::play::firefight::FF_MAX_PLAYERS;
        } else {
            cfg.max_players = cfg.max_players.clamp(2, halo_net::play::firefight::FF_MAX_PLAYERS);
        }
    }
    if !cfg.rules.valid() {
        return Err("Score limit must be valid for selected mode".into());
    }
    cfg.password = resolve_password(password_flag, std::env::var("HALO_SERVER_PASSWORD").ok())?;
    // `--no-discovery` only disables public `--master` registration. The advertiser
    // is always built so direct LAN / favorite `Ping` probes keep getting `Pong` replies.
    if !discover && master.is_some() {
        println!("--no-discovery: ignoring --master; LAN/direct Ping replies stay enabled");
    }
    cfg.advertiser = Some(build_advertiser(discover, &name, &region, master.as_deref(), master_secret)?);
    serve(cfg)
}

/// Always yields an advertiser so LAN/direct `Ping` probes get `Pong`; `discover == false`
/// (`--no-discovery`) drops only the public `--master` registration target.
fn build_advertiser(
    discover: bool,
    name: &str,
    region: &str,
    master: Option<&str>,
    secret: Option<Vec<u8>>,
) -> Result<Advertiser, String> {
    Advertiser::new_with_secret(name, region, master.filter(|_| discover), secret)
}

fn serve(cfg: ServerConfig) -> Result<(), String> {
    let ServerConfig {
        advertiser,
        bind,
        packs,
        mut rules,
        rotation,
        max_players,
        countdown_secs,
        bot_backfill,
        seed_bots,
        required_version,
        banlist,
        password,
        warmup,
    } = cfg;
    let playlist: Vec<Map> = if rotation.is_empty() {
        vec![rules.map]
    } else {
        rules.map = rotation[0];
        rotation
    };
    let mut loaded: Vec<LoadedPack> = Vec::with_capacity(playlist.len());
    let mut nav_pool: Vec<pack_format::PackNavNode> = Vec::new();
    let mut maps = Maps::from_fn(|_| 0);
    for &map in &playlist {
        let dir = packs.join(mission_by_id(map as u8).code);
        let read = |name: &str| {
            std::fs::read(dir.join(name)).map_err(|e| format!("{} {e}", dir.join(name).display()))
        };
        let (bsp, shared, props) = (
            read("bsp0.hpak")?,
            read("shared.hpak")?,
            read("props.hpak")?,
        );
        let (bsp_base, _) =
            slayer::split(map as u8, &bsp).map_err(|e| format!("Invalid bsp pack {e:?}"))?;
        let bsp_hdr =
            pack_format::validate_bsp(bsp_base).map_err(|e| format!("Invalid bsp {e:?}"))?;
        let nav_slice: &[pack_format::PackNavNode] =
            pack_format::pack_pathfinding(bsp_base, bsp_hdr)
                .map(|(_, n, _)| n)
                .unwrap_or(&[]);
        let nav_offset = nav_pool.len();
        nav_pool.extend_from_slice(nav_slice);
        let nav_len = nav_slice.len();
        let mut check =
            slayer::MapCheck::new(map as u8, &bsp, &shared, &props).ok_or("Invalid map")?;
        let digest = loop {
            if let Some(d) = check.step() {
                break d;
            }
        };
        let mut tmp_world = World::new([0.; 3], 0.);
        let tmp_rules = Rules { map, ..rules };
        Duel::from_map_arena(&mut tmp_world, tmp_rules, max_players, 0, 0, &bsp, &props)
            .map_err(|e| format!("Invalid pack {e:?}"))?;
        maps = Maps::from_fn(|m| if m == map { digest } else { maps[m] });
        loaded.push(LoadedPack {
            map,
            bsp,
            props,
            nav_offset,
            nav_len,
            digest,
        });
    }
    let mut rotation_idx = 0usize;
    let simulation = SIMULATION_REVISION;
    let manifest = Manifest {
        simulation,
        capabilities: Capabilities::ARENA,
        maps,
        profile: PlayerProfile::from_bytes(b"OPEN SLOT", 0),
    };
    let mut world = World::new([0.; 3], 0.);
    let socket = UdpSocket::bind(&bind).map_err(|e| format!("Bind {bind} {e}"))?;
    socket.set_nonblocking(true).map_err(|e| e.to_string())?;
    let mut arena = Arena {
        password,
        advertiser,
        socket,
        clients: core::array::from_fn(|_| None),
        max_players,
        last_discovery: None,
        manifest,
        rules,
        countdown_ms: (countdown_secs as u32) * 1000,
        auto_start_ms: DEFAULT_AUTO_START_MS,
        countdown_started: None,
        countdown_fast: false,
        lobby_afk_ms: DEFAULT_LOBBY_AFK_MS,
        seed_bots: seed_bots.min(max_players.saturating_sub(1)),
        required_version,
        loading: false,
        loading_slots: [None; MAX_PLAYERS],
        loading_count: 0,
        warmup_enabled: warmup,
        loading_warmup: false,
        warmup_active: false,
        warmup_countdown_secs: 0,
        round_chat_out: Vec::new(),
        round_seats: [None; MAX_PLAYERS],
        seat_profiles: [PlayerProfile::DEFAULT; MAX_PLAYERS],
        roster_resends: [0; MAX_PLAYERS],
        last_roster_resend_ms: 0,
        last_winner: u8::MAX,
        last_kills: [0; MAX_PLAYERS],
        carnage_seq: 0,
        last_carnage: None,
        chat_seq: 0,
        chat_history: [None; LOBBY_CHAT_HISTORY],
        vote: None,
        kick_votes: [u8::MAX; MAX_PLAYERS],
        kick_bans: BTreeMap::new(),
        control_rates: BTreeMap::new(),
        banlist: BanList::from_path(banlist),
        seed: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos(),
    };
    if arena.password.is_some() {
        println!("Private lobby: password required to join (value not logged)");
    }
    let mut ver_buf = [0u8; 20];
    let mut gver_buf = [0u8; 20];
    println!(
        "Listening {bind} {:?} {:?} rotation={:?} max_players={max_players} first to {} countdown={}s bot_backfill={} seed_bots={} ff={} ver={} sim={} min_ver={} digest={:08x}",
        rules.map,
        rules.mode,
        playlist,
        rules.score_limit,
        countdown_secs,
        bot_backfill,
        arena.seed_bots,
        if rules.friendly_fire { "on" } else { "off" },
        GAME_VERSION.format_str(&mut gver_buf),
        simulation,
        required_version.format_str(&mut ver_buf),
        loaded[0].digest
    );
    let origin = Instant::now();
    let mut next = origin;
    let interval = Duration::from_secs_f64(1. / 30.);
    let mut game: Option<Round<'_>> = None;
    #[cfg(test)]
    let mut first = true;
    #[cfg(test)]
    let crossing = std::env::var_os("HALO_PAIR_CROSSING").is_some();
    loop {
        let now = origin.elapsed().as_millis() as u32;
        arena
            .receive(now, game.as_mut())
            .map_err(|e| e.to_string())?;
        if let Some(winner) = arena.tick_vote(now, game.is_some()) {
            if let Some(idx) = loaded.iter().position(|p| p.map == winner) {
                rotation_idx = idx;
                if arena.rules.map != winner {
                    arena.rules.map = winner;
                    for slot in 0..arena.max_players {
                        if let Some(c) = arena.clients[slot].as_mut() {
                            let _ = c.lobby.apply_rules(Seat::Host, arena.rules);
                            if let Ok(pkt) = c.admission.snapshot(&c.lobby) {
                                c.reply(&arena.socket, pkt);
                            }
                        }
                    }
                }
                let map_label = match winner {
                    Map::BattleCreek => "BATTLE CREEK",
                    Map::BloodGulch => "BLOOD GULCH",
                    Map::HangEmHigh => "HANG EM HIGH",
                    Map::ChillOut => "CHILL OUT",
                    Map::Wizard => "WIZARD",
                    Map::Damnation => "DAMNATION",
                    Map::Sidewinder => "SIDEWINDER",
                    Map::FirefightHalo => "HALO",
                    Map::FirefightSpark => "343 GUILTY SPARK",
                };
                arena.broadcast_system_chat(&format!("NEXT MAP: {map_label}"));
                println!("Map vote winner -> {winner:?}");
            }
        }
        let Some(launch) = arena.poll(now, game.as_mut()) else {
            if game.take().is_some() {
                arena.reset();
                for c in arena.clients[..arena.max_players].iter_mut().flatten() {
                    c.lobby_active_ms = now;
                }
                println!("Match stopped. Lobby open.")
            }
            next = Instant::now() + interval;
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        if game.is_none() {
            let cur = &loaded[rotation_idx];
            let nav = &nav_pool[cur.nav_offset..cur.nav_offset + cur.nav_len];
            let mut duel = Duel::from_map_arena(
                &mut world,
                arena.rules,
                // The arena sim needs >= 2 seats; a solo Warmup vacates the spare one.
                launch.count.max(2),
                0,
                launch.team_mask,
                &cur.bsp,
                &cur.props,
            )
            .map_err(|e| format!("{e:?}"))?;
            let mut colors = [0u8; MAX_PLAYERS];
            let mut helmets = [0u8; MAX_PLAYERS];
            let mut visors = [0u8; MAX_PLAYERS];
            let mut parts = [pack_format::campaign::Armor::STOCK; MAX_PLAYERS];
            for r in 0..launch.count {
                let p = if let Some(slot) = launch.slots[r] {
                    arena.clients[slot]
                        .as_ref()
                        .map_or(arena.seat_profiles[r], |c| c.lobby.profile(Seat::Guest))
                } else {
                    arena.seat_profiles[r]
                };
                colors[r] = p.ffa_color;
                helmets[r] = p.helmet;
                visors[r] = p.visor_color;
                parts[r] = p.armor;
            }
            duel.set_arena_armor_colors(colors);
            duel.set_arena_helmets(helmets);
            duel.set_arena_visors(visors);
            duel.set_armor_parts(parts);
            let nonce = now.wrapping_add(arena.seed);
            #[cfg(test)]
            let nonce = if crossing {
                match_check::CROSSING_SEED
            } else if first {
                match_check::SEED
            } else {
                nonce
            };
            game = Some(if launch.warmup {
                Round::new_warmup(
                    duel,
                    nav,
                    max_players,
                    launch.count,
                    launch.team_mask,
                    bot_backfill,
                    launch.tickets,
                    nonce,
                )
            } else {
                Round::new_seeded(
                    duel,
                    nav,
                    max_players,
                    launch.count,
                    launch.team_mask,
                    launch.bot_mask,
                    arena.seed_target_count(),
                    bot_backfill,
                    launch.tickets,
                    nonce,
                )
            });
            #[cfg(test)]
            if crossing {
                game.as_mut().unwrap().crossing = true;
            } else if first {
                game.as_mut().unwrap().pads = Some(match_check::Pads::new(&cur.bsp, &cur.props));
                first = false;
            }
            if launch.warmup {
                println!("Warmup ({:?})", cur.map);
            } else {
                println!("Countdown ({:?})", cur.map);
            }
        }
        let g = game.as_mut().unwrap();
        let step_out = g.step(now);
        // Reconcile any seat that timed out silently inside Round::step so its client slot reopens for JIP.
        let hmask = g.human_mask();
        let mut timed_out_backfilled = false;
        for r in 0..g.player_count() {
            if (hmask & (1 << r)) == 0 {
                if let Some(slot) = arena.round_seats[r].take() {
                    arena.release_client(slot);
                    if (g.bot_mask() & (1 << r)) != 0 {
                        let bteam = ((g.team_mask() >> r) & 1) as u8;
                        arena.seat_profiles[r] = arena.pick_unused_seed_bot_profile(r, bteam);
                        timed_out_backfilled = true;
                    }
                }
            }
        }
        if timed_out_backfilled {
            arena.broadcast_live_roster(g, now);
        }
        match step_out {
            Step::Send(packets) => {
                let mut sample_tick = None;
                let mut is_snap = false;
                for r in 0..g.player_count() {
                    let Some(pkt) = packets[r] else { continue };
                    let Some(slot) = arena.round_seats[r] else { continue };
                    let Some(c) = arena.clients[slot].as_ref() else { continue };
                    let Some(t) = g.tickets[r] else { continue };
                    let mut buf = [0; play::MAX_BYTES];
                    if let Some(bytes) = pkt.encode(t, &mut buf) {
                        c.data(&arena.socket, bytes);
                    }
                    if sample_tick.is_none() {
                        sample_tick = Some(pkt.tick);
                        is_snap = matches!(pkt.body, play::Body::ArenaSnapshot { .. });
                    }
                }
                if let Some(t) = sample_tick {
                    if is_snap && t % 60 == 0 {
                        let fired = g.fired_counts();
                        let applied = g.inputs_applied();
                        let late = g.late_counts();
                        let future = g.future_counts();
                        let pings = g.pings();
                        let n = g.player_count();
                        let fstr: Vec<String> = fired[..n].iter().map(|v| v.to_string()).collect();
                        let pstr: Vec<String> = pings[..n]
                            .iter()
                            .map(|&p| if p == u16::MAX { "-".into() } else { format!("{p}ms") })
                            .collect();
                        println!(
                            "Playing tick={t} pings=[{}] fired={} applied={:?} late={:?} future={:?}",
                            pstr.join(","),
                            fstr.join(","),
                            &applied[..n],
                            &late[..n],
                            &future[..n],
                        );
                    }
                }
            }
            Step::Complete => {
                let res = g.result.unwrap();
                let n = g.player_count();
                let tmask = g.team_mask();
                arena.last_winner = res.winner;
                arena.carnage_seq = arena.carnage_seq.wrapping_add(1).max(1);
                let stats = CarnageStats {
                    round_seq: arena.carnage_seq,
                    count: n as u8,
                    winner: res.winner,
                    team_mask: tmask,
                    kills: res.kills,
                    deaths: res.deaths,
                    accolades: g.accolades(res.winner),
                };
                arena.last_carnage = stats.valid().then_some(stats);
                if rules.mode.is_team() {
                    let mut teams = [0u16; MAX_PLAYERS];
                    for r in 0..n {
                        let t = ((tmask >> r) & 1) as usize;
                        teams[t] = teams[t].saturating_add(res.kills[r]);
                    }
                    arena.last_kills = teams;
                } else {
                    arena.last_kills = res.kills;
                }
                for r in 0..n {
                    if let (Some(slot), Some(t)) = (arena.round_seats[r], g.tickets[r]) {
                        if let Some(c) = arena.clients[slot].as_mut() {
                            c.lobby.finish_arena_round(t);
                            if let Some(st) = arena.last_carnage {
                                if let Ok(pkt) = c.admission.carnage_packet(&c.lobby, st) {
                                    c.reply(&arena.socket, pkt);
                                }
                            }
                        }
                    }
                }
                // Cancel any pending JIP client load so they cleanly return to the lobby for next round.
                for slot in 0..arena.max_players {
                    if !arena.round_seats.contains(&Some(slot)) {
                        if let Some(c) = arena.clients[slot].as_mut() {
                            c.lobby.cancel_load(c.lobby.revision());
                            let _ = c.lobby.set_ready(Seat::Guest, c.lobby.revision(), false);
                        }
                    }
                }
                println!(
                    "Final score {:?} deaths={:?} tick={}",
                    &res.kills[..n],
                    &res.deaths[..n],
                    res.tick
                );
                let winner_name = arena
                    .seat_profiles
                    .get(res.winner as usize)
                    .map(|p| p.as_str())
                    .unwrap_or("UNKNOWN");
                println!(
                    "[STATS] match_end map={:?} mode={:?} players={} duration_s={} winner=\"{}\"",
                    arena.rules.map,
                    arena.rules.mode,
                    n,
                    res.tick / 30,
                    winner_name
                );
                // Advance map rotation & open interactive map vote if multiple maps are loaded.
                if loaded.len() > 1 {
                    rotation_idx = (rotation_idx + 1) % loaded.len();
                    arena.rules.map = loaded[rotation_idx].map;
                    for slot in 0..arena.max_players {
                        if let Some(c) = arena.clients[slot].as_mut() {
                            let _ = c.lobby.apply_rules(Seat::Host, arena.rules);
                            if let Ok(pkt) = c.admission.snapshot(&c.lobby) {
                                c.reply(&arena.socket, pkt);
                            }
                        }
                    }
                    arena.vote = ActiveVote::new(&playlist, rotation_idx, now);
                    println!("Map rotation -> {:?} (vote opened for 15s)", arena.rules.map);
                }
                arena.countdown_started = None;
                arena.countdown_fast = false;
                arena.loading = false;
                arena.loading_slots = [None; MAX_PLAYERS];
                arena.loading_count = 0;
                arena.round_seats = [None; MAX_PLAYERS];
                arena.roster_resends = [0; MAX_PLAYERS];
                for c in arena.clients[..arena.max_players].iter_mut().flatten() {
                    c.lobby_active_ms = now;
                }
                game = None;
            }
            Step::Abort => {
                println!("Round cancelled");
                arena.reset();
                for c in arena.clients[..arena.max_players].iter_mut().flatten() {
                    c.lobby_active_ms = now;
                }
                game = None
            }
            Step::Wait => {}
        }
        // PhaseReset (Warmup -> Live): immediately, then every BEACON_INTERVAL until acknowledged.
        if let Some(g) = game.as_mut() {
            let resets = g.phase_reset_packets();
            for r in 0..g.player_count() {
                let Some(pkt) = resets[r] else { continue };
                let Some(slot) = arena.round_seats[r] else { continue };
                let Some(c) = arena.clients[slot].as_ref() else { continue };
                let Some(t) = g.tickets[r] else { continue };
                let mut buf = [0; play::MAX_BYTES];
                if let Some(bytes) = pkt.encode(t, &mut buf) {
                    c.data(&arena.socket, bytes);
                }
            }
            arena.pump_round_chat(g, now);
        } else {
            arena.round_chat_out.clear();
        }
        // Issue lightweight 1 Hz RTT ping probes (continuously during Warmup, after the
        // countdown in Live play).
        if let Some(g) = game.as_mut() {
            let ping_pkts = g.poll_pings(now);
            for r in 0..g.player_count() {
                let Some(pkt) = ping_pkts[r] else { continue };
                let Some(slot) = arena.round_seats[r] else { continue };
                let Some(c) = arena.clients[slot].as_ref() else { continue };
                let Some(t) = g.tickets[r] else { continue };
                let mut buf = [0; play::MAX_BYTES];
                if let Some(bytes) = pkt.encode(t, &mut buf) {
                    c.data(&arena.socket, bytes);
                }
            }
        }
        next += interval;
        if next + interval * 3 < Instant::now() {
            next = Instant::now()
        }
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}
fn main() {
    let result = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn arena_with_max(max_players: usize) -> Arena {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        Arena {
            password: None,
            advertiser: None,
            socket,
            manifest: Manifest {
                maps: Maps::new(123, 0, 0, 0, 0, 0, 0, 0, 0),
                simulation: SIMULATION_REVISION,
                capabilities: Capabilities::ARENA,
                profile: PlayerProfile::DEFAULT,
            },
            rules: Rules::DUEL,
            seed: 1,
            countdown_ms: 0,
            auto_start_ms: 0,
            countdown_started: None,
            countdown_fast: false,
            lobby_afk_ms: DEFAULT_LOBBY_AFK_MS,
            seed_bots: 0,
            required_version: MIN_COMPAT_VERSION,
            loading: false,
            loading_slots: [None; MAX_PLAYERS],
            loading_count: 0,
            warmup_enabled: false,
            loading_warmup: false,
            warmup_active: false,
            warmup_countdown_secs: 0,
            round_chat_out: Vec::new(),
            round_seats: [None; MAX_PLAYERS],
            seat_profiles: [PlayerProfile::DEFAULT; MAX_PLAYERS],
            roster_resends: [0; MAX_PLAYERS],
            last_roster_resend_ms: 0,
            last_winner: u8::MAX,
            last_kills: [0; MAX_PLAYERS],
            carnage_seq: 0,
            last_carnage: None,
            chat_seq: 0,
            chat_history: [None; LOBBY_CHAT_HISTORY],
            vote: None,
            kick_votes: [u8::MAX; MAX_PLAYERS],
            kick_bans: BTreeMap::new(),
            control_rates: BTreeMap::new(),
            banlist: BanList::disabled(),
            clients: core::array::from_fn(|_| None),
            max_players,
            last_discovery: None,
        }
    }

    #[test]
    fn directory_toggle_registration_and_live_status() {
        use directory::{decode, encode, Message::*, MAX_PACKET};
        let mut arena = arena_with_max(4);
        let listener = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_read_timeout(Some(Duration::from_millis(150))).unwrap();
        let mut tx = [0; MAX_PACKET];
        let mut rx = [0; MAX_PACKET];
        arena.advertiser = Some(Advertiser::new("arena", "us-east", None).unwrap());
        arena.discovery_reply(0, addr, encode(&mut tx, 5, Ping), false, false);
        let n = listener.recv(&mut rx).unwrap();
        let Some((5, Pong(info))) = decode(&rx[..n]) else {panic!()};
        assert_eq!(info.title(), "ARENA");
        arena.heartbeat(0, false, false);
        assert!(listener.recv(&mut rx).is_err(), "no master: never Register");
        arena.advertiser = Some(Advertiser::new("arena", "us-east", Some(&addr.to_string())).unwrap());
        arena.heartbeat(0, false, false);
        let (n, source) = listener.recv_from(&mut rx).unwrap();
        assert_eq!(source, arena.socket.local_addr().unwrap());
        let Some((0, Register(info))) = decode(&rx[..n]) else {panic!()};
        assert_eq!(info.title(), "ARENA");
        assert!(info.open && !info.playing);
        arena.heartbeat(14999, false, false);
        assert!(listener.recv(&mut rx).is_err());
        arena.discovery_reply(14999, addr, encode(&mut tx, 51, Challenge), false, false);
        let n = listener.recv(&mut rx).unwrap();
        assert_eq!(decode(&rx[..n]), Some((51, Ack)));
        for jip in [true, false] {
            arena.discovery_reply(15000, addr, encode(&mut tx, 6, Ping), true, jip);
            let n = listener.recv(&mut rx).unwrap();
            let Some((6, Pong(info))) = decode(&rx[..n]) else {panic!()};
            assert_eq!(info.open, jip);
            assert!(info.playing);
        }
        arena.heartbeat(15000, true, false);
        assert!(listener.recv(&mut rx).is_ok());
    }

    #[test]
    fn no_discovery_keeps_lan_ping_but_never_registers() {
        use directory::{decode, encode, Message::*, MAX_PACKET};
        let mut arena = arena_with_max(4);
        let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
        let master = UdpSocket::bind("127.0.0.1:0").unwrap();
        probe.set_read_timeout(Some(Duration::from_millis(150))).unwrap();
        master.set_read_timeout(Some(Duration::from_millis(150))).unwrap();
        let master_addr = master.local_addr().unwrap().to_string();
        arena.advertiser =
            Some(build_advertiser(false, "lan", "us-east", Some(&master_addr), None).unwrap());
        assert!(arena.advertiser.as_ref().unwrap().master.is_none());
        let mut tx = [0; MAX_PACKET];
        let mut rx = [0; MAX_PACKET];
        arena.discovery_reply(0, probe.local_addr().unwrap(), encode(&mut tx, 9, Ping), false, false);
        let n = probe.recv(&mut rx).unwrap();
        assert!(matches!(decode(&rx[..n]), Some((9, Pong(_)))));
        arena.heartbeat(0, false, false);
        arena.heartbeat(60_000, false, false);
        assert!(master.recv(&mut rx).is_err(), "--no-discovery must never Register");
        // Control: discovery enabled does register.
        arena.advertiser =
            Some(build_advertiser(true, "lan", "us-east", Some(&master_addr), None).unwrap());
        arena.heartbeat(0, false, false);
        let n = master.recv(&mut rx).unwrap();
        assert!(matches!(decode(&rx[..n]), Some((0, Register(_)))));
    }

    fn arena() -> Arena {
        arena_with_max(2)
    }

    #[test]
    fn duplicate_join_full_room_wrong_endpoint_and_replacement() {
        let mut game = arena();
        let clients: [UdpSocket; 3] =
            std::array::from_fn(|_| UdpSocket::bind("127.0.0.1:0").unwrap());
        let addr = |i: usize| clients[i].local_addr().unwrap();
        game.join(10, addr(0), 0, false);
        game.join(10, addr(0), 1, false);
        game.join(10, addr(2), 2, false);
        assert!(game.clients[1].is_none());
        game.join(11, addr(1), 3, false);
        game.join(12, addr(2), 4, false);
        let leave = |i: usize, game: &mut Arena| {
            let mut buf = [0; MAX_FRAME];
            let data = encode_client(&ClientMsg::Leave { client_id: 10 }, &mut buf).unwrap();
            clients[i]
                .send_to(data, game.socket.local_addr().unwrap())
                .unwrap();
            game.socket.set_nonblocking(false).unwrap();
            game.socket
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let (_, sender) = game.socket.peek_from(&mut buf).unwrap();
            assert_eq!(sender, addr(i));
            game.socket.set_nonblocking(true).unwrap();
            game.receive(5, None).unwrap();
        };
        leave(2, &mut game);
        assert_eq!(game.clients[0].as_ref().unwrap().id, 10);
        leave(0, &mut game);
        assert!(game.clients[0].is_none());
        game.join(12, addr(2), 6, false);
        assert_eq!(game.clients[0].as_ref().unwrap().id, 12);
        assert_eq!(game.clients[1].as_ref().unwrap().id, 11);
        game.poll(6050, None);
        assert!(game.clients[..2].iter().all(Option::is_none));
    }

    fn submit(
        c: &mut Client,
        sequence: u32,
        now: u32,
        session: u32,
        message: protocol::Message,
    ) -> protocol::Packet {
        let request = protocol::Packet {
            session,
            attempt: c.id,
            sequence,
            revision: if session == 0 { 0 } else { c.lobby.revision() },
            message,
        };
        let mut buf = [0; protocol::MAX_PACKET];
        let raw = request.encode(&mut buf).unwrap();
        c.admission
            .receive(&mut c.lobby, c.id, now, raw)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn password_is_opt_in_and_flag_beats_env_without_echoing() {
        assert_eq!(resolve_password(None, None), Ok(None));
        assert_eq!(resolve_password(Some(String::new()), None), Ok(None));
        assert_eq!(resolve_password(None, Some("\n".into())), Ok(None));
        assert_eq!(resolve_password(None, Some("MOSS 117\n".into())), Ok(Some(b"MOSS 117".to_vec())));
        assert_eq!(
            resolve_password(Some("flag".into()), Some("env".into())),
            Ok(Some(b"flag".to_vec()))
        );
        for bad in ["x".repeat(protocol::PASSWORD_MAX + 1), "caf\u{e9}".into(), "tab\there".into()] {
            let err = resolve_password(Some(bad.clone()), None).unwrap_err();
            assert!(!err.contains(&bad), "error must not echo the password");
        }
    }

    #[test]
    fn default_server_is_unlocked_and_password_locks_directory_info() {
        let mut s = arena_with_max(2);
        let ad = Advertiser::new("TEST", "LAN", None).unwrap();
        assert!(!s.server_info(&ad, false, false).locked);
        assert!(!s.new_admission().locked());
        s.password = Some(b"MOSS 117".to_vec());
        assert!(s.server_info(&ad, false, false).locked);
        assert!(s.new_admission().locked());
    }

    #[test]
    fn locked_server_admits_correct_password_and_refuses_wrong_or_missing() {
        use protocol::{password_token, Message::*, Refusal};
        let mut s = arena_with_max(4);
        s.password = Some(b"MOSS 117".to_vec());
        let manifest = s.manifest;
        let reply = |s: &mut Arena, id: u32, port: u16, pw: Option<&[u8]>| {
            s.join(id, SocketAddr::from(([127, 0, 0, 1], port)), 0, false);
            let slot = s.clients.iter().position(|c| c.as_ref().is_some_and(|c| c.id == id)).unwrap();
            let c = s.clients[slot].as_mut().unwrap();
            let hello = match pw {
                Some(pw) => HelloLocked { manifest, token: password_token(pw, id) },
                None => Hello(manifest),
            };
            submit(c, 1, 0, 0, hello).message
        };
        assert_eq!(reply(&mut s, 11, 32001, None), Reject(Refusal::Password));
        assert_eq!(reply(&mut s, 12, 32002, Some(b"moss 117")), Reject(Refusal::Password));
        assert!(matches!(reply(&mut s, 13, 32003, Some(b"MOSS 117")), Offer(_)));
        // Default (unlocked) server still admits a plain Hello.
        let mut open = arena_with_max(2);
        assert!(matches!(reply(&mut open, 14, 32004, None), Offer(_)));
    }

    fn loading_group(count: usize) -> (Arena, Vec<u32>) {
        use protocol::Message::*;
        let mut s = arena_with_max(count.max(2));
        let mut sessions = vec![0u32; count];
        for i in 0..count {
            s.join(
                11 + i as u32,
                SocketAddr::from(([127, 0, 0, 1], 31000 + i as u16)),
                0,
                false,
            );
            let c = s.clients[i].as_mut().unwrap();
            let mut manifest = s.manifest;
            let name = format!("P{}", i + 1);
            manifest.profile = PlayerProfile::from_bytes(name.as_bytes(), i as u8);
            let offer = submit(c, 1, 0, 0, Hello(manifest));
            sessions[i] = offer.session;
            submit(c, 2, 1, offer.session, Accept);
            c.joined = Some(c.lobby.profile(Seat::Guest));
            submit(c, 3, 2, offer.session, Ready(true));
        }
        assert!(s.poll(3, None).is_none());
        assert!(s.loading);
        (s, sessions)
    }

    fn loading_pair() -> (Arena, [u32; 2]) {
        let (s, sessions) = loading_group(2);
        (s, [sessions[0], sessions[1]])
    }

    #[test]
    fn departure_keeps_identity_and_clears_vote_before_seat_reuse() {
        use protocol::Message::*;
        let mut s = arena_with_max(2);
        let addr = SocketAddr::from(([127, 0, 0, 1], 31920));
        s.vote = ActiveVote::new(&[Map::BattleCreek, Map::BloodGulch], 0, 0);
        for id in 11..15 {
            s.join(id, addr, 0, false);
            let c = s.clients[0].as_mut().unwrap();
            assert!(c.joined.is_none());
            assert_eq!(s.vote.as_ref().unwrap().state_for(0, 10).my_vote, u8::MAX);
            let mut manifest = s.manifest;
            manifest.profile = PlayerProfile::from_bytes(format!("P{id}").as_bytes(), 0);
            let offer = submit(c, 1, 0, 0, Hello(manifest));
            submit(c, 2, 1, offer.session, Accept);
            c.joined = Some(c.lobby.profile(Seat::Guest));
            s.roster_resends[0] = 3;
            let vote = s.vote.as_mut().unwrap();
            vote.votes[0] = 1;
            vote.last_sent_sec = 10;
            c.admission.disconnect(&mut c.lobby);
            assert!(!c.lobby.has_guest());
            assert_eq!(c.joined, Some(manifest.profile));
            s.disconnect(0, None);
            assert!(!s.release_client(0));
            let vote = s.vote.as_ref().unwrap();
            assert_eq!(vote.state_for(0, 10).counts, [0; 3]);
            assert_eq!(vote.last_sent_sec, u8::MAX);
            assert_eq!(s.roster_resends[0], 0);
        }
    }

    #[test]
    fn departure_during_load_invalidates_the_survivors_ticket_and_reopens_the_seat() {
        let (mut s, _) = loading_pair();
        let old = s.clients[1].as_mut().unwrap().lobby.take_load().unwrap();
        s.disconnect(0, None);
        assert!(s.poll(10, None).is_none());
        let remaining = &mut s.clients[1].as_mut().unwrap().lobby;
        assert!(!remaining.load_pending(old, 10));
        assert!(!remaining.loading());
        assert!(!remaining.is_ready(Seat::Guest));
        assert_eq!(remaining.profile(Seat::Host), s.manifest.profile);
        s.join(71, SocketAddr::from(([127, 0, 0, 1], 31003)), 11, false);
        assert_eq!(s.clients[0].as_ref().unwrap().id, 71);
        assert_eq!(s.clients[1].as_ref().unwrap().id, 12);
    }

    fn confirmed_group(count: usize) -> (Arena, Launch) {
        use protocol::Message::Progress;
        let (mut s, sessions) = loading_group(count);
        let get = |s: &Arena, i: usize| s.clients[i].as_ref().unwrap().lobby.load_status().unwrap();
        let progress = |s: &mut Arena, i: usize, seq: u32, now: u32, stage: LoadStage| {
            let t = get(s, i).ticket;
            submit(
                s.clients[i].as_mut().unwrap(),
                seq,
                now,
                sessions[i],
                Progress {
                    round: t.round,
                    digest: t.digest,
                    stage,
                },
            );
        };
        for i in 0..count {
            progress(&mut s, i, 4, 100 + i as u32, LoadStage::Loaded);
            if i + 1 < count {
                assert!(s.poll(6500, None).is_none());
                assert!(!get(&s, 0).local_loaded);
            }
        }
        assert!(s.poll(6502, None).is_none());
        for i in 0..count {
            assert!(get(&s, i).local_loaded);
            progress(&mut s, i, 5, 6503, LoadStage::Confirmed);
        }
        let launch = s.poll(6504, None).unwrap();
        assert_eq!(launch.count, count);
        (s, launch)
    }

    #[test]
    fn three_six_and_eight_player_lobbies_sync_roster_and_launch_together() {
        for count in [3, 6, 8] {
            let (s, launch) = confirmed_group(count);
            assert_eq!(launch.count, count);
            for i in 0..count {
                let roster = s.clients[i].as_ref().unwrap().lobby.arena_roster().unwrap();
                assert_eq!(roster.count as usize, count);
                assert_eq!(roster.local_seat as usize, i);
                assert_eq!(roster.slots[i].as_str(), format!("P{}", i + 1));
            }
        }
    }

    #[test]
    fn postgame_departure_clears_the_old_winner_without_closing_the_arena() {
        let (mut s, launch) = confirmed_group(2);
        s.last_winner = 0;
        s.last_kills = [15, 1, 0, 0, 0, 0, 0, 0];
        for r in 0..2 {
            let t = launch.tickets[r].unwrap();
            let room = &mut s.clients[r].as_mut().unwrap().lobby;
            room.finish_arena_round(t);
            assert!(!room.loading() && !room.is_ready(Seat::Guest));
        }
        s.loading = false;
        assert!(s.poll(6505, None).is_none());
        assert_eq!(
            s.clients[1]
                .as_ref()
                .unwrap()
                .lobby
                .arena_roster()
                .unwrap()
                .last_winner,
            0
        );
        s.disconnect(0, None);
        assert!(s.poll(6506, None).is_none());
        let survivor = &s.clients[1].as_ref().unwrap().lobby;
        assert_eq!(survivor.arena_roster().unwrap().last_winner, u8::MAX);
        assert_eq!(survivor.profile(Seat::Host), s.manifest.profile);
        assert!(!survivor.is_ready(Seat::Host));
    }

    #[test]
    fn slow_load_and_cancel_reset_both_clients_and_reject_stale_results() {
        let (mut s, launch) = confirmed_group(2);
        s.disconnect(0, None);
        let c = s.clients[1].as_mut().unwrap();
        assert!(!c.lobby.loading() && !c.lobby.is_ready(Seat::Guest));
        let t1 = launch.tickets[1].unwrap();
        let result = play::RoundResult::from_totals(t1, 800, [0, 15], [15, 0]).unwrap();
        c.lobby.finish_round(t1, result);
        assert_eq!(c.lobby.last_result(), None);
    }

    #[test]
    fn lobby_five_second_countdown_cancels_on_join_and_unready() {
        use protocol::Message::*;
        let mut s = arena_with_max(4);
        s.countdown_ms = 5000;
        let mut sessions = [0u32; 3];
        for i in 0..2 {
            s.join(
                21 + i as u32,
                SocketAddr::from(([127, 0, 0, 1], 32000 + i as u16)),
                0,
                false,
            );
            let c = s.clients[i].as_mut().unwrap();
            let mut m = s.manifest;
            m.profile = PlayerProfile::from_bytes(format!("P{}", i + 1).as_bytes(), i as u8);
            let offer = submit(c, 1, 0, 0, Hello(m));
            sessions[i] = offer.session;
            submit(c, 2, 1, offer.session, Accept);
            c.joined = Some(c.lobby.profile(Seat::Guest));
            submit(c, 3, 2, offer.session, Ready(true));
        }
        // Starts 5s countdown at t=100, does NOT load yet.
        assert!(s.poll(100, None).is_none());
        assert!(!s.loading);
        assert_eq!(
            s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap().countdown_secs,
            5
        );
        // Counts down 4, 3, 2...
        assert!(s.poll(1200, None).is_none());
        assert_eq!(
            s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap().countdown_secs,
            4
        );
        assert!(s.poll(3100, None).is_none());
        assert_eq!(
            s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap().countdown_secs,
            2
        );
        assert!(!s.loading);

        // Player 3 joins during countdown -> cancels immediately!
        s.join(23, SocketAddr::from(([127, 0, 0, 1], 32002)), 3200, false);
        assert!(s.countdown_started.is_none());
        assert!(s.poll(3300, None).is_none());
        assert!(!s.loading);
        assert_eq!(
            s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap().countdown_secs,
            0
        );

        // Player 3 accepts and presses Ready -> fresh 5s countdown starts for all 3!
        let c2 = s.clients[2].as_mut().unwrap();
        let mut m2 = s.manifest;
        m2.profile = PlayerProfile::from_bytes(b"P3", 2);
        let offer = submit(c2, 1, 3400, 0, Hello(m2));
        sessions[2] = offer.session;
        submit(c2, 2, 3410, offer.session, Accept);
        c2.joined = Some(c2.lobby.profile(Seat::Guest));
        submit(c2, 3, 3420, offer.session, Ready(true));

        assert!(s.poll(3500, None).is_none());
        assert!(!s.loading);
        assert_eq!(
            s.clients[2].as_ref().unwrap().lobby.arena_roster().unwrap().countdown_secs,
            5
        );

        // Player 2 unreadies -> cancels countdown again!
        submit(s.clients[0].as_mut().unwrap(), 4, 4600, sessions[0], Ready(true));
        submit(s.clients[1].as_mut().unwrap(), 4, 4600, sessions[1], Ready(false));
        assert!(s.poll(4700, None).is_none());
        assert!(!s.loading);
        assert_eq!(
            s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap().countdown_secs,
            0
        );

        // Player 2 readies again -> after 5000ms elapses (with normal lobby heartbeats), all 3 load!
        submit(s.clients[1].as_mut().unwrap(), 5, 4800, sessions[1], Ready(true));
        assert!(s.poll(5000, None).is_none());
        assert!(!s.loading);
        // Normal guest Ready refresh heartbeat keeps contact alive during the 5s countdown.
        for i in 0..3 {
            submit(s.clients[i].as_mut().unwrap(), 6 + i as u32, 7500, sessions[i], Ready(true));
        }
        assert!(s.poll(9999, None).is_none());
        assert!(!s.loading);
        assert!(s.poll(10000, None).is_none());
        assert!(s.loading);
        assert_eq!(s.loading_count, 3);
    }

    #[test]
    fn team_switching_and_balancing_gates_launch_and_preserves_chosen_teams() {
        use protocol::Message::*;
        let mut s = arena_with_max(4);
        s.rules.mode = MpMode::TeamSlayer;
        s.countdown_ms = 0;

        let mut sessions = [0u32; 3];
        for i in 0..3 {
            s.join(
                41 + i as u32,
                SocketAddr::from(([127, 0, 0, 1], 33000 + i as u16)),
                i as u32 * 10,
                false,
            );
            let mut m = s.manifest;
            m.profile = PlayerProfile::from_bytes(format!("T{}", i + 1).as_bytes(), i as u8);
            let offer = {
                let c = s.clients[i].as_mut().unwrap();
                submit(c, 1, 10 + i as u32 * 10, 0, Hello(m))
            };
            sessions[i] = offer.session;
            {
                let c = s.clients[i].as_mut().unwrap();
                submit(c, 2, 15 + i as u32 * 10, offer.session, Accept);
                c.joined = Some(c.lobby.profile(Seat::Guest));
            }
            let assigned = s.balanced_team_for_join(i);
            s.clients[i].as_mut().unwrap().team = assigned;
        }
        // Auto-balance on join -> 0: Red, 1: Blue, 2: Red (RED 2 / BLUE 1).
        assert_eq!(s.clients[0].as_ref().unwrap().team, 0);
        assert_eq!(s.clients[1].as_ref().unwrap().team, 1);
        assert_eq!(s.clients[2].as_ref().unwrap().team, 0);
        assert!(s.lobby_teams_balanced());

        // Seat 1 (Blue) switches to Red via SwitchTeam(0) -> RED 3 / BLUE 0 (imbalanced!).
        {
            let c1 = s.clients[1].as_mut().unwrap();
            submit(c1, 3, 100, sessions[1], SwitchTeam(0));
            assert_eq!(c1.lobby.take_team_request(), Some(0));
            c1.team = 0;
        }
        assert!(!s.lobby_teams_balanced());
        // Even if all 3 ready up, imbalanced teams MUST block launch!
        for i in 0..3 {
            submit(s.clients[i].as_mut().unwrap(), 4, 110, sessions[i], Ready(true));
        }
        assert!(s.poll(120, None).is_none());
        assert!(!s.loading);
        let roster = s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap();
        assert_eq!(roster.team_counts(), (3, 0));
        assert!(!roster.teams_balanced());

        // Seat 0 switches to Blue -> RED 2 / BLUE 1 (balanced!), readies up -> launches with seat 0 on Blue!
        {
            let c0 = s.clients[0].as_mut().unwrap();
            submit(c0, 5, 130, sessions[0], SwitchTeam(1));
            assert_eq!(c0.lobby.take_team_request(), Some(1));
            c0.team = 1;
            submit(c0, 6, 140, sessions[0], Ready(true));
        }
        assert!(s.lobby_teams_balanced());
        assert!(s.poll(150, None).is_none());
        assert!(s.loading);
        let roster = s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap();
        assert_eq!(roster.team_counts(), (2, 1));
        assert_eq!(roster.team(0), 1);
        assert_eq!(roster.team(1), 0);
        assert_eq!(roster.team(2), 0);
    }

    #[test]
    fn map_vote_tallies_tiebreaks_and_locks_winner() {
        use protocol::Message::*;
        let mut s = arena_with_max(3);
        let playlist = [Map::BattleCreek, Map::BloodGulch, Map::HangEmHigh];
        s.vote = ActiveVote::new(&playlist, 0, 1000);
        let mut sessions = [0u32; 2];
        for i in 0..2 {
            s.join(61 + i as u32, SocketAddr::from(([127, 0, 0, 1], 34000 + i as u16)), 1000, false);
            let c = s.clients[i].as_mut().unwrap();
            let offer = submit(c, 1, 1000, 0, Hello(s.manifest));
            sessions[i] = offer.session;
            submit(c, 2, 1010, offer.session, Accept);
            c.joined = Some(c.lobby.profile(Seat::Guest));
        }
        // Cast two votes for BloodGulch (option 1) -> finishes early without waiting 15s!
        for i in 0..2 {
            let c = s.clients[i].as_mut().unwrap();
            submit(c, 3, 1020, sessions[i], CastVote(1));
            assert_eq!(c.lobby.take_vote_request(), Some(1));
            s.vote.as_mut().unwrap().votes[i] = 1;
        }
        assert_eq!(s.tick_vote(1050, false), Some(Map::BloodGulch));
        assert!(s.vote.is_none());

        // Tie-break: option 0 vs option 2 -> earliest option (BattleCreek) wins when timer expires.
        s.vote = ActiveVote::new(&playlist, 0, 2000);
        s.vote.as_mut().unwrap().votes[0] = 0;
        s.vote.as_mut().unwrap().votes[1] = 2;
        assert_eq!(s.tick_vote(17_000, false), Some(Map::BattleCreek));

        // 6-map playlists dynamically slide the 3-slot vote window across all maps.
        let all_six = [
            Map::BattleCreek,
            Map::BloodGulch,
            Map::HangEmHigh,
            Map::ChillOut,
            Map::Wizard,
            Map::Damnation,
        ];
        let v3 = ActiveVote::new(&all_six, 3, 3000).unwrap();
        assert_eq!(v3.options, [Map::ChillOut as u8, Map::Wizard as u8, Map::Damnation as u8]);
        let v5 = ActiveVote::new(&all_six, 5, 4000).unwrap();
        assert_eq!(v5.options, [Map::Damnation as u8, Map::BattleCreek as u8, Map::BloodGulch as u8]);

        // Open map vote MUST hold all-ready launch until the vote finishes (never cuts off voting!).
        s.vote = ActiveVote::new(&playlist, 0, 5000);
        s.countdown_ms = 0;
        for i in 0..2 {
            let c = s.clients[i].as_mut().unwrap();
            let rev = c.lobby.revision();
            c.lobby.set_ready(Seat::Guest, rev, true).unwrap();
        }
        assert!(s.poll(5050, None).is_none(), "Open map vote must hold match launch even when all ready");
        assert!(!s.loading, "Load barrier must NOT start while map vote is open");
        assert!(s.countdown_started.is_none());
        // Once both players vote, vote locks immediately and next poll starts the load barrier!
        s.vote.as_mut().unwrap().votes[0] = 2;
        s.vote.as_mut().unwrap().votes[1] = 2;
        assert_eq!(s.tick_vote(5100, false), Some(Map::HangEmHigh));
        assert!(s.vote.is_none());
        let _ = s.poll(5150, None);
        assert!(s.loading, "Load barrier must start immediately once map vote closes");
    }

    #[test]
    fn version_rejection_advertises_required_version_and_parse_version_works() {
        let v = parse_version("ALPHA:1.0.1").unwrap();
        assert_eq!(
            v,
            GameVersion {
                phase: ReleasePhase::Alpha,
                major: 1,
                minor: 0,
                patch: 1
            }
        );
        let mut s = arena_with_max(2);
        s.required_version = v;
        s.manifest.simulation = SIMULATION_REVISION + 1;
        s.join(90, SocketAddr::from(([127, 0, 0, 1], 33000)), 0, false);
        let c = s.clients[0].as_mut().unwrap();
        let mut old = s.manifest;
        old.simulation = SIMULATION_REVISION;
        let reply = submit(c, 1, 10, 0, protocol::Message::Hello(old));
        assert_eq!(
            reply.message,
            protocol::Message::RejectVersion {
                required: v,
                revision: SIMULATION_REVISION + 1,
            }
        );
    }

    #[test]
    fn auto_start_lobby_countdown_speeds_up_on_all_ready_and_resets_on_changes() {
        use protocol::Message::*;
        let mut s = arena_with_max(4);
        s.countdown_ms = 5_000;
        s.auto_start_ms = DEFAULT_AUTO_START_MS;
        let mut sessions = [0u32; 3];
        for i in 0..2 {
            s.join(
                101 + i as u32,
                SocketAddr::from(([127, 0, 0, 1], 35000 + i as u16)),
                1000,
                false,
            );
            let c = s.clients[i].as_mut().unwrap();
            let mut m = s.manifest;
            m.profile = PlayerProfile::from_bytes(format!("A{}", i + 1).as_bytes(), i as u8);
            let offer = submit(c, 1, 1000, 0, Hello(m));
            sessions[i] = offer.session;
            submit(c, 2, 1010, offer.session, Accept);
            c.joined = Some(c.lobby.profile(Seat::Guest));
        }
        // Neither player pressed Ready, yet >=2 joined players starts the 25s auto-start countdown.
        assert!(s.poll(1050, None).is_none());
        assert!(!s.loading);
        assert_eq!(
            s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap().countdown_secs,
            25
        );
        // After 10s (with 2.5s lobby keepalives), countdown is at 15s.
        let mut seq = 3u32;
        for step in 1..=4 {
            let t = 1050 + step * 2_500;
            for i in 0..2 {
                submit(s.clients[i].as_mut().unwrap(), seq, t, sessions[i], Ready(false));
            }
            seq += 1;
            assert!(s.poll(t, None).is_none());
        }
        assert_eq!(
            s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap().countdown_secs,
            15
        );
        // Both players press Ready -> drops immediately from 15s to 5s!
        for i in 0..2 {
            submit(s.clients[i].as_mut().unwrap(), seq, 11_100, sessions[i], Ready(true));
        }
        seq += 1;
        assert!(s.poll(11_150, None).is_none());
        assert_eq!(
            s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap().countdown_secs,
            5
        );
        assert!(s.countdown_fast);

        // Player 1 unreadies -> cancels 5s fast countdown and resets to fresh 25s auto-start!
        submit(s.clients[0].as_mut().unwrap(), seq, 12_000, sessions[0], Ready(false));
        seq += 1;
        assert!(s.poll(12_100, None).is_none());
        assert!(!s.countdown_fast);
        assert_eq!(
            s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap().countdown_secs,
            25
        );

        // Let the full 25s auto-start elapse (with 2.5s lobby heartbeats) -> force-launches even though P1 isn't ready!
        for step in 1..=9 {
            let t = 12_100 + step * 2_500;
            submit(s.clients[0].as_mut().unwrap(), seq, t, sessions[0], Ready(false));
            submit(s.clients[1].as_mut().unwrap(), seq, t, sessions[1], Ready(true));
            seq += 1;
            assert!(s.poll(t, None).is_none());
            assert!(!s.loading);
        }
        submit(s.clients[0].as_mut().unwrap(), seq, 37_000, sessions[0], Ready(false));
        submit(s.clients[1].as_mut().unwrap(), seq, 37_000, sessions[1], Ready(true));
        assert!(s.poll(37_100, None).is_none());
        assert!(s.loading);
        assert_eq!(s.loading_count, 2);
    }

    #[test]
    fn lobby_has_no_afk_kick_while_waiting() {
        use protocol::Message::*;
        assert_eq!(DEFAULT_LOBBY_AFK_MS, 0);
        let mut s = arena_with_max(4);
        s.auto_start_ms = 0;
        let mut sessions = [0u32; 2];
        for i in 0..2 {
            s.join(
                111 + i as u32,
                SocketAddr::from(([127, 0, 0, 1], 36000 + i as u16)),
                1000,
                false,
            );
            let c = s.clients[i].as_mut().unwrap();
            let offer = submit(c, 1, 1000, 0, Hello(s.manifest));
            sessions[i] = offer.session;
            submit(c, 2, 1010, offer.session, Accept);
            c.joined = Some(c.lobby.profile(Seat::Guest));
            c.lobby_active_ms = 1010;
        }
        // Seat 1 readies up; seat 0 sits unready past 60s and must stay connected.
        submit(s.clients[1].as_mut().unwrap(), 3, 2000, sessions[1], Ready(true));
        let mut seq = 4u32;
        for step in 1..=30 {
            let t = 1010 + step * 2_500; // up to 76_010 (> 60s)
            submit(s.clients[0].as_mut().unwrap(), seq, t, sessions[0], Ready(false));
            submit(s.clients[1].as_mut().unwrap(), seq, t, sessions[1], Ready(true));
            seq += 1;
            let _ = s.poll(t, None);
            assert!(s.clients[0].is_some(), "unready seat 0 must not be AFK-kicked in lobby (t={t})");
            assert!(s.clients[1].is_some());
        }
        assert!(
            s.clients[1].as_ref().unwrap().lobby.is_ready(Seat::Guest),
            "ready seat 1 must stay Ready"
        );
    }

    #[test]
    fn quick_reconnect_from_same_nat_addr_replaces_stale_ghost_slot() {
        let mut s = arena_with_max(4);
        let addr = SocketAddr::from(([127, 0, 0, 1], 36500));
        s.join(1001, addr, 1000, false);
        assert_eq!(s.clients[0].as_ref().unwrap().id, 1001);
        // Unjoined ghost is immediately replaced by a fresh reconnect from the same SocketAddr.
        s.join(2002, addr, 1100, false);
        assert_eq!(s.clients[0].as_ref().unwrap().id, 2002);
        // Once joined and actively talking, a spoofed/duplicate join within 2.5s is still rejected.
        s.clients[0].as_mut().unwrap().joined = Some(PlayerProfile::DEFAULT);
        s.clients[0].as_mut().unwrap().last = 1100;
        s.join(3003, addr, 2000, false);
        assert_eq!(s.clients[0].as_ref().unwrap().id, 2002);
        // After >=2.5s of silence (dropped Leave packet), reconnect succeeds cleanly.
        s.join(3003, addr, 3700, false);
        assert_eq!(s.clients[0].as_ref().unwrap().id, 3003);
    }

    #[test]
    fn lobby_chat_broadcasts_rate_limits_and_replays_history_on_join() {
        use protocol::Message::*;
        let mut s = arena_with_max(4);
        let mut sessions = [0u32; 2];
        for i in 0..2 {
            s.join(
                500 + i as u32,
                SocketAddr::from(([127, 0, 0, 1], 37000 + i as u16)),
                1000,
                false,
            );
            let c = s.clients[i].as_mut().unwrap();
            let mut m = s.manifest;
            m.profile = PlayerProfile::from_bytes(if i == 0 { b"ALEX" } else { b"CHIEF" }, i as u8);
            let offer = submit(c, 1, 1000, 0, Hello(m));
            sessions[i] = offer.session;
            submit(c, 2, 1010, offer.session, Accept);
            c.joined = Some(c.lobby.profile(Seat::Guest));
            c.lobby.set_arena_roster(Some(ArenaRoster { count: 2, local_seat: i as u8, ..ArenaRoster::EMPTY }));
        }
        // Seat 0 sends a chat message via wire packet -> stored on server and pushed to all joined clients.
        let chat = ChatText::from_str("ready up!").unwrap();
        let c0 = s.clients[0].as_mut().unwrap();
        let _ = submit(c0, 3, 2000, sessions[0], SendChat(chat));
        let queued = c0.lobby.take_chat_request().unwrap();
        assert_eq!(queued.as_str(), "READY UP!");
        s.chat_seq = 1;
        let entry = LobbyChat::from_profile(1, s.clients[0].as_ref().unwrap().lobby.profile(Seat::Guest), queued);
        s.broadcast_lobby_chat(entry);
        assert_eq!(s.chat_history[0].unwrap().text_str(), "READY UP!");
        assert_eq!(s.clients[0].as_ref().unwrap().lobby.chat_log()[0].unwrap().sender_str(), "ALEX");
        assert_eq!(s.clients[1].as_ref().unwrap().lobby.chat_log()[0].unwrap().text_str(), "READY UP!");
    }

    #[test]
    fn banlist_parses_hot_reloads_and_kicks_connected_clients() {
        let parsed = BanList::parse(
            "# comment line\n\n  198.51.100.42  # troll\n2001:db8::1\nnot-an-ip\n",
        );
        let bad_ip: IpAddr = "198.51.100.42".parse().unwrap();
        let bad_v6: IpAddr = "2001:db8::1".parse().unwrap();
        let good_ip: IpAddr = "198.51.100.7".parse().unwrap();
        assert!(parsed.contains(&bad_ip));
        assert!(parsed.contains(&bad_v6));
        assert!(!parsed.contains(&good_ip));
        assert_eq!(parsed.len(), 2);

        let path = std::env::temp_dir().join(format!(
            "halo_server_banlist_test_{}.txt",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, "# empty\n").unwrap();

        let mut s = arena_with_max(4);
        s.banlist = BanList::from_path(Some(path.clone()));
        s.banlist.last_check_ms = 1000;
        assert!(!s.banlist.is_banned(bad_ip));

        // Connect both clients before bad_ip is added to the banlist.
        s.join(10, SocketAddr::new(bad_ip, 40001), 1000, false);
        s.join(11, SocketAddr::new(good_ip, 40002), 1000, false);
        assert!(s.clients[0].is_some());
        assert!(s.clients[1].is_some());

        // Hot-reload banlist after adding bad_ip: kicks seat 0, keeps seat 1, blocks rejoin.
        std::fs::write(&path, "198.51.100.42 # spammer\n").unwrap();
        assert!(!s.banlist.maybe_reload(1500), "poll interval should throttle stat calls");
        assert!(s.banlist.maybe_reload(2500));
        s.kick_banned(None);
        assert!(s.clients[0].is_none(), "banned client must be kicked");
        assert!(s.clients[1].is_some(), "unbanned client must remain connected");
        s.join(12, SocketAddr::new(bad_ip, 40003), 2600, false);
        assert!(s.clients[0].is_none(), "banned IP must not be able to rejoin");

        // Removing the file clears active bans on reload.
        let _ = std::fs::remove_file(&path);
        assert!(s.banlist.maybe_reload(4000));
        assert!(!s.banlist.is_banned(bad_ip));
    }

    #[test]
    fn lobby_chat_cooldown_is_two_seconds() {
        use protocol::Message::*;
        assert_eq!(CHAT_COOLDOWN_MS, 2_000);
        let mut s = arena_with_max(2);
        let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let client_addr = client_sock.local_addr().unwrap();
        let server_addr = s.socket.local_addr().unwrap();
        s.join(700, client_addr, 1000, false);
        let session = {
            let c = s.clients[0].as_mut().unwrap();
            let offer = submit(c, 1, 1000, 0, Hello(s.manifest));
            submit(c, 2, 1010, offer.session, Accept);
            c.joined = Some(c.lobby.profile(Seat::Guest));
            c.lobby.set_arena_roster(Some(ArenaRoster {
                count: 1,
                local_seat: 0,
                ..ArenaRoster::EMPTY
            }));
            offer.session
        };

        let send_chat = |s: &Arena, seq: u32, text: &str| {
            let mut pbuf = [0u8; protocol::MAX_PACKET];
            let mut fbuf = [0u8; MAX_FRAME];
            let chat = ChatText::from_str(text).unwrap();
            let pkt = protocol::Packet {
                session,
                attempt: 700,
                sequence: seq,
                revision: s.clients[0].as_ref().unwrap().lobby.revision(),
                message: SendChat(chat),
            };
            let payload = pkt.encode(&mut pbuf).unwrap();
            let frame = encode_client(
                &ClientMsg::Data {
                    src_id: 700,
                    dst_id: ID,
                    payload,
                },
                &mut fbuf,
            )
            .unwrap();
            client_sock.send_to(frame, server_addr).unwrap();
        };

        let deliver = |s: &mut Arena, seq: u32, now: u32, text: &str| {
            send_chat(s, seq, text);
            while s.clients[0].as_ref().unwrap().last < now {
                s.receive(now, None).unwrap();
                std::hint::spin_loop();
            }
        };

        // 1st message accepted at t=2000.
        deliver(&mut s, 3, 2000, "first");
        assert_eq!(s.chat_seq, 1);

        // 2nd message at t=3900 (1.9s later) rejected.
        deliver(&mut s, 4, 3900, "too fast");
        assert_eq!(s.chat_seq, 1);

        // 3rd message at t=4000 (2.0s later) accepted.
        deliver(&mut s, 5, 4000, "allowed");
        assert_eq!(s.chat_seq, 2);
        assert_eq!(s.chat_history[0].unwrap().text_str(), "FIRST");
        assert_eq!(s.chat_history[1].unwrap().text_str(), "ALLOWED");
    }

    #[test]
    fn vote_to_kick_requires_majority_kicks_and_applies_cooldown() {
        use protocol::Message::*;
        let mut s = arena_with_max(4);
        for i in 0..3 {
            let ip = IpAddr::from([198, 51, 100, 10 + i as u8]);
            s.join(900 + i as u32, SocketAddr::new(ip, 41000 + i as u16), 1000, false);
            let c = s.clients[i].as_mut().unwrap();
            let mut m = s.manifest;
            m.profile = PlayerProfile::from_bytes(
                match i { 0 => b"ALICE", 1 => b"BOB", _ => b"TROLL" },
                i as u8,
            );
            let offer = submit(c, 1, 1000, 0, Hello(m));
            submit(c, 2, 1010, offer.session, Accept);
            c.joined = Some(c.lobby.profile(Seat::Guest));
        }
        // 1/2 votes is not yet a majority (3 players -> needs 2 votes).
        s.handle_kick_vote(0, 2, 2000, None);
        assert!(s.clients[2].is_some(), "single vote must not kick yet");
        // Self-kick is ignored.
        s.handle_kick_vote(2, 2, 2100, None);
        assert!(s.clients[2].is_some());
        // 2nd vote hits majority (2/2) -> kicks seat 2 & blocks IP for 60s.
        s.handle_kick_vote(1, 2, 2200, None);
        assert!(s.clients[2].is_none(), "majority vote must kick target");
        let troll_ip = IpAddr::from([198, 51, 100, 12]);
        s.join(999, SocketAddr::new(troll_ip, 41099), 30_000, false);
        assert!(s.clients[2].is_none(), "kicked IP must stay blocked during 60s cooldown");
        // After 60s cooldown expires, rejoin is permitted again.
        s.join(999, SocketAddr::new(troll_ip, 41099), 65_000, false);
        assert!(s.clients[2].is_some(), "kicked IP can rejoin after cooldown expires");
    }

    /// Warmup Arena: auto-ready launch, always-open joins, countdown, chat bridge and abort.
    mod warmup_arena {
        use super::*;
        use halo_net::play::{Body, Packet, MAX_BYTES};
        use protocol::Message::{Accept, Hello, Progress, Ready};

        fn packs() -> Option<(Vec<u8>, Vec<u8>)> {
            let dir = std::env::var("HALO_TEST_PACKS").ok()?;
            Some((
                std::fs::read(format!("{dir}/beavercreek/bsp0.hpak")).unwrap(),
                std::fs::read(format!("{dir}/beavercreek/props.hpak")).unwrap(),
            ))
        }

        fn sock() -> UdpSocket {
            let s = UdpSocket::bind("127.0.0.1:0").unwrap();
            s.set_read_timeout(Some(Duration::from_millis(150))).unwrap();
            s
        }

        /// Join + Hello + Accept (+ Ready) one client into the next free slot; returns its session.
        fn admit(s: &mut Arena, id: u32, addr: SocketAddr, ready: bool) -> u32 {
            s.join(id, addr, 0, false);
            let slot = s.clients.iter().position(|c| c.as_ref().is_some_and(|c| c.id == id)).unwrap();
            let c = s.clients[slot].as_mut().unwrap();
            let mut m = s.manifest;
            m.profile = PlayerProfile::from_bytes(format!("P{}", slot + 1).as_bytes(), slot as u8);
            let offer = submit(c, 1, 0, 0, Hello(m));
            submit(c, 2, 1, offer.session, Accept);
            c.joined = Some(c.lobby.profile(Seat::Guest));
            if ready {
                submit(c, 3, 2, offer.session, Ready(true));
            }
            offer.session
        }

        fn warm_arena(max: usize) -> Arena {
            let mut s = arena_with_max(max);
            s.warmup_enabled = true;
            s.countdown_ms = 5_000;
            s.auto_start_ms = 25_000;
            s
        }

        fn rules_ticket(i: usize) -> LoadTicket {
            LoadTicket {
                session: i as u32 + 1, attempt: 1, revision: 1, round: 1, digest: 1,
                rules: Rules::DUEL, seat: Seat::Host,
            }
        }

        /// Warmup round whose seats `0..humans` are the arena's clients `0..humans`.
        fn round_for<'a>(
            s: &mut Arena,
            world: &'a mut World,
            bsp: &'a [u8],
            props: &'a [u8],
            humans: usize,
        ) -> Round<'a> {
            let duel = Duel::from_map_arena(world, Rules::DUEL, 2, 0, 0, bsp, props).unwrap();
            let mut tickets = [None; MAX_PLAYERS];
            for i in 0..humans {
                tickets[i] = Some(rules_ticket(i));
                s.round_seats[i] = Some(i);
            }
            s.warmup_active = true;
            Round::new_warmup(duel, &[], s.max_players, 2, 0, false, tickets, 123)
        }

        fn echo(g: &mut Round<'_>, seat: usize, now: u32) {
            let mut buf = [0; MAX_BYTES];
            let pkt = Packet { start: g.start(), tick: now - 30, body: Body::PingEcho };
            let bytes = pkt.encode(g.tickets[seat].unwrap(), &mut buf).unwrap();
            g.receive(seat, bytes, now);
        }

        fn drain(sock: &UdpSocket, ticket: LoadTicket) -> Vec<Packet> {
            let client = LoadTicket { seat: Seat::Guest, ..ticket };
            let mut out = Vec::new();
            let mut buf = [0; MAX_FRAME + 1];
            while let Ok(n) = sock.recv(&mut buf) {
                if let Some(ServerMsg::Data { payload, .. }) = decode_server(&buf[..n]) {
                    if let Some(p) = Packet::decode(client, payload) {
                        out.push(p);
                    }
                }
            }
            out
        }

        #[test]
        fn one_ready_human_launches_a_solo_warmup_and_unready_ones_wait_in_the_lobby() {
            let mut s = warm_arena(4);
            let a = admit(&mut s, 11, "127.0.0.1:33101".parse().unwrap(), true);
            admit(&mut s, 12, "127.0.0.1:33102".parse().unwrap(), false);
            assert!(s.poll(3, None).is_none());
            assert!(!s.loading, "READY alone must NOT force a player into Warmup");
            // Explicit opt-in: after READY, player selects WARMUP (Message::JoinWarmup).
            submit(s.clients[0].as_mut().unwrap(), 4, 3, a, protocol::Message::JoinWarmup);
            s.clients[0].as_mut().unwrap().wants_warmup =
                s.clients[0].as_mut().unwrap().lobby.take_warmup_request();
            assert!(s.poll(4, None).is_none());
            assert!(s.loading && s.loading_warmup, "READY -> WARMUP starts the warmup load");
            assert_eq!(s.loading_count, 1);
            assert_eq!(s.loading_slots[0], Some(0));
            assert!(s.clients[0].as_ref().unwrap().lobby.loading());
            assert!(!s.clients[1].as_ref().unwrap().lobby.loading(), "unready joiner stays out of the load");
            let get = |s: &Arena| s.clients[0].as_ref().unwrap().lobby.load_status().unwrap();
            let progress = |s: &mut Arena, seq: u32, now: u32, stage: LoadStage| {
                let t = get(s).ticket;
                submit(
                    s.clients[0].as_mut().unwrap(), seq + 1, now, a,
                    Progress { round: t.round, digest: t.digest, stage },
                );
            };
            progress(&mut s, 4, 100, LoadStage::Loaded);
            assert!(s.poll(6500, None).is_none());
            assert!(s.poll(6502, None).is_none());
            assert!(get(&s).local_loaded);
            progress(&mut s, 5, 6503, LoadStage::Confirmed);
            let launch = s.poll(6504, None).expect("solo warmup launches");
            assert!(launch.warmup && launch.count == 1);
            assert!(launch.tickets[0].is_some() && launch.tickets[1].is_none());
            assert_eq!(s.round_seats[0], Some(0));
            assert!(!s.loading_warmup, "flag consumed by the launch");
        }

        #[test]
        fn legacy_lobbies_still_need_two_ready_players() {
            let mut s = arena_with_max(4);
            assert!(!s.warmup_enabled);
            admit(&mut s, 11, "127.0.0.1:33111".parse().unwrap(), true);
            assert!(s.poll(3, None).is_none());
            assert!(!s.loading, "classic arena never launches a lone ready player");
        }

        #[test]
        fn joining_a_warmup_never_cancels_an_inflight_countdown() {
            let mut s = warm_arena(4);
            s.countdown_started = Some(100);
            s.countdown_fast = true;
            s.warmup_active = true;
            s.join(21, "127.0.0.1:33121".parse().unwrap(), 3_200, false);
            assert_eq!(s.countdown_started, Some(100), "3rd player joins mid-countdown");
            assert!(s.countdown_fast);
            // Outside warmup the classic lobby rule is unchanged: a join cancels.
            s.warmup_active = false;
            s.join(22, "127.0.0.1:33122".parse().unwrap(), 3_300, false);
            assert!(s.countdown_started.is_none());
        }

        #[test]
        fn warmup_countdown_runs_over_the_live_round_then_flips_live_without_stats() {
            let Some((bsp, props)) = packs() else { return };
            let mut s = warm_arena(4);
            for i in 0..2u32 {
                admit(&mut s, 31 + i, format!("127.0.0.1:{}", 33131 + i).parse().unwrap(), true);
            }
            let mut world = World::new([0.; 3], 0.);
            let mut g = round_for(&mut s, &mut world, &bsp, &props, 2);
            s.warmup_tick(1_000, &mut g);
            assert_eq!(s.warmup_countdown_secs, 5, "both auto-ready humans -> fast 5 s window");
            let r0 = s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap();
            assert!(r0.warmup && r0.in_progress);
            assert_eq!(r0.countdown_secs, 5);
            s.warmup_tick(3_100, &mut g);
            assert_eq!(s.warmup_countdown_secs, 3);
            // A third player connects mid-countdown: the clock keeps running.
            s.join(33, "127.0.0.1:33133".parse().unwrap(), 3_200, false);
            assert!(s.countdown_started.is_some());
            s.warmup_tick(5_000, &mut g);
            assert_eq!(s.warmup_countdown_secs, 1);
            // Zero reached but no ping echoes yet: hold on 1, stay Warmup.
            s.warmup_tick(6_001, &mut g);
            assert!(g.is_warmup());
            assert_eq!(s.warmup_countdown_secs, 1);
            echo(&mut g, 0, 6_100);
            echo(&mut g, 1, 6_100);
            s.warmup_tick(6_200, &mut g);
            assert_eq!((g.phase(), g.epoch()), (round::RoundPhase::Live, 1));
            assert!(!s.warmup_active);
            assert_eq!(s.warmup_countdown_secs, 0);
            assert!(s.countdown_started.is_none());
            let r0 = s.clients[0].as_ref().unwrap().lobby.arena_roster().unwrap();
            assert!(!r0.warmup && r0.in_progress && r0.countdown_secs == 0);
            // Warmup produced no match stats.
            assert_eq!(s.last_winner, u8::MAX);
            assert!(s.last_carnage.is_none() && s.carnage_seq == 0);
            assert_eq!(s.last_kills, [0; MAX_PLAYERS]);
            // The post-reset 3-2-1 refuses new doors but queues loaders.
            assert!(!g.is_warmup() && g.joins_queued() && !g.accepts_jip());
        }

        #[test]
        fn a_lone_human_never_starts_a_countdown_and_unready_widens_it_to_auto_start() {
            let Some((bsp, props)) = packs() else { return };
            let mut s = warm_arena(4);
            admit(&mut s, 41, "127.0.0.1:33141".parse().unwrap(), true);
            let mut world = World::new([0.; 3], 0.);
            let mut g = round_for(&mut s, &mut world, &bsp, &props, 1);
            for now in [1_000u32, 40_000, 90_000] {
                s.warmup_tick(now, &mut g);
                assert_eq!(s.warmup_countdown_secs, 0);
                assert!(s.countdown_started.is_none() && g.is_warmup());
            }
            // Two humans, one not ready: the 25 s auto-start applies instead of the 5 s fast window.
            admit(&mut s, 42, "127.0.0.1:33142".parse().unwrap(), false);
            s.round_seats[1] = Some(1);
            let t = rules_ticket(1);
            assert_eq!(g.join_in_progress(t, PlayerProfile::DEFAULT, 100_000), Some(1));
            s.warmup_tick(100_000, &mut g);
            assert_eq!(s.warmup_countdown_secs, 25);
            assert!(!s.countdown_fast);
        }

        #[test]
        fn chat_bridges_lobby_clients_and_round_clients_both_ways() {
            let Some((bsp, props)) = packs() else { return };
            let mut s = warm_arena(4);
            let socks: Vec<UdpSocket> = (0..3).map(|_| sock()).collect();
            for (i, so) in socks.iter().enumerate() {
                admit(&mut s, 51 + i as u32, so.local_addr().unwrap(), i < 2);
            }
            let mut world = World::new([0.; 3], 0.);
            let mut g = round_for(&mut s, &mut world, &bsp, &props, 2);
            let t = |i: usize| g.tickets[i].unwrap();
            let (t0, t1) = (t(0), t(1));

            // Lobby -> Warmup: the waiting client's line reaches both round clients as Body::Chat.
            let hi = ChatText::from_str("anyone up?").unwrap();
            s.chat_seq += 1;
            let sender = s.clients[2].as_ref().unwrap().lobby.profile(Seat::Guest);
            let from_lobby = LobbyChat::from_profile(s.chat_seq, sender, hi);
            s.broadcast_lobby_chat(from_lobby);
            s.pump_round_chat(&mut g, 10_000);
            for (i, tk) in [(0, t0), (1, t1)] {
                let got = drain(&socks[i], tk);
                assert!(
                    got.iter().any(|p| p.body == Body::Chat(from_lobby)),
                    "round seat {i} must receive the lobby chat as Body::Chat"
                );
            }
            assert!(s.chat_history.iter().flatten().any(|m| m.seq == from_lobby.seq));
            assert!(
                s.clients[0].as_ref().unwrap().lobby.chat_log().iter().flatten().next().is_none(),
                "round clients are fed over the play channel, not Message::Chat"
            );

            // Warmup -> Lobby: Body::ChatSend from a round seat lands in the shared history, the
            // lobby client's chat log, and every round client's feed (sender included).
            let gg = ChatText::from_str("gg warmup").unwrap();
            let mut buf = [0; MAX_BYTES];
            let bytes = Packet { start: g.start(), tick: 0, body: Body::ChatSend(gg) }
                .encode(t1, &mut buf)
                .unwrap();
            g.receive(1, bytes, 10_100);
            s.pump_round_chat(&mut g, 10_100);
            let line = s.chat_history.iter().flatten().find(|m| m.text_str() == "GG WARMUP").copied();
            let line = line.expect("ChatSend enters the single chat history ring");
            assert_eq!(line.sender_str(), "P2");
            assert!(s.clients[2]
                .as_ref()
                .unwrap()
                .lobby
                .chat_log()
                .iter()
                .flatten()
                .any(|m| m.seq == line.seq));
            for (i, tk) in [(0, t0), (1, t1)] {
                assert!(drain(&socks[i], tk).iter().any(|p| p.body == Body::Chat(line)));
            }
            // Per-client cooldown applies to in-game chat too.
            let again = Packet { start: g.start(), tick: 1, body: Body::ChatSend(hi) }
                .encode(t1, &mut buf)
                .unwrap();
            g.receive(1, again, 10_200);
            s.pump_round_chat(&mut g, 10_200);
            assert_eq!(s.chat_history.iter().flatten().filter(|m| m.text_str() == "ANYONE UP?").count(), 1);
            g.receive(1, again, 12_500);
            s.pump_round_chat(&mut g, 12_500);
            assert!(s.chat_history.iter().flatten().any(|m| m.seq > line.seq));
        }

        #[test]
        fn last_human_leaving_a_warmup_aborts_cleanly_without_touching_match_stats() {
            let Some((bsp, props)) = packs() else { return };
            let mut s = warm_arena(4);
            for i in 0..2u32 {
                admit(&mut s, 61 + i, format!("127.0.0.1:{}", 33161 + i).parse().unwrap(), true);
            }
            let mut world = World::new([0.; 3], 0.);
            let mut g = round_for(&mut s, &mut world, &bsp, &props, 2);
            s.last_winner = 3;
            s.last_kills = [4, 3, 0, 0, 0, 0, 0, 0];
            // First leaver: warmup (and the other human) carry on.
            s.disconnect(1, Some(&mut g));
            assert!(g.can_continue() && g.is_warmup());
            assert_eq!(s.round_seats[1], None);
            assert_eq!(s.round_seats[0], Some(0));
            assert_eq!(g.bot_mask(), 0);
            // Last leaver: abort back to an idle lobby, no carnage, no winner.
            s.disconnect(0, Some(&mut g));
            assert!(!g.can_continue());
            assert!(s.round_seats.iter().all(Option::is_none));
            assert!(!s.loading && !s.warmup_active);
            assert!(s.countdown_started.is_none());
            assert_eq!(s.last_winner, u8::MAX);
            assert_eq!(s.last_kills, [0; MAX_PLAYERS]);
            assert!(s.last_carnage.is_none() && s.carnage_seq == 0);
        }

        #[test]
        fn jip_waiting_joiners_see_all_players_and_balanced_teams() {
            let Some((bsp, props)) = packs() else { return };
            let mut s = warm_arena(6);
            s.rules.mode = pack_format::campaign::MpMode::TeamSlayer;
            for i in 0..2u32 {
                admit(&mut s, 71 + i, format!("127.0.0.1:{}", 33171 + i).parse().unwrap(), true);
            }
            let mut world = World::new([0.; 3], 0.);
            let g = round_for(&mut s, &mut world, &bsp, &props, 2);
            // Add 3 waiting lobby joiners mid-match with balanced teams.
            for (k, name) in ["EMU1", "EMU2", "EMU3"].iter().enumerate() {
                let slot = 2 + k;
                admit(&mut s, 81 + k as u32, format!("127.0.0.1:{}", 33181 + k).parse().unwrap(), k == 1);
                let assigned = s.balanced_team_for_jip(slot, &g);
                if let Some(c) = s.clients[slot].as_mut() {
                    c.team = assigned;
                    c.lobby.set_profile(Seat::Guest, PlayerProfile::from_str_with_color(name, 0));
                }
            }
            let (r1, _) = s.build_jip_roster_for(2, &g);
            let (r2, _) = s.build_jip_roster_for(3, &g);
            let (r3, _) = s.build_jip_roster_for(4, &g);
            assert_eq!(r1.count, 5);
            assert_eq!(r2.count, 5);
            assert_eq!(r3.count, 5);
            assert_eq!((r1.local_seat, r2.local_seat, r3.local_seat), (2, 3, 4));
            assert_eq!(r1.slots[2].as_str(), "EMU1");
            assert_eq!(r1.slots[3].as_str(), "EMU2");
            assert_eq!(r1.slots[4].as_str(), "EMU3");
            assert_eq!(r1.ready_mask, 0b00011 | (1 << 3)); // active 0,1 + ready EMU2
            let t_active = g.team_mask() & 0b00011;
            let waiting_blues = (r1.team_mask >> 2).count_ones();
            assert_eq!(waiting_blues, if t_active.count_ones() <= 1 { 2 } else { 1 });
        }
    }

    mod seed_bots_tests {
        use super::*;
        use crate::round::Round;
        use halo_sim::{multiplayer::Duel, World};
        use pack_format::campaign::MpMode;
        use protocol::Message::{Accept, Hello, Progress, Ready};

        fn seeded_arena(max_players: usize, seed_bots: usize, mode: MpMode) -> Arena {
            let mut s = arena_with_max(max_players);
            s.rules.mode = mode;
            s.seed_bots = seed_bots;
            s.warmup_enabled = true; // Verify seed_bots supersedes solo empty warmup.
            s.countdown_ms = 0;
            s
        }

        fn join_human(s: &mut Arena, id: u32, port: u16, name: &str, ready: bool) -> (usize, u32) {
            let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
            s.join(id, addr, 0, false);
            let slot = s
                .clients
                .iter()
                .position(|c| c.as_ref().is_some_and(|c| c.id == id))
                .unwrap();
            let team = s.balanced_team_for_join(slot);
            let mut m = s.manifest;
            m.profile = PlayerProfile::from_str_with_color(name, 0);
            let c = s.clients[slot].as_mut().unwrap();
            let offer = submit(c, 1, 0, 0, Hello(m));
            submit(c, 2, 1, offer.session, Accept);
            c.joined = Some(c.lobby.profile(Seat::Guest));
            c.team = team;
            if ready {
                submit(c, 3, 2, offer.session, Ready(true));
            }
            (slot, offer.session)
        }

        fn fake_ticket(i: usize, rules: Rules) -> LoadTicket {
            LoadTicket {
                session: i as u32 + 100,
                attempt: 1,
                revision: 1,
                round: 1,
                digest: 1,
                rules,
                seat: Seat::Host,
            }
        }

        fn packs() -> Option<(Vec<u8>, Vec<u8>)> {
            let dir = std::env::var("HALO_TEST_PACKS")
                .ok()
                .or_else(|| {
                    std::env::var("HOME")
                        .ok()
                        .map(|h| format!("{h}/.config/ppsspp/PSP/GAME/HALO/packs"))
                })?;
            let bsp = std::fs::read(format!("{dir}/beavercreek/bsp0.hpak")).ok()?;
            let props = std::fs::read(format!("{dir}/beavercreek/props.hpak")).ok()?;
            Some((bsp, props))
        }

        #[test]
        fn solo_join_populates_five_ready_bots_and_keeps_honest_human_count() {
            let mut s = seeded_arena(8, DEFAULT_SEED_BOTS, MpMode::TeamSlayer);
            join_human(&mut s, 101, 34101, "CHIEF", false);

            // Server browser / directory always reports real humans ONLY (1/8, never 6/8).
            assert_eq!(s.occupied_count(), 1);
            assert_eq!(s.seed_target_count(), 6);
            assert_eq!(s.desired_seed_bots(1), 5);

            // Roster has 1 unready human + 5 READY [BOT] seats in an 8-player lobby (3v3 balanced).
            let (roster, _other_prof, other_ready) = s.build_roster_for(0, 0);
            assert_eq!(roster.max_players, 8);
            assert_eq!(roster.count, 6);
            assert_eq!(roster.local_seat, 0);
            assert!(!roster.warmup);
            assert!(other_ready, "all 5 seed bots are already READY");
            assert_eq!(roster.ready_mask, 0b0011_1110, "only the real player is not ready");
            assert_eq!(roster.slots[0].as_str(), "CHIEF");
            assert_eq!(roster.team_mask.count_ones(), 3, "balanced 3v3 teams");
            let expected_names = ["SARGE", "CABOOSE", "TUCKER", "CHURCH", "SIMMONS"];
            for (i, expected) in expected_names.iter().enumerate() {
                let p = roster.slots[1 + i];
                assert_eq!(p.as_str(), *expected);
                assert_eq!(p.service_tag_str(), "BOT");
            }

            // Unready solo player waits in the lobby (never auto-launched without pressing READY).
            assert!(s.poll(1_000, None).is_none());
            assert!(!s.loading);

            // Joining a 2nd human swaps 1 bot out in the lobby (still 6 combatants = 2H + 4B, 3v3).
            join_human(&mut s, 102, 34102, "ARBITER", false);
            assert_eq!(s.occupied_count(), 2);
            let (r2, _, _) = s.build_roster_for(0, 0);
            assert_eq!(r2.count, 6);
            assert_eq!(r2.ready_mask, 0b0011_1100, "both humans unready, 4 remaining bots READY");
            assert_eq!(r2.team_mask.count_ones(), 3);
        }

        #[test]
        fn firefight_solo_ready_loads_without_seed_bots() {
            let mut s = seeded_arena(4, 0, MpMode::Firefight);
            s.manifest.maps = Maps::new(123, 0, 0, 0, 0, 0, 0, 456, 789);
            s.rules.map = Map::FirefightHalo;
            s.rules.score_limit = 0;
            join_human(&mut s, 201, 34201, "HOST", true);
            s.poll(100, None);
            assert!(s.loading && !s.loading_warmup);
            assert_eq!(s.loading_count, 1);
        }

        #[test]
        fn solo_ready_launches_six_seat_seeded_match_and_jip_swaps_one_for_one() {
            let mut s = seeded_arena(8, DEFAULT_SEED_BOTS, MpMode::TeamSlayer);
            let (slot0, sess0) = join_human(&mut s, 201, 34201, "CHIEF", true);
            assert_eq!(slot0, 0);

            // Poll syncs Seat::Host = READY (bots are ready) and immediately starts loading.
            assert!(s.poll(100, None).is_none());
            assert!(s.loading, "solo READY human with 5 ready bots launches immediately");
            assert!(!s.loading_warmup, "seeded match launches Live, not empty Warmup");
            assert_eq!(s.loading_count, 1);

            // Simulate client confirming map load via Progress(Loaded) + Progress(Confirmed).
            let t = s.clients[0].as_ref().unwrap().lobby.load_status().unwrap().ticket;
            submit(
                s.clients[0].as_mut().unwrap(),
                4,
                150,
                sess0,
                Progress {
                    round: t.round,
                    digest: t.digest,
                    stage: LoadStage::Loaded,
                },
            );
            assert!(s.poll(160, None).is_none());
            submit(
                s.clients[0].as_mut().unwrap(),
                5,
                170,
                sess0,
                Progress {
                    round: t.round,
                    digest: t.digest,
                    stage: LoadStage::Confirmed,
                },
            );
            let launch = s.poll(180, None).expect("Launch ready");
            assert!(!launch.warmup);
            assert_eq!(launch.count, 6);
            assert_eq!(launch.bot_mask, 0b0011_1110);
            assert_eq!(launch.team_mask.count_ones(), 3);
            assert_eq!(s.seat_profiles[0].as_str(), "CHIEF");
            for r in 1..6 {
                assert_eq!(s.seat_profiles[r].service_tag_str(), "BOT");
            }

            // Test live Round JIP 1-for-1 bot swap + disconnect backfill on real cooked BSP.
            let Some((bsp, props)) = packs() else {
                return;
            };
            let mut world = World::new([0.; 3], 0.);
            let duel =
                Duel::from_map_arena(&mut world, s.rules, launch.count, 0, launch.team_mask, &bsp, &props)
                    .unwrap();
            let mut g = Round::new_seeded(
                duel,
                &[],
                8,
                launch.count,
                launch.team_mask,
                launch.bot_mask,
                s.seed_target_count(),
                false,
                launch.tickets,
                777,
            );
            assert_eq!(g.player_count(), 6);
            assert_eq!(g.human_count(), 1);
            assert_eq!(g.bot_mask(), 0b0011_1110);
            assert!(g.can_continue());

            // Advance past the initial 3s countdown (echoing seat 0's beacons like a real client,
            // and exercising live seed-bot AI stepping too).
            let mut now_ms = 1_000u32;
            for _ in 0..160 {
                if let crate::round::Step::Send(pkts) = g.step(now_ms) {
                    if let Some(pkt) = pkts[0] {
                        if matches!(pkt.body, halo_net::play::Body::ArenaCountdown { .. }) {
                            let mut buf = [0u8; halo_net::play::MAX_BYTES];
                            let echo = halo_net::play::Packet {
                                start: pkt.start,
                                tick: pkt.tick,
                                body: halo_net::play::Body::Ack,
                            }
                            .encode(launch.tickets[0].unwrap(), &mut buf)
                            .unwrap();
                            g.receive(0, echo, now_ms + 10);
                        }
                    }
                }
                now_ms += 34;
                if g.accepts_jip() {
                    break;
                }
            }
            assert!(g.accepts_jip(), "seeded round opens for JIP right after countdown");
            assert_eq!(g.human_count(), 1);
            assert_eq!(g.bot_mask(), 0b0011_1110);

            // 5 more humans JIP in one by one -> each replaces a bot 1-for-1 until 6/6 humans = 100% PvP!
            for idx in 1..=5usize {
                let name = format!("HUMAN{idx}");
                let (slot, _) = join_human(&mut s, 210 + idx as u32, 34210 + idx as u16, &name, true);
                let prof = s.clients[slot].as_ref().unwrap().lobby.profile(Seat::Guest);
                let r = g
                    .join_in_progress(fake_ticket(idx, s.rules), prof, 2_000 + idx as u32 * 50)
                    .expect("JIP replaces bot");
                s.round_seats[r] = Some(slot);
                s.seat_profiles[r] = prof;
                assert_eq!(g.player_count(), 6, "1-for-1 swap keeps 6 total seats");
                assert_eq!(g.human_count(), 1 + idx);
                assert_eq!(g.bot_mask().count_ones() as usize, 5 - idx);
                assert_eq!(s.occupied_count(), 1 + idx, "directory count tracks real humans only");
            }
            assert_eq!(g.bot_mask(), 0, "at 6 humans the match is 100% PvP");

            // 7th human JIPs in -> expands cleanly into seat 6 (7 humans, 0 bots).
            let (slot6, _) = join_human(&mut s, 220, 34220, "HUMAN6", true);
            let prof7 = s.clients[slot6].as_ref().unwrap().lobby.profile(Seat::Guest);
            let r7 = g
                .join_in_progress(fake_ticket(6, s.rules), prof7, 2_500)
                .expect("7th human expands");
            s.round_seats[r7] = Some(slot6);
            s.seat_profiles[r7] = prof7;
            assert_eq!(g.player_count(), 7);
            assert_eq!(g.human_count(), 7);
            assert_eq!(g.bot_mask(), 0);

            // Dropping from 7 humans -> 6 humans stays 100% PvP (no bot added above seed target).
            s.disconnect(slot6, Some(&mut g));
            assert_eq!(g.human_count(), 6);
            assert_eq!(g.bot_mask(), 0);

            // Dropping from 6 humans -> 5 humans backfills the departed seat with a [BOT] keeping 6 active.
            s.disconnect(5, Some(&mut g));
            assert_eq!(g.human_count(), 5);
            assert_eq!(g.bot_mask().count_ones(), 1);
            let bot_seat = g.bot_mask().trailing_zeros() as usize;
            assert_eq!(s.seat_profiles[bot_seat].service_tag_str(), "BOT");

            // Remaining humans leave one by one -> last human stops round cleanly.
            for slot in 1..5 {
                s.disconnect(slot, Some(&mut g));
                assert!(g.can_continue());
            }
            assert_eq!(g.human_count(), 1);
            s.disconnect(0, Some(&mut g));
            assert!(!g.can_continue(), "last human leaving aborts seeded round cleanly");
            assert_eq!(s.occupied_count(), 0);
        }

        #[test]
        fn covenant_firefight_4p_coop_server_jip_and_difficulty_scaling() {
            let dir = PathBuf::from("/Users/alexchung/.config/ppsspp/PSP/GAME/HALO/packs/ff_halo");
            let (Ok(bsp), Ok(shared), Ok(props)) = (
                std::fs::read(dir.join("bsp0.hpak")),
                std::fs::read(dir.join("shared.hpak")),
                std::fs::read(dir.join("props.hpak")),
            ) else {
                return;
            };
            let (bsp_base, _) = slayer::split(Map::FirefightHalo as u8, &bsp).expect("ff_halo SLYR tail");
            let bsp_hdr = pack_format::validate_bsp(bsp_base).expect("ff_halo bsp hdr");
            let nav = pack_format::pack_pathfinding(bsp_base, bsp_hdr)
                .map(|(_, n, _)| n)
                .unwrap_or(&[]);
            let mut check = slayer::MapCheck::new(Map::FirefightHalo as u8, &bsp, &shared, &props)
                .expect("ff_halo MapCheck");
            let digest = loop {
                if let Some(d) = check.step() { break d; }
            };
            let rules = Rules {
                map: Map::FirefightHalo,
                mode: MpMode::Firefight,
                variant: pack_format::campaign::MpVariant::Classic,
                score_limit: 0,
                bots: Bots::Off,
                friendly_fire: false,
            };
            assert!(rules.valid());

            // 1. Solo human starts COVENANT FIREFIGHT immediately (max_players = 4, active_mask = 0b0001)
            let mut world = World::new([0.0; 3], 0.0);
            let duel = Duel::from_map_arena(&mut world, rules, 2, 0, 0, &bsp, &props)
                .expect("Duel::from_map_arena for ff_halo");
            let mut tickets = [None; MAX_PLAYERS];
            tickets[0] = Some(LoadTicket {
                session: 1, attempt: 1, revision: 1, round: 1, seat: Seat::Host, rules, digest,
            });
            let mut g = Round::new_seeded(duel, nav, 4, 1, 0, 0, 0, false, tickets, 9001);
            assert_eq!(g.human_count(), 1);
            assert!(g.can_continue(), "Solo human can play COVENANT FIREFIGHT immediately");

            // 2. Echo countdown beacons & step into live Wave 1 Spirit Dropship deployment!
            let mut now_ms = 1_000u32;
            let mut got_ff_snap = false;
            for _ in 0..240 {
                if let crate::round::Step::Send(pkts) = g.step(now_ms) {
                    if let Some(pkt) = pkts[0] {
                        match pkt.body {
                            halo_net::play::Body::ArenaCountdown { .. } => {
                                let mut buf = [0u8; halo_net::play::MAX_BYTES];
                                let ack = halo_net::play::Packet {
                                    start: pkt.start,
                                    tick: pkt.tick,
                                    body: halo_net::play::Body::Ack,
                                }
                                .encode(tickets[0].unwrap(), &mut buf)
                                .unwrap();
                                g.receive(0, ack, now_ms + 8);
                            }
                            halo_net::play::Body::ArenaSnapshot {
                                objective: halo_net::play::objective::ObjectiveState::Firefight(ff),
                                ..
                            } => {
                                // Keep seat 0 alive with periodic empty input
                                let mut buf = [0u8; halo_net::play::MAX_BYTES];
                                let inp = halo_net::play::Packet {
                                    start: pkt.start,
                                    tick: pkt.tick.wrapping_add(1),
                                    body: halo_net::play::Body::Input {
                                        count: 1,
                                        samples: [halo_net::play::Movement::default(); 3],
                                    },
                                }
                                .encode(tickets[0].unwrap(), &mut buf)
                                .unwrap();
                                g.receive(0, inp, now_ms + 8);
                                if ff.enemy_count > 0 {
                                    got_ff_snap = true;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                now_ms += 34;
                if got_ff_snap && g.accepts_jip() {
                    break;
                }
            }
            assert!(g.accepts_jip(), "Live COVENANT FIREFIGHT opens for JIP after countdown");
            assert!(got_ff_snap, "Live server must stream Covenant enemies in ArenaSnapshot");
            assert_eq!(g.duel.world().difficulty, pack_format::campaign::Difficulty::Normal);

            // 3. Players 2, 3, 4 JIP mid-match -> live difficulty dynamically scales up to Legendary!
            for idx in 1..4usize {
                let prof = PlayerProfile::from_bytes(format!("SPARTAN{idx}").as_bytes(), idx as u8);
                let t = LoadTicket {
                    session: (idx + 1) as u32,
                    attempt: 1,
                    revision: 1,
                    round: 1,
                    seat: Seat::Host,
                    rules,
                    digest,
                };
                let seat = g.join_in_progress(t, prof, now_ms).expect("JIP into seats 1..3");
                tickets[seat] = Some(t);
                // Step 2 ticks so step_firefight updates difficulty dynamically
                for _ in 0..2 {
                    let _ = g.step(now_ms);
                    now_ms += 34;
                }
            }
            assert_eq!(g.human_count(), 4);
            assert!(!g.accepts_jip(), "Full 4/4 COVENANT FIREFIGHT rejects 5th player");
            assert_eq!(
                g.duel.world().difficulty,
                pack_format::campaign::Difficulty::Legendary,
                "4 active players must dynamically scale Covenant AI difficulty to Legendary!"
            );

            // 4. Credit kills to seats 0 & 2, verify ArenaSnapshot encodes & decodes all 4 scores cleanly!
            let cov_idx = (4..halo_sim::MAX_BIPEDS)
                .find(|&i| g.duel.world().bipeds[i].active && g.duel.world().bipeds[i].team == halo_sim::ai::TEAM_COVENANT)
                .expect("Active Covenant in slots 4..16");
            g.duel.world_mut().on_firefight_enemy_killed(0, cov_idx, true);
            g.duel.world_mut().on_firefight_enemy_killed(2, cov_idx, false);
            assert!(g.duel.world().firefight.player_scores[0] > g.duel.world().firefight.player_scores[2]);

            let snap = g
                .duel
                .arena_snapshot_body(0, None, [20; MAX_PLAYERS], halo_net::play::ArenaEvent::default())
                .expect("4P Firefight ArenaSnapshot must build");
            let mut wire = [0u8; halo_net::play::MAX_BYTES];
            let guest_t = LoadTicket { seat: Seat::Guest, ..tickets[0].unwrap() };
            let encoded = halo_net::play::Packet {
                start: 9001,
                tick: g.duel.world().tick_count,
                body: snap,
            }
            .encode(guest_t, &mut wire)
            .expect("4P live Firefight snapshot must fit 1344 B MTU");
            let decoded = halo_net::play::Packet::decode(guest_t, encoded)
                .expect("4P live Firefight snapshot must decode");
            let halo_net::play::Body::ArenaSnapshot {
                objective: halo_net::play::objective::ObjectiveState::Firefight(ff),
                ..
            } = decoded.body
            else {
                panic!("Expected ObjectiveState::Firefight");
            };
            assert_eq!(ff.player_scores[0], g.duel.world().firefight.player_scores[0]);
            assert_eq!(ff.player_scores[2], g.duel.world().firefight.player_scores[2]);
            assert!(ff.enemy_count > 0);
            assert_eq!(g.duel.world().wall_crossings, 0, "Zero wall crossings in live 4P Firefight!");
        }

        #[test]
        fn flood_firefight_4p_coop_server_jip_and_difficulty_scaling() {
            let dir = PathBuf::from("/Users/alexchung/.config/ppsspp/PSP/GAME/HALO/packs/ff_spark");
            let (Ok(bsp), Ok(shared), Ok(props)) = (
                std::fs::read(dir.join("bsp0.hpak")),
                std::fs::read(dir.join("shared.hpak")),
                std::fs::read(dir.join("props.hpak")),
            ) else {
                return;
            };
            let (bsp_base, _) = slayer::split(Map::FirefightSpark as u8, &bsp).expect("ff_spark SLYR tail");
            let bsp_hdr = pack_format::validate_bsp(bsp_base).expect("ff_spark bsp hdr");
            let nav = pack_format::pack_pathfinding(bsp_base, bsp_hdr)
                .map(|(_, n, _)| n)
                .unwrap_or(&[]);
            let mut check = slayer::MapCheck::new(Map::FirefightSpark as u8, &bsp, &shared, &props)
                .expect("ff_spark MapCheck");
            let digest = loop {
                if let Some(d) = check.step() { break d; }
            };
            let rules = Rules {
                map: Map::FirefightSpark,
                mode: MpMode::Firefight,
                variant: pack_format::campaign::MpVariant::Classic,
                score_limit: 0,
                bots: Bots::Off,
                friendly_fire: false,
            };
            assert!(rules.valid());

            // 1. Solo human starts FLOOD FIREFIGHT immediately (max_players = 4)
            let mut world = World::new([0.0; 3], 0.0);
            let duel = Duel::from_map_arena(&mut world, rules, 2, 0, 0, &bsp, &props)
                .expect("Duel::from_map_arena for ff_spark");
            let mut tickets = [None; MAX_PLAYERS];
            tickets[0] = Some(LoadTicket {
                session: 1, attempt: 1, revision: 1, round: 1, seat: Seat::Host, rules, digest,
            });
            let mut g = Round::new_seeded(duel, nav, 4, 1, 0, 0, 0, false, tickets, 9002);
            assert_eq!(g.human_count(), 1);
            assert!(g.can_continue(), "Solo human can play FLOOD FIREFIGHT immediately");

            // 2. Echo countdown beacons & step into live Flood Wave 1 ambush!
            let mut now_ms = 1_000u32;
            let mut got_ff_snap = false;
            for _ in 0..240 {
                if let crate::round::Step::Send(pkts) = g.step(now_ms) {
                    if let Some(pkt) = pkts[0] {
                        match pkt.body {
                            halo_net::play::Body::ArenaCountdown { .. } => {
                                let mut buf = [0u8; halo_net::play::MAX_BYTES];
                                let ack = halo_net::play::Packet {
                                    start: pkt.start,
                                    tick: pkt.tick,
                                    body: halo_net::play::Body::Ack,
                                }
                                .encode(tickets[0].unwrap(), &mut buf)
                                .unwrap();
                                g.receive(0, ack, now_ms + 8);
                            }
                            halo_net::play::Body::ArenaSnapshot {
                                objective: halo_net::play::objective::ObjectiveState::Firefight(ff),
                                ..
                            } => {
                                let mut buf = [0u8; halo_net::play::MAX_BYTES];
                                let inp = halo_net::play::Packet {
                                    start: pkt.start,
                                    tick: pkt.tick.wrapping_add(1),
                                    body: halo_net::play::Body::Input {
                                        count: 1,
                                        samples: [halo_net::play::Movement::default(); 3],
                                    },
                                }
                                .encode(tickets[0].unwrap(), &mut buf)
                                .unwrap();
                                g.receive(0, inp, now_ms + 8);
                                if ff.enemy_count > 0 {
                                    got_ff_snap = true;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                now_ms += 34;
                if got_ff_snap && g.accepts_jip() {
                    break;
                }
            }
            assert!(g.accepts_jip(), "Live FLOOD FIREFIGHT opens for JIP after countdown");
            assert!(got_ff_snap, "Live server must stream Flood enemies in ArenaSnapshot");
            assert_eq!(g.duel.world().difficulty, pack_format::campaign::Difficulty::Normal);

            // 3. Players 2, 3, 4 JIP mid-match -> live difficulty dynamically scales up to Legendary!
            for idx in 1..4usize {
                let prof = PlayerProfile::from_bytes(format!("SPARTAN{idx}").as_bytes(), idx as u8);
                let t = LoadTicket {
                    session: (idx + 1) as u32,
                    attempt: 1,
                    revision: 1,
                    round: 1,
                    seat: Seat::Host,
                    rules,
                    digest,
                };
                let seat = g.join_in_progress(t, prof, now_ms).expect("JIP into seats 1..3");
                tickets[seat] = Some(t);
                for _ in 0..2 {
                    let _ = g.step(now_ms);
                    now_ms += 34;
                }
            }
            assert_eq!(g.human_count(), 4);
            assert!(!g.accepts_jip(), "Full 4/4 FLOOD FIREFIGHT rejects 5th player");
            assert_eq!(
                g.duel.world().difficulty,
                pack_format::campaign::Difficulty::Legendary,
                "4 active players must dynamically scale Flood AI difficulty to Legendary!"
            );

            // 4. Credit kills to seats 0 & 2, verify ArenaSnapshot encodes, decodes, & applies on a guest!
            let flood_idx = (4..halo_sim::MAX_BIPEDS)
                .find(|&i| g.duel.world().bipeds[i].active && g.duel.world().bipeds[i].team == halo_sim::ai::TEAM_FLOOD)
                .expect("Active Flood in slots 4..16");
            g.duel.world_mut().on_firefight_enemy_killed(0, flood_idx, true);
            g.duel.world_mut().on_firefight_enemy_killed(2, flood_idx, false);
            assert!(g.duel.world().firefight.player_scores[0] > g.duel.world().firefight.player_scores[2]);

            let snap = g
                .duel
                .arena_snapshot_body(0, None, [20; MAX_PLAYERS], halo_net::play::ArenaEvent::default())
                .expect("4P Flood Firefight ArenaSnapshot must build");
            let mut wire = [0u8; halo_net::play::MAX_BYTES];
            let guest_t = LoadTicket { seat: Seat::Guest, ..tickets[0].unwrap() };
            let encoded = halo_net::play::Packet {
                start: 9002,
                tick: g.duel.world().tick_count,
                body: snap,
            }
            .encode(guest_t, &mut wire)
            .expect("4P live Flood Firefight snapshot must fit 1344 B MTU");
            let decoded = halo_net::play::Packet::decode(guest_t, encoded)
                .expect("4P live Flood Firefight snapshot must decode");
            let halo_net::play::Body::ArenaSnapshot {
                objective: halo_net::play::objective::ObjectiveState::Firefight(ff),
                ..
            } = decoded.body
            else {
                panic!("Expected ObjectiveState::Firefight");
            };
            assert_eq!(ff.player_scores[0], g.duel.world().firefight.player_scores[0]);
            assert_eq!(ff.player_scores[2], g.duel.world().firefight.player_scores[2]);
            assert!(ff.enemy_count > 0);

            // Verify guest-side reconstruction populates Flood bipeds (TEAM_FLOOD, model_id 20..=23)
            let mut guest_world = World::new([0.0; 3], 0.0);
            guest_world.script_vm.mission_id = pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID;
            guest_world.apply_wire_firefight(&ff, true);
            let guest_flood_count = (4..halo_sim::MAX_BIPEDS)
                .filter(|&i| {
                    let b = &guest_world.bipeds[i];
                    b.active && b.team == halo_sim::ai::TEAM_FLOOD && (20..=23).contains(&b.model_id)
                })
                .count();
            assert_eq!(guest_flood_count, ff.enemy_count as usize);
            assert_eq!(g.duel.world().wall_crossings, 0, "Zero wall crossings in live 4P Flood Firefight!");
        }
    }
}
