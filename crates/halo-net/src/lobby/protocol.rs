//! Pre-match datagrams. This module has no platform, UI or I/O dependencies.
//! All integers are little endian. The 24-byte header contains magic, version,
//! kind, payload length (u16), then session, join attempt, sequence and room
//! revision (u32 each). Load messages also bind the round and map digest.
//! Never serialize platform structs or Rust enum layouts.

mod admission;
mod guest;
pub use guest::{Guest, Phase};

/// Monotonic milliseconds. Both directions periodically resend absolute state.
pub const REFRESH_MS: u32 = 500;
pub const CONTACT_TIMEOUT_MS: u32 = 5_000;
pub use admission::{Admission, RESERVATION_MS};
pub use super::{Manifest, Maps, Capabilities, Map};

use super::{
    ArenaRoster, Bots, CarnageStats, ChatText, GameVersion, LoadFailure, LoadStage, LobbyChat,
    MapVoteState, Rules, LOBBY_CHAT_MAX_LEN, MAX_ARENA_PLAYERS,
};
use pack_format::campaign::{Difficulty, MpMode, MpVariant, PlayerProfile, PROFILE_WIRE_TAGGED_SIZE};

const MAGIC: &[u8; 4] = b"HPLB";
pub const VERSION: u8 = 1;
const HEADER: usize = 24;
/// Largest payload is the eight-seat `Roster` (197 B with 21-byte tagged profiles).
pub const MAX_PACKET: usize = HEADER + 208;

/// Tagged profile length (`PlayerProfile::to_wire_tagged`): 18 legacy bytes + 4-byte service tag.
const PROF: usize = PROFILE_WIRE_TAGGED_SIZE;
/// `Hello` payload: 41 manifest bytes (sim + 9 map digests + caps) + tagged profile.
const HELLO_LEN: usize = 41 + PROF;
/// `HelloLocked` payload: `Hello` + 8-byte password token.
const HELLO_LOCKED_LEN: usize = HELLO_LEN + 8;
/// `State` payload: rules(5) + ready(1) + two tagged profiles.
const STATE_LEN: usize = 6 + 2 * PROF;
/// `Roster` slot table start, kills table start, countdown byte, and payload length.
const ROSTER_KILLS: usize = 12 + MAX_ARENA_PLAYERS * PROF;
const ROSTER_COUNTDOWN: usize = ROSTER_KILLS + MAX_ARENA_PLAYERS * 2;
const ROSTER_LEN: usize = ROSTER_COUNTDOWN + 1;
/// `Carnage` kills/deaths/accolades table offsets and total payload length.
const CARNAGE_DEATHS: usize = 7 + MAX_ARENA_PLAYERS * 2;
const CARNAGE_ACCOLADES: usize = CARNAGE_DEATHS + MAX_ARENA_PLAYERS * 2;
const CARNAGE_LEN: usize = CARNAGE_ACCOLADES + MAX_ARENA_PLAYERS;
const _: () = assert!(HEADER + ROSTER_LEN <= MAX_PACKET);
const _: () = assert!(HEADER + CARNAGE_LEN <= MAX_PACKET);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Length, Magic, Version, Kind, Fields, Rules,
    Closed, WrongDirection, WrongPeer, WrongSession, StaleRevision, StaleRound, OldSequence, NotAdmitted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Refusal {
    Full = 1,
    Closed = 2,
    Simulation = 3,
    Map = 4,
    UnsupportedRules = 5,
    /// Private lobby: the `Hello` carried no password token or a wrong one.
    Password = 6,
}

/// Longest private-lobby password (fits the PSP on-screen keyboard and a `Copy` buffer).
pub const PASSWORD_MAX: usize = 16;

/// Passwords are 1..=16 printable ASCII bytes (space allowed, no control/UTF-8).
pub fn valid_password(password: &[u8]) -> bool {
    (1..=PASSWORD_MAX).contains(&password.len()) && password.iter().all(|b| (32..=126).contains(b))
}

/// Salted join token. The raw password never goes on the wire: the guest sends a
/// keyed digest bound to its join `attempt` nonce, which the host recomputes.
/// This is a simple admin gate over UDP, not transport encryption.
pub fn password_token(password: &[u8], attempt: u32) -> u64 {
    crate::directory::sign_challenge(0x4850_4C42_5057_0000 ^ attempt as u64, password)
}

/// Branch-free equality so a rejected token leaks no prefix-match timing.
pub fn token_eq(a: u64, b: u64) -> bool {
    let d = a ^ b;
    ((d | d.wrapping_neg()) >> 63) == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    Hello(Manifest),
    /// `Hello` for a private lobby: same manifest plus `password_token(pw, attempt)`.
    HelloLocked { manifest: Manifest, token: u64 },
    Offer(Rules),
    Accept,
    State {
        rules: Rules,
        host_ready: bool,
        guest_ready: bool,
        host_profile: PlayerProfile,
        guest_profile: PlayerProfile,
    },
    Ready(bool),
    Leave,
    Reject(Refusal),
    Load { round: u32, digest: u32, rules: Rules },
    Progress { round: u32, digest: u32, stage: LoadStage },
    Roster {
        rules: Rules,
        host_ready: bool,
        guest_ready: bool,
        roster: ArenaRoster,
    },
    /// Future-proof versioned rejection emitted when protocol compatibility differs.
    RejectVersion {
        required: GameVersion,
        revision: u32,
    },
    /// Guest request to switch team in a Team Slayer lobby (`0` = Red, `1` = Blue).
    SwitchTeam(u8),
    /// Server-to-guest post-game carnage report (`MP-3A.02`).
    Carnage(CarnageStats),
    /// Guest cast/change map vote (`0..=2`) for `MP-3A.04`.
    CastVote(u8),
    /// Server-to-guest live map vote tallies & countdown (`MP-3A.04`).
    VoteState(MapVoteState),
    /// Guest-to-host/server lobby chat message (`ALPHA 1.0.1`).
    SendChat(ChatText),
    /// Host/server-to-guest lobby chat broadcast (`ALPHA 1.0.1`).
    Chat(LobbyChat),
    /// Guest-to-server vote-to-kick request for roster seat `0..MAX_ARENA_PLAYERS`.
    VoteKick(u8),
    /// Guest-to-server opt-in request to enter the Warmup Arena (only valid after readying up).
    JoinWarmup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packet {
    pub session: u32,
    pub attempt: u32,
    pub sequence: u32,
    pub revision: u32,
    pub message: Message,
}

/// Serial arithmetic. The ambiguous half-range and exact duplicates are old.
pub fn newer(sequence: u32, last: u32) -> bool {
    matches!(sequence.wrapping_sub(last), 1..=0x7fff_ffff)
}

fn write_rules(r: Rules) -> Result<[u8; 5], Error> {
    if !r.valid() { return Err(Error::Rules); }
    let (count, difficulty) = match r.bots {
        Bots::Off => (0, 0),
        Bots::One(d) => (1, d as u8),
        Bots::Two(d) => (2, d as u8),
    };
    let mode_id = match r.mode {
        MpMode::SlayerFfa => 0u8,
        MpMode::TeamSlayer => 1u8,
        MpMode::CaptureTheFlag => 2u8,
        MpMode::KingOfTheHill => 3u8,
        MpMode::CrazyKing => 4u8,
        MpMode::Oddball => 5u8,
        MpMode::TeamOddball => 6u8,
        MpMode::Firefight => 7u8,
    };
    let mode_byte = mode_id | ((r.variant as u8) << 4) | ((r.friendly_fire as u8) << 7);
    Ok([r.map as u8, mode_byte, r.score_limit as u8, count, difficulty])
}

fn read_rules(bytes: &[u8]) -> Result<Rules, Error> {
    let mode = match bytes[1] & 0x0F {
        0 => MpMode::SlayerFfa,
        1 => MpMode::TeamSlayer,
        2 => MpMode::CaptureTheFlag,
        3 => MpMode::KingOfTheHill,
        4 => MpMode::CrazyKing,
        5 => MpMode::Oddball,
        6 => MpMode::TeamOddball,
        7 => MpMode::Firefight,
        _ => return Err(Error::Rules),
    };
    let variant = MpVariant::from_u8((bytes[1] >> 4) & 0x07).ok_or(Error::Rules)?;
    let friendly_fire = (bytes[1] & 0x80) != 0;
    let bots = match (bytes[3], bytes[4]) {
        (0, 0) => Bots::Off,
        (1, d @ 0..=3) => Bots::One(Difficulty::from_u8(d)),
        (2, d @ 0..=3) => Bots::Two(Difficulty::from_u8(d)),
        _ => return Err(Error::Rules),
    };
    let rules = Rules {
        map: Map::from_id(bytes[0]).ok_or(Error::Rules)?,
        mode,
        variant,
        score_limit: bytes[2] as u16,
        bots,
        friendly_fire,
    };
    if !rules.valid() { return Err(Error::Rules); }
    Ok(rules)
}

impl Packet {
    fn validate(&self) -> Result<(), Error> {
        let initial = matches!(self.message, Message::Hello(_) | Message::HelloLocked { .. } | Message::Reject(_) | Message::RejectVersion { .. });
        if self.attempt == 0 || initial != (self.session == 0) || (initial && self.revision != 0) {
            return Err(Error::Fields);
        }
        if let Message::Load { round, digest, .. } | Message::Progress { round, digest, .. } = self.message {
            if round == 0 || digest == 0 { return Err(Error::Fields); }
        }
        Ok(())
    }

    /// Returns just the initialized prefix. No padding bytes go on the wire.
    pub fn encode<'a>(&self, out: &'a mut [u8; MAX_PACKET]) -> Result<&'a [u8], Error> {
        self.validate()?;
        let data = &mut out[HEADER..];
        let (kind, len): (u8, u16) = match self.message {
            Message::Hello(m) | Message::HelloLocked { manifest: m, .. } => {
                data[..4].copy_from_slice(&m.simulation.to_le_bytes());
                data[4..8].copy_from_slice(&m.maps[Map::BattleCreek].to_le_bytes());
                data[8..12].copy_from_slice(&m.maps[Map::BloodGulch].to_le_bytes());
                data[12..16].copy_from_slice(&m.maps[Map::HangEmHigh].to_le_bytes());
                data[16..20].copy_from_slice(&m.maps[Map::ChillOut].to_le_bytes());
                data[20..24].copy_from_slice(&m.maps[Map::Wizard].to_le_bytes());
                data[24..28].copy_from_slice(&m.maps[Map::Damnation].to_le_bytes());
                data[28..32].copy_from_slice(&m.maps[Map::Sidewinder].to_le_bytes());
                data[32..36].copy_from_slice(&m.maps[Map::FirefightHalo].to_le_bytes());
                data[36..40].copy_from_slice(&m.maps[Map::FirefightSpark].to_le_bytes());
                data[40] = m.capabilities.team_slayer as u8 | ((m.capabilities.bots as u8) << 1);
                data[41..HELLO_LEN].copy_from_slice(&m.profile.to_wire_tagged());
                if let Message::HelloLocked { token, .. } = self.message {
                    data[HELLO_LEN..HELLO_LOCKED_LEN].copy_from_slice(&token.to_le_bytes());
                    (1, HELLO_LOCKED_LEN as u16)
                } else {
                    (1, HELLO_LEN as u16)
                }
            }
            Message::Offer(r) => {
                data[..5].copy_from_slice(&write_rules(r)?);
                (2, 5)
            }
            Message::Accept => (3, 0),
            Message::State { rules, host_ready, guest_ready, host_profile, guest_profile } => {
                data[..5].copy_from_slice(&write_rules(rules)?);
                data[5] = host_ready as u8 | ((guest_ready as u8) << 1);
                data[6..6 + PROF].copy_from_slice(&host_profile.to_wire_tagged());
                data[6 + PROF..STATE_LEN].copy_from_slice(&guest_profile.to_wire_tagged());
                (4, STATE_LEN as u16)
            }
            Message::Ready(ready) => { data[0] = ready as u8; (5, 1) }
            Message::Leave => (6, 0),
            Message::Reject(reason) => { data[0] = reason as u8; (7, 1) }
            Message::Load { round, digest, rules } => {
                data[..4].copy_from_slice(&round.to_le_bytes());
                data[4..8].copy_from_slice(&digest.to_le_bytes());
                data[8..13].copy_from_slice(&write_rules(rules)?);
                (8, 13)
            }
            Message::Progress { round, digest, stage } => {
                data[..4].copy_from_slice(&round.to_le_bytes());
                data[4..8].copy_from_slice(&digest.to_le_bytes());
                data[8] = match stage {
                    LoadStage::Pending => 0,
                    LoadStage::Loaded => 1,
                    LoadStage::BothLoaded => 2,
                    LoadStage::Confirmed => 3,
                    LoadStage::Abort(LoadFailure::Cancelled) => 4,
                    LoadStage::Abort(LoadFailure::Read) => 5,
                    LoadStage::Abort(LoadFailure::Content) => 6,
                    LoadStage::Abort(LoadFailure::Timeout) => 7,
                    LoadStage::Abort(LoadFailure::PeerLeft) => 8,
                };
                (9, 9)
            }
            Message::Roster { rules, host_ready, guest_ready, roster } => {
                if !roster.valid() { return Err(Error::Fields); }
                data[..5].copy_from_slice(&write_rules(rules)?);
                data[5] = host_ready as u8 | ((guest_ready as u8) << 1);
                data[6] = roster.count;
                data[7] = roster.max_players;
                data[8] = roster.local_seat;
                data[9] = roster.ready_mask;
                data[10] = roster.team_mask;
                data[11] = roster.last_winner;
                for (i, prof) in roster.slots.iter().enumerate() {
                    let off = 12 + i * PROF;
                    data[off..off + PROF].copy_from_slice(&prof.to_wire_tagged());
                }
                for (i, &k) in roster.last_kills.iter().enumerate() {
                    let off = ROSTER_KILLS + i * 2;
                    data[off..off + 2].copy_from_slice(&k.to_le_bytes());
                }
                data[ROSTER_COUNTDOWN] = (roster.countdown_secs & 0x3F)
                    | ((roster.warmup as u8) << 6)
                    | ((roster.in_progress as u8) << 7);
                (10, ROSTER_LEN as u16)
            }
            Message::RejectVersion { required, revision } => {
                data[..4].copy_from_slice(&required.to_wire());
                data[4..8].copy_from_slice(&revision.to_le_bytes());
                (11, 8)
            }
            Message::SwitchTeam(team) => {
                if team > 1 { return Err(Error::Fields); }
                data[0] = team;
                (12, 1)
            }
            Message::Carnage(stats) => {
                if !stats.valid() { return Err(Error::Fields); }
                data[..4].copy_from_slice(&stats.round_seq.to_le_bytes());
                data[4] = stats.count;
                data[5] = stats.winner;
                data[6] = stats.team_mask;
                for (i, &k) in stats.kills.iter().enumerate() {
                    let off = 7 + i * 2;
                    data[off..off + 2].copy_from_slice(&k.to_le_bytes());
                }
                for (i, &d) in stats.deaths.iter().enumerate() {
                    let off = CARNAGE_DEATHS + i * 2;
                    data[off..off + 2].copy_from_slice(&d.to_le_bytes());
                }
                data[CARNAGE_ACCOLADES..CARNAGE_LEN].copy_from_slice(&stats.accolades);
                (13, CARNAGE_LEN as u16)
            }
            Message::CastVote(option) => {
                if option > 2 { return Err(Error::Fields); }
                data[0] = option;
                (14, 1)
            }
            Message::VoteState(vs) => {
                if !vs.valid() { return Err(Error::Fields); }
                data[0..3].copy_from_slice(&vs.options);
                data[3..6].copy_from_slice(&vs.counts);
                data[6] = vs.my_vote;
                data[7] = vs.seconds_left;
                (15, 8)
            }
            Message::SendChat(chat) => {
                if !chat.valid() { return Err(Error::Fields); }
                data[0] = chat.len;
                data[1..1 + LOBBY_CHAT_MAX_LEN].copy_from_slice(&chat.text);
                (16, (1 + LOBBY_CHAT_MAX_LEN) as u16)
            }
            Message::Chat(msg) => {
                if !msg.valid() { return Err(Error::Fields); }
                data[0..4].copy_from_slice(&msg.seq.to_le_bytes());
                data[4] = msg.sender_len;
                data[5..17].copy_from_slice(&msg.sender);
                data[17] = msg.sender_color;
                data[18] = msg.text.len;
                data[19..19 + LOBBY_CHAT_MAX_LEN].copy_from_slice(&msg.text.text);
                (17, (19 + LOBBY_CHAT_MAX_LEN) as u16)
            }
            Message::VoteKick(seat) => {
                if (seat as usize) >= MAX_ARENA_PLAYERS { return Err(Error::Fields); }
                data[0] = seat;
                (18, 1)
            }
            Message::JoinWarmup => (19, 0),
        };
        out[..4].copy_from_slice(MAGIC);
        out[4] = VERSION;
        out[5] = kind;
        out[6..8].copy_from_slice(&len.to_le_bytes());
        out[8..12].copy_from_slice(&self.session.to_le_bytes());
        out[12..16].copy_from_slice(&self.attempt.to_le_bytes());
        out[16..20].copy_from_slice(&self.sequence.to_le_bytes());
        out[20..24].copy_from_slice(&self.revision.to_le_bytes());
        Ok(&out[..HEADER + len as usize])
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if !(HEADER..=MAX_PACKET).contains(&bytes.len()) { return Err(Error::Length); }
        if &bytes[..4] != MAGIC { return Err(Error::Magic); }
        if bytes[4] != VERSION { return Err(Error::Version); }
        let data = &bytes[HEADER..];
        if u16::from_le_bytes([bytes[6], bytes[7]]) as usize != data.len() {
            return Err(Error::Length);
        }
        // Every indexed read below follows an exact header or payload size check.
        let word = |i: usize| u32::from_le_bytes([bytes[i], bytes[i+1], bytes[i+2], bytes[i+3]]);
        let message = match (bytes[5], data.len()) {
            (1, HELLO_LEN | HELLO_LOCKED_LEN) => {
                if data[40] & !3 != 0 { return Err(Error::Fields); }
                let profile = PlayerProfile::from_wire_tagged(&data[41..HELLO_LEN]).ok_or(Error::Fields)?;
                let manifest = Manifest {
                    simulation: word(24),
                    maps: Maps::new(
                        word(28), word(32), word(36), word(40), word(44), word(48), word(52), word(56), word(60),
                    ),
                    capabilities: Capabilities { team_slayer: data[40] & 1 != 0, bots: data[40] & 2 != 0 },
                    profile,
                };
                if data.len() == HELLO_LOCKED_LEN {
                    let mut token = [0u8; 8];
                    token.copy_from_slice(&data[HELLO_LEN..HELLO_LOCKED_LEN]);
                    Message::HelloLocked { manifest, token: u64::from_le_bytes(token) }
                } else {
                    Message::Hello(manifest)
                }
            }
            (2, 5) => Message::Offer(read_rules(data)?),
            (3, 0) => Message::Accept,
            (4, STATE_LEN) => {
                if data[5] & !3 != 0 { return Err(Error::Fields); }
                let host_profile = PlayerProfile::from_wire_tagged(&data[6..6 + PROF]).ok_or(Error::Fields)?;
                let guest_profile = PlayerProfile::from_wire_tagged(&data[6 + PROF..STATE_LEN]).ok_or(Error::Fields)?;
                Message::State {
                    rules: read_rules(data)?,
                    host_ready: data[5] & 1 != 0,
                    guest_ready: data[5] & 2 != 0,
                    host_profile,
                    guest_profile,
                }
            }
            (5, 1) if data[0] <= 1 => Message::Ready(data[0] != 0),
            (5, 1) => return Err(Error::Fields),
            (6, 0) => Message::Leave,
            (7, 1) => Message::Reject(match data[0] {
                1 => Refusal::Full,
                2 => Refusal::Closed,
                3 => Refusal::Simulation,
                4 => Refusal::Map,
                5 => Refusal::UnsupportedRules,
                6 => Refusal::Password,
                _ => return Err(Error::Fields),
            }),
            (8, 13) => Message::Load {
                round: word(24), digest: word(28), rules: read_rules(&data[8..])?,
            },
            (9, 9) => Message::Progress {
                round: word(24), digest: word(28),
                stage: match data[8] {
                    0 => LoadStage::Pending,
                    1 => LoadStage::Loaded,
                    2 => LoadStage::BothLoaded,
                    3 => LoadStage::Confirmed,
                    4 => LoadStage::Abort(LoadFailure::Cancelled),
                    5 => LoadStage::Abort(LoadFailure::Read),
                    6 => LoadStage::Abort(LoadFailure::Content),
                    7 => LoadStage::Abort(LoadFailure::Timeout),
                    8 => LoadStage::Abort(LoadFailure::PeerLeft),
                    _ => return Err(Error::Fields),
                },
            },
            (10, ROSTER_LEN) => {
                if data[5] & !3 != 0 { return Err(Error::Fields); }
                let mut slots = [PlayerProfile::DEFAULT; MAX_ARENA_PLAYERS];
                for (i, slot) in slots.iter_mut().enumerate() {
                    let off = 12 + i * PROF;
                    *slot = PlayerProfile::from_wire_tagged(&data[off..off + PROF]).ok_or(Error::Fields)?;
                }
                let mut last_kills = [0u16; MAX_ARENA_PLAYERS];
                for (i, k) in last_kills.iter_mut().enumerate() {
                    let off = ROSTER_KILLS + i * 2;
                    *k = u16::from_le_bytes([data[off], data[off + 1]]);
                }
                let roster = ArenaRoster {
                    count: data[6],
                    max_players: data[7],
                    local_seat: data[8],
                    ready_mask: data[9],
                    team_mask: data[10],
                    slots,
                    last_winner: data[11],
                    last_kills,
                    countdown_secs: data[ROSTER_COUNTDOWN] & 0x3F,
                    in_progress: (data[ROSTER_COUNTDOWN] & 0x80) != 0,
                    warmup: (data[ROSTER_COUNTDOWN] & 0x40) != 0,
                };
                if !roster.valid() { return Err(Error::Fields); }
                Message::Roster {
                    rules: read_rules(data)?,
                    host_ready: data[5] & 1 != 0,
                    guest_ready: data[5] & 2 != 0,
                    roster,
                }
            }
            (11, 8) => {
                let required = GameVersion::from_wire([data[0], data[1], data[2], data[3]])
                    .ok_or(Error::Fields)?;
                let revision = word(28);
                Message::RejectVersion { required, revision }
            }
            (12, 1) if data[0] <= 1 => Message::SwitchTeam(data[0]),
            (12, 1) => return Err(Error::Fields),
            (13, CARNAGE_LEN) => {
                let mut kills = [0u16; MAX_ARENA_PLAYERS];
                let mut deaths = [0u16; MAX_ARENA_PLAYERS];
                let mut accolades = [0u8; MAX_ARENA_PLAYERS];
                for i in 0..MAX_ARENA_PLAYERS {
                    kills[i] = u16::from_le_bytes([data[7 + i * 2], data[8 + i * 2]]);
                    deaths[i] = u16::from_le_bytes([data[CARNAGE_DEATHS + i * 2], data[CARNAGE_DEATHS + 1 + i * 2]]);
                }
                accolades.copy_from_slice(&data[CARNAGE_ACCOLADES..CARNAGE_LEN]);
                let stats = CarnageStats {
                    round_seq: word(24),
                    count: data[4],
                    winner: data[5],
                    team_mask: data[6],
                    kills,
                    deaths,
                    accolades,
                };
                if !stats.valid() { return Err(Error::Fields); }
                Message::Carnage(stats)
            }
            (14, 1) if data[0] <= 2 => Message::CastVote(data[0]),
            (14, 1) => return Err(Error::Fields),
            (15, 8) => {
                let vs = MapVoteState {
                    options: [data[0], data[1], data[2]],
                    counts: [data[3], data[4], data[5]],
                    my_vote: data[6],
                    seconds_left: data[7],
                };
                if !vs.valid() { return Err(Error::Fields); }
                Message::VoteState(vs)
            }
            (16, 37) => {
                let mut text = [0u8; LOBBY_CHAT_MAX_LEN];
                text.copy_from_slice(&data[1..1 + LOBBY_CHAT_MAX_LEN]);
                let chat = ChatText { text, len: data[0] };
                if !chat.valid() { return Err(Error::Fields); }
                Message::SendChat(chat)
            }
            (17, 55) => {
                let mut sender = [0u8; 12];
                sender.copy_from_slice(&data[5..17]);
                let mut text = [0u8; LOBBY_CHAT_MAX_LEN];
                text.copy_from_slice(&data[19..19 + LOBBY_CHAT_MAX_LEN]);
                let msg = LobbyChat {
                    seq: word(24),
                    sender,
                    sender_len: data[4],
                    sender_color: data[17],
                    text: ChatText { text, len: data[18] },
                };
                if !msg.valid() { return Err(Error::Fields); }
                Message::Chat(msg)
            }
            (18, 1) if (data[0] as usize) < MAX_ARENA_PLAYERS => Message::VoteKick(data[0]),
            (18, 1) => return Err(Error::Fields),
            (19, 0) => Message::JoinWarmup,
            (1..=18, _) => return Err(Error::Length),
            _ => return Err(Error::Kind),
        };
        let pkt = Self {
            session: word(8), attempt: word(12), sequence: word(16), revision: word(20), message,
        };
        pkt.validate()?;
        Ok(pkt)
    }
}

#[cfg(test)]
mod tests;
