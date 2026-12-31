//! Host-side state for a two-human ad hoc room. The caller owns peer admission,
//! checks the session and maps the sender to a seat before applying an action.
//! Local practice uses its own MpMatchConfig and never passes through this module.

pub mod protocol;
mod content;
mod load;
pub use load::{LoadedMap, LoadFailure, LoadStage, LoadStatus, LoadTicket, LOAD_TIMEOUT_MS};
pub use content::{
    Capabilities, GameVersion, Manifest, Map, Maps, ReleasePhase, GAME_VERSION, MIN_COMPAT_VERSION,
};

use pack_format::campaign::{
    is_canonical_profile_char, uppercase_latin_char, Difficulty, MpMode, MpVariant, PlayerProfile,
};

/// Shared by all platforms. Revision 14 adds lobby countdown, Join-in-Progress, bot backfill,
/// live per-player ping, and versioned compatibility rejection.
/// Revision 18 carries modular armor in hello, state and six-seat rosters.
/// Revision 19 carries 4-char service tags (21-byte tagged profiles in hello, state and rosters),
/// the optional private-lobby password token (`HelloLocked`) and `Refusal::Password`.
/// Revision 20 adds the Warmup Arena: roster countdown-byte bit 6 (`warmup`), and play-channel
/// `PhaseReset` (kind 12), `ChatSend` (kind 13) and `Chat` (kind 14).
/// Revision 21 expands arena lobbies and matches to 8 players (up to 4v4), widens `ArenaVehicle`
/// seats to 4 bits (`EMPTY_SEAT = 15`), and bumps snapshot/transport MTU cap to 1344 B.
/// Revision 22 adds Sidewinder (`SIDEWINDER_MISSION_ID = 16`, +4 B manifest digest), Oddball &
/// Team Oddball (`ObjectiveState::Oddball`), and widens map pickups to 48 slots (`u64` mask).
pub const SIMULATION_REVISION: u32 = 22;

/// Maximum simultaneous human players supported by a dedicated arena server (up to 4v4).
pub const MAX_ARENA_PLAYERS: usize = 8;

/// Maximum ASCII characters in a single lobby chat message.
pub const LOBBY_CHAT_MAX_LEN: usize = 36;

/// Number of recent lobby chat messages displayed in the lobby UI.
pub const LOBBY_CHAT_HISTORY: usize = 3;

/// Curated 1-tap Halo lobby preset messages (scrollable list in the chat composer).
pub const LOBBY_CHAT_PRESETS: [&str; 14] = [
    "READY UP!",
    "GG!",
    "NICE SHOT!",
    "REMATCH?",
    "WAIT 1 MIN",
    "SWITCH TEAMS?",
    "FLAG!",
    "ONE MORE!",
    "HOLD ON",
    "GOOD LUCK!",
    "CHANGE MAP?",
    "GULCH NEXT?",
    "WATCH OUT!",
    "THANKS!",
];

/// Returns true for printable BMP Unicode characters permitted in lobby chat
/// (ASCII, Spanish/European accents, Cyrillic, Korean, Japanese, Chinese, CJK punctuation).
pub const fn is_valid_chat_char(c: char) -> bool {
    matches!(c as u32, 0x0020..=0x007E | 0x00A0..=0xD7FF | 0xF900..=0xFFFD)
}

/// Bounded UTF-8 lobby chat text (37 bytes on wire).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatText {
    pub text: [u8; LOBBY_CHAT_MAX_LEN],
    pub len: u8,
}

impl ChatText {
    pub const EMPTY: Self = Self {
        text: [0; LOBBY_CHAT_MAX_LEN],
        len: 0,
    };

    /// Trim, uppercase ASCII/Latin-1, and sanitize UTF-8 into a valid lobby message (<=36 bytes).
    pub fn from_str(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        let mut out = [0u8; LOBBY_CHAT_MAX_LEN];
        let mut n = 0usize;
        for ch in trimmed.chars() {
            if !is_valid_chat_char(ch) {
                return None;
            }
            let ch = uppercase_latin_char(ch);
            let clen = ch.len_utf8();
            if n + clen > LOBBY_CHAT_MAX_LEN {
                break;
            }
            let mut enc = [0u8; 4];
            let s = ch.encode_utf8(&mut enc);
            out[n..n + clen].copy_from_slice(s.as_bytes());
            n += clen;
        }
        while n > 0 && out[n - 1] == b' ' {
            n -= 1;
            out[n] = 0;
        }
        if n == 0 {
            return None;
        }
        Some(Self {
            text: out,
            len: n as u8,
        })
    }

    pub fn as_str(&self) -> &str {
        let n = (self.len as usize).min(LOBBY_CHAT_MAX_LEN);
        core::str::from_utf8(&self.text[..n]).unwrap_or("")
    }

    pub fn valid(&self) -> bool {
        let n = self.len as usize;
        if !(1..=LOBBY_CHAT_MAX_LEN).contains(&n) || !self.text[n..].iter().all(|&c| c == 0) {
            return false;
        }
        let Ok(s) = core::str::from_utf8(&self.text[..n]) else {
            return false;
        };
        s.chars().all(is_valid_chat_char) && s.chars().any(|c| !c.is_whitespace())
    }
}

/// Broadcast lobby chat message (55 bytes on wire, deduplicated by `seq`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LobbyChat {
    pub seq: u32,
    pub sender: [u8; 12],
    pub sender_len: u8,
    pub sender_color: u8,
    pub text: ChatText,
}

impl LobbyChat {
    pub fn from_profile(seq: u32, profile: PlayerProfile, text: ChatText) -> Self {
        let mut sender = [0u8; 12];
        let raw = profile.as_str().as_bytes();
        let n = raw.len().min(12);
        sender[..n].copy_from_slice(&raw[..n]);
        Self {
            seq,
            sender,
            sender_len: n as u8,
            sender_color: profile.ffa_color,
            text,
        }
    }

    pub fn sender_str(&self) -> &str {
        let n = (self.sender_len as usize).min(12);
        core::str::from_utf8(&self.sender[..n]).unwrap_or("SPARTAN")
    }

    pub fn text_str(&self) -> &str {
        self.text.as_str()
    }

    pub fn valid(&self) -> bool {
        let sn = self.sender_len as usize;
        if self.seq == 0 || !(1..=12).contains(&sn) || !self.sender[sn..].iter().all(|&c| c == 0) {
            return false;
        }
        let Ok(s) = core::str::from_utf8(&self.sender[..sn]) else {
            return false;
        };
        s.chars().all(is_canonical_profile_char) && self.text.valid()
    }
}

/// Complete dedicated-server lobby roster for 1..=6 connected players.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArenaRoster {
    pub count: u8,
    pub max_players: u8,
    pub local_seat: u8,
    pub ready_mask: u8,
    pub team_mask: u8,
    pub slots: [PlayerProfile; MAX_ARENA_PLAYERS],
    /// `u8::MAX` when no previous round result exists; otherwise FFA winning seat (`0..count`)
    /// or Team Slayer winning team (`0` = Red, `1` = Blue).
    pub last_winner: u8,
    /// Per-seat kills (FFA) or `[red_kills, blue_kills, ...]` (Team Slayer) from the last round.
    pub last_kills: [u16; MAX_ARENA_PLAYERS],
    /// Pre-load lobby countdown remaining in seconds (`0` = idle, `1..=60` = counting down).
    pub countdown_secs: u8,
    /// `true` when the arena match is already live and accepting Join-in-Progress.
    pub in_progress: bool,
    /// `true` while the dedicated server runs the unscored Warmup phase (JIP always open,
    /// joiners auto-ready, no score limit). Wire: bit 6 of the countdown byte.
    pub warmup: bool,
}

impl ArenaRoster {
    pub const EMPTY: Self = Self {
        count: 1,
        max_players: MAX_ARENA_PLAYERS as u8,
        local_seat: 0,
        ready_mask: 0,
        team_mask: 0,
        slots: [PlayerProfile::DEFAULT; MAX_ARENA_PLAYERS],
        last_winner: u8::MAX,
        last_kills: [0; MAX_ARENA_PLAYERS],
        countdown_secs: 0,
        in_progress: false,
        warmup: false,
    };

    pub fn valid(&self) -> bool {
        (1..=MAX_ARENA_PLAYERS as u8).contains(&self.count)
            && (2..=MAX_ARENA_PLAYERS as u8).contains(&self.max_players)
            && self.count <= self.max_players
            && self.local_seat < self.count
            && ((self.ready_mask as u16) >> self.count) == 0
            && ((self.team_mask as u16) >> self.count) == 0
            && (self.last_winner == u8::MAX || self.last_winner < MAX_ARENA_PLAYERS as u8)
            && self.countdown_secs <= 60
    }

    pub fn is_ready(&self, seat: usize) -> bool {
        seat < self.count as usize && (self.ready_mask & (1 << seat)) != 0
    }

    pub fn team(&self, seat: usize) -> u8 {
        if seat < self.count as usize && (self.team_mask & (1 << seat)) != 0 {
            1
        } else {
            0
        }
    }

    pub fn team_counts(&self) -> (usize, usize) {
        let blue = self.team_mask.count_ones() as usize;
        let red = (self.count as usize).saturating_sub(blue);
        (red, blue)
    }

    /// True when both teams have at least 1 player and team sizes differ by at most 1.
    pub fn teams_balanced(&self) -> bool {
        let (red, blue) = self.team_counts();
        red >= 1 && blue >= 1 && red.abs_diff(blue) <= 1
    }
}

/// Post-match MVP / fun accolade IDs carried in `CarnageStats::accolades`.
pub const ACCOLADE_NONE: u8 = 0;
pub const ACCOLADE_MVP: u8 = 1;
pub const ACCOLADE_SHARPSHOOTER: u8 = 2;
pub const ACCOLADE_DEMOLITIONIST: u8 = 3;
pub const ACCOLADE_ASSASSIN: u8 = 4;
pub const ACCOLADE_ROADKILL: u8 = 5;
pub const ACCOLADE_UNSTOPPABLE: u8 = 6;
pub const ACCOLADE_SURVIVOR: u8 = 7;
pub const ACCOLADE_PACIFIST: u8 = 8;
pub const ACCOLADE_MAX: u8 = ACCOLADE_PACIFIST;

pub const fn accolade_label(id: u8) -> &'static str {
    match id {
        ACCOLADE_MVP => "MVP",
        ACCOLADE_SHARPSHOOTER => "SHARPSHOOTER",
        ACCOLADE_DEMOLITIONIST => "DEMOLITION",
        ACCOLADE_ASSASSIN => "ASSASSIN",
        ACCOLADE_ROADKILL => "ROADKILL",
        ACCOLADE_UNSTOPPABLE => "UNSTOPPABLE",
        ACCOLADE_SURVIVOR => "SURVIVOR",
        ACCOLADE_PACIFIST => "PACIFIST",
        _ => "",
    }
}

/// Compact post-game carnage report stats (wire-exact, 37 bytes) for `MP-3A.02` + MVP accolades.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CarnageStats {
    pub round_seq: u32,
    pub count: u8,
    pub winner: u8,
    pub team_mask: u8,
    pub kills: [u16; MAX_ARENA_PLAYERS],
    pub deaths: [u16; MAX_ARENA_PLAYERS],
    pub accolades: [u8; MAX_ARENA_PLAYERS],
}

impl CarnageStats {
    pub fn valid(&self) -> bool {
        self.round_seq != 0
            && (2..=MAX_ARENA_PLAYERS as u8).contains(&self.count)
            && ((self.team_mask as u16) >> self.count) == 0
            && self.winner < MAX_ARENA_PLAYERS as u8
            && self.kills[self.count as usize..].iter().all(|&v| v == 0)
            && self.deaths[self.count as usize..].iter().all(|&v| v == 0)
            && self.accolades[..self.count as usize].iter().all(|&v| v <= ACCOLADE_MAX)
            && self.accolades[self.count as usize..].iter().all(|&v| v == 0)
    }

    pub fn team(&self, seat: usize) -> u8 {
        if seat < self.count as usize && (self.team_mask & (1 << seat)) != 0 {
            1
        } else {
            0
        }
    }

    pub fn team_scores(&self) -> (u16, u16) {
        let mut red = 0u16;
        let mut blue = 0u16;
        for i in 0..self.count as usize {
            if (self.team_mask & (1 << i)) != 0 {
                blue = blue.saturating_add(self.kills[i]);
            } else {
                red = red.saturating_add(self.kills[i]);
            }
        }
        (red, blue)
    }

    /// Returns seat indices `0..count` sorted by kills desc, then deaths asc.
    pub fn sorted_seats(&self) -> [usize; MAX_ARENA_PLAYERS] {
        let n = (self.count as usize).min(MAX_ARENA_PLAYERS);
        let mut order: [usize; MAX_ARENA_PLAYERS] = core::array::from_fn(|i| i);
        for i in 1..n {
            let key = order[i];
            let (kk, kd) = (self.kills[key], self.deaths[key]);
            let mut j = i;
            while j > 0 {
                let prev = order[j - 1];
                let (pk, pd) = (self.kills[prev], self.deaths[prev]);
                if pk < kk || (pk == kk && pd > kd) {
                    order[j] = prev;
                    j -= 1;
                } else {
                    break;
                }
            }
            order[j] = key;
        }
        order
    }
}

/// Compact interactive map voting state (wire-exact, 8 bytes) for `MP-3A.04`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapVoteState {
    /// `Map` wire IDs (`u8::MAX` for unused slots).
    pub options: [u8; 3],
    /// Live vote count for each option.
    pub counts: [u8; 3],
    /// Receiver's current vote (`0..=2`), or `u8::MAX` if not yet voted.
    pub my_vote: u8,
    /// Seconds remaining until winning map is locked (`0` = voting closed).
    pub seconds_left: u8,
}

impl MapVoteState {
    pub fn option_count(&self) -> usize {
        self.options.iter().take_while(|&&id| id != u8::MAX).count()
    }

    pub fn valid(&self) -> bool {
        let mut ended = false;
        for i in 0..3 {
            if self.options[i] == u8::MAX {
                ended = true;
                if self.counts[i] != 0 {
                    return false;
                }
            } else if ended || Map::from_id(self.options[i]).is_none() {
                return false;
            }
        }
        let n = self.option_count();
        n >= 2
            && (self.my_vote == u8::MAX || (self.my_vote as usize) < n)
            && self.seconds_left <= 60
    }

    /// Winning map (highest vote count; ties break to the earliest option).
    pub fn winner(&self) -> Option<Map> {
        let n = self.option_count();
        if n == 0 {
            return None;
        }
        let mut best = 0usize;
        for i in 1..n {
            if self.counts[i] > self.counts[best] {
                best = i;
            }
        }
        Map::from_id(self.options[best])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seat {
    Host,
    Guest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bots {
    Off,
    One(Difficulty),
    Two(Difficulty),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rules {
    pub map: Map,
    pub mode: MpMode,
    pub variant: MpVariant,
    pub score_limit: u16,
    pub bots: Bots,
    pub friendly_fire: bool,
}

impl Rules {
    pub const DUEL: Self = Self {
        map: Map::BattleCreek,
        mode: MpMode::SlayerFfa,
        variant: MpVariant::Classic,
        score_limit: 15,
        bots: Bots::Off,
        friendly_fire: false,
    };

    pub fn valid(self) -> bool {
        self.mode.valid_score_limit(self.score_limit)
            && !(self.mode.is_team() && matches!(self.bots, Bots::One(_)))
            && (self.mode.is_firefight() == self.map.is_firefight())
    }

    /// The two map spawn pools are separate from human seats. With two bots,
    /// use one start from each pool. FFA still scores each participant alone.
    pub const fn bot_counts(self) -> [u8; 2] {
        match self.bots {
            Bots::Off => [0, 0],
            Bots::One(_) => [1, 0],
            Bots::Two(_) => [1, 1],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
    HostOnly,
    MissingGuest,
    InvalidRules,
    MapUnavailable,
    StaleRevision,
    NotReady,
    Loading,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Launch {
    pub revision: u32,
    pub rules: Rules,
}

/// One room, from creation until launch or cancellation. Readiness is an
/// absolute value, never a toggle, so duplicated confirmations are harmless.
pub struct Lobby {
    revision: u32,
    rules: Rules,
    guest_present: bool,
    ready: [bool; 2],
    profiles: [PlayerProfile; 2],
    arena_roster: Option<ArenaRoster>,
    carnage: Option<CarnageStats>,
    carnage_seen: u32,
    carnage_pending: bool,
    map_vote: Option<MapVoteState>,
    vote_request: Option<u8>,
    team_request: Option<u8>,
    kick_request: Option<u8>,
    warmup_request: bool,
    chat_log: [Option<LobbyChat>; LOBBY_CHAT_HISTORY],
    chat_request: Option<ChatText>,
    loading: bool,
    barrier: Option<load::Barrier>,
    failure: Option<LoadFailure>,
    result: Option<crate::play::RoundResult>,
}

impl Lobby {
    pub const fn new() -> Self {
        Self {
            revision: 1,
            rules: Rules::DUEL,
            guest_present: false,
            ready: [false; 2],
            profiles: [PlayerProfile::DEFAULT, PlayerProfile::GUEST_DEFAULT],
            arena_roster: None,
            carnage: None,
            carnage_seen: 0,
            carnage_pending: false,
            map_vote: None,
            vote_request: None,
            team_request: None,
            kick_request: None,
            warmup_request: false,
            chat_log: [None; LOBBY_CHAT_HISTORY],
            chat_request: None,
            loading: false, barrier: None, failure: None, result: None,
        }
    }

    pub fn revision(&self) -> u32 { self.revision }
    pub fn rules(&self) -> Rules { self.rules }
    pub fn loading(&self) -> bool { self.loading }
    pub fn has_guest(&self) -> bool { self.guest_present }
    pub fn is_ready(&self, seat: Seat) -> bool { self.ready[seat as usize] }
    pub fn profile(&self, seat: Seat) -> PlayerProfile { self.profiles[seat as usize] }
    pub fn profiles(&self) -> [PlayerProfile; 2] { self.profiles }
    pub fn arena_roster(&self) -> Option<ArenaRoster> { self.arena_roster }
    pub fn set_arena_roster(&mut self, roster: Option<ArenaRoster>) {
        self.arena_roster = roster;
    }
    pub fn carnage(&self) -> Option<CarnageStats> { self.carnage }
    pub fn set_carnage(&mut self, stats: CarnageStats) {
        if stats.round_seq != self.carnage_seen {
            self.carnage_seen = stats.round_seq;
            self.carnage_pending = true;
        }
        self.carnage = Some(stats);
    }
    pub fn take_carnage_pending(&mut self) -> bool {
        core::mem::take(&mut self.carnage_pending)
    }
    pub fn map_vote(&self) -> Option<MapVoteState> { self.map_vote }
    pub fn set_map_vote(&mut self, vote: Option<MapVoteState>) { self.map_vote = vote; }
    pub fn request_vote(&mut self, option: u8) {
        if option <= 2 && !self.loading {
            self.vote_request = Some(option);
        }
    }
    pub fn take_vote_request(&mut self) -> Option<u8> {
        self.vote_request.take()
    }
    pub fn request_team(&mut self, team: u8) {
        if team <= 1 && !self.loading {
            self.team_request = Some(team);
        }
    }
    pub fn take_team_request(&mut self) -> Option<u8> {
        self.team_request.take()
    }
    pub fn request_kick(&mut self, seat: u8) {
        if (seat as usize) < MAX_ARENA_PLAYERS && !self.loading {
            self.kick_request = Some(seat);
        }
    }
    pub fn take_kick_request(&mut self) -> Option<u8> {
        self.kick_request.take()
    }
    pub fn request_warmup(&mut self) {
        if !self.loading && self.ready[Seat::Guest as usize] {
            self.warmup_request = true;
        }
    }
    pub fn take_warmup_request(&mut self) -> bool {
        core::mem::take(&mut self.warmup_request)
    }
    pub fn chat_log(&self) -> &[Option<LobbyChat>; LOBBY_CHAT_HISTORY] {
        &self.chat_log
    }
    pub fn push_chat(&mut self, msg: LobbyChat) {
        if !msg.valid() {
            return;
        }
        if self.chat_log.iter().flatten().any(|m| m.seq == msg.seq) {
            return;
        }
        for slot in &mut self.chat_log {
            if slot.is_none() {
                *slot = Some(msg);
                return;
            }
        }
        self.chat_log.rotate_left(1);
        self.chat_log[LOBBY_CHAT_HISTORY - 1] = Some(msg);
    }
    pub fn request_chat(&mut self, text: ChatText) {
        if text.valid() && !self.loading {
            self.chat_request = Some(text);
        }
    }
    pub fn take_chat_request(&mut self) -> Option<ChatText> {
        self.chat_request.take()
    }
    pub fn set_profile(&mut self, seat: Seat, profile: PlayerProfile) {
        // A replacement in a persistent arena must never inherit the
        // previous occupant's win when the lobby redraws.
        if self.profile(seat) != profile { self.result = None; }
        self.profiles[seat as usize] = profile;
    }

    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.ready = [false; 2];
        self.team_request = None;
        self.loading = false;
        self.barrier = None;
        self.failure = None;
        self.result = None;
    }

    pub fn last_result(&self) -> Option<crate::play::RoundResult> { self.result }

    // The host reopens the room only after receiving an exact result echo.
    // A guest stays in the old round until the new lobby revision arrives.
    pub fn finish_round(&mut self, ticket: LoadTicket, result: crate::play::RoundResult) {
        if result.round != ticket.round || !self.load_status().is_some_and(|s| s.confirmed && s.ticket == ticket) {
            return;
        }
        if ticket.seat == Seat::Host { self.invalidate(); }
        self.result = Some(result);
    }

    /// Server-side reopen after a dedicated 2..=6 player arena round completes.
    pub fn finish_arena_round(&mut self, ticket: LoadTicket) {
        if !self.load_status().is_some_and(|s| s.confirmed && s.ticket == ticket) {
            return;
        }
        if ticket.seat == Seat::Host { self.invalidate(); }
    }

    /// Call on an actual membership change. An occupied seat must be vacated
    /// before admitting a different peer, even if both use the same nickname.
    pub fn set_guest_present(&mut self, present: bool) {
        if self.guest_present != present {
            let interrupted = self.barrier.is_some();
            self.guest_present = present;
            if !present {
                self.profiles[Seat::Guest as usize] = PlayerProfile::GUEST_DEFAULT;
                self.arena_roster = None;
            }
            self.invalidate();
            if interrupted { self.failure = Some(LoadFailure::PeerLeft); }
        }
    }

    pub fn apply_rules(&mut self, seat: Seat, rules: Rules) -> Result<(), Block> {
        if seat != Seat::Host { return Err(Block::HostOnly); }
        if self.loading { return Err(Block::Loading); }
        if !rules.valid() { return Err(Block::InvalidRules); }
        if rules != self.rules {
            self.rules = rules;
            self.invalidate();
        }
        Ok(())
    }

    pub fn set_ready(&mut self, seat: Seat, revision: u32, ready: bool) -> Result<(), Block> {
        if revision != self.revision { return Err(Block::StaleRevision); }
        if self.loading { return Err(Block::Loading); }
        if !self.guest_present { return Err(Block::MissingGuest); }
        self.ready[seat as usize] = ready;
        Ok(())
    }

    pub fn can_start(&self, seat: Seat) -> Result<(), Block> {
        if seat != Seat::Host { return Err(Block::HostOnly); }
        if self.loading { return Err(Block::Loading); }
        if !self.guest_present { return Err(Block::MissingGuest); }
        if self.ready != [true; 2] { return Err(Block::NotReady); }
        Ok(())
    }

    /// Freeze the exact rules that were confirmed. Loading is still separate
    /// from gameplay. Both map loads must finish before a countdown can begin.
    pub fn begin_load(&mut self, seat: Seat) -> Result<Launch, Block> {
        self.can_start(seat)?;
        self.loading = true;
        Ok(Launch { revision: self.revision, rules: self.rules })
    }

    pub fn cancel_load(&mut self, revision: u32) {
        if self.loading && revision == self.revision {
            if self.barrier.is_some() { self.abort_load(LoadFailure::Cancelled); }
            else { self.invalidate(); }
        }
    }
}

impl Default for Lobby {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Seat::{Guest, Host};

    fn paired() -> Lobby {
        let mut room = Lobby::new();
        room.set_guest_present(true);
        room
    }

    fn ready_both(room: &mut Lobby) {
        for seat in [Host, Guest] {
            room.set_ready(seat, room.revision(), true).unwrap();
        }
    }

    #[test]
    fn new_room_is_a_duel_independent_of_offline_defaults() {
        let mut room = Lobby::new();
        assert_eq!(room.rules().map, Map::BattleCreek);
        assert_eq!(room.rules().mode, MpMode::SlayerFfa);
        assert_eq!(room.rules().score_limit, 15);
        assert_eq!(room.rules().bot_counts(), [0, 0]);
        assert_eq!(room.begin_load(Host), Err(Block::MissingGuest));
        assert_eq!(room.set_ready(Guest, room.revision(), true), Err(Block::MissingGuest));
    }

    #[test]
    fn launch_once_only_after_both_confirm() {
        let mut room = paired();
        let rev = room.revision();
        room.set_ready(Host, rev, true).unwrap();
        room.set_ready(Host, rev, true).unwrap();
        assert_eq!(room.begin_load(Host), Err(Block::NotReady));
        room.set_ready(Guest, rev, true).unwrap();
        room.set_ready(Guest, rev, false).unwrap();
        assert_eq!(room.begin_load(Host), Err(Block::NotReady));
        room.set_ready(Guest, rev, true).unwrap();
        assert_eq!(room.begin_load(Guest), Err(Block::HostOnly));
        assert_eq!(room.begin_load(Host), Ok(Launch { revision: rev, rules: Rules::DUEL }));
        assert_eq!(room.begin_load(Host), Err(Block::Loading));
        assert_eq!(room.apply_rules(Host, Rules::DUEL), Err(Block::Loading));
        assert_eq!(room.set_ready(Guest, rev, false), Err(Block::Loading));
    }

    #[test]
    fn bots_never_fill_a_human_seat_and_off_clears_both_counts() {
        let mut room = Lobby::new();
        let mut rules = Rules { bots: Bots::One(Difficulty::Normal), ..Rules::DUEL };
        room.apply_rules(Host, rules).unwrap();
        assert_eq!(room.rules().bot_counts(), [1, 0]);
        rules.bots = Bots::Two(Difficulty::Normal);
        rules.mode = MpMode::TeamSlayer;
        room.apply_rules(Host, rules).unwrap();
        assert_eq!(room.rules().bot_counts(), [1, 1]);
        assert_eq!(room.begin_load(Host), Err(Block::MissingGuest));
        room.set_guest_present(true);
        ready_both(&mut room);
        let old = room.revision();
        room.apply_rules(Host, Rules::DUEL).unwrap();
        assert!(!room.is_ready(Guest) && !room.is_ready(Host));
        assert_eq!(room.set_ready(Guest, old, true), Err(Block::StaleRevision));
        ready_both(&mut room);
        assert_eq!(room.begin_load(Host).unwrap().rules.bot_counts(), [0, 0]);
    }

    #[test]
    fn invalid_guest_and_noop_edits_preserve_the_agreement() {
        let mut room = paired();
        ready_both(&mut room);
        let rev = room.revision();
        assert_eq!(room.apply_rules(Guest, Rules::DUEL), Err(Block::HostOnly));
        for rules in [
            Rules { score_limit: 0, ..Rules::DUEL },
            Rules { score_limit: 16, ..Rules::DUEL },
            Rules { mode: MpMode::TeamSlayer, bots: Bots::One(Difficulty::Easy), ..Rules::DUEL },
        ] {
            assert_eq!(room.apply_rules(Host, rules), Err(Block::InvalidRules));
        }
        room.apply_rules(Host, Rules::DUEL).unwrap();
        room.set_guest_present(true);
        assert_eq!(room.revision(), rev);
        assert_eq!(room.can_start(Host), Ok(()));
    }

    #[test]
    fn disconnect_during_loading_requires_two_fresh_confirmations() {
        let mut room = paired();
        ready_both(&mut room);
        let old = room.begin_load(Host).unwrap();
        room.set_guest_present(false);
        assert!(!room.has_guest());
        assert_eq!(room.rules(), Rules::DUEL);
        assert_eq!(room.can_start(Host), Err(Block::MissingGuest));
        room.set_guest_present(true);
        assert_eq!(room.set_ready(Guest, old.revision, true), Err(Block::StaleRevision));
        assert_eq!(room.can_start(Host), Err(Block::NotReady));
        ready_both(&mut room);
        let new = room.begin_load(Host).unwrap();
        room.cancel_load(old.revision);
        assert_eq!(room.can_start(Host), Err(Block::Loading));
        room.cancel_load(new.revision);
        assert_eq!(room.can_start(Host), Err(Block::NotReady));
    }
}
