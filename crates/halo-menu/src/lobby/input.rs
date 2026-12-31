//! Pad-driven lobby UI. Drafts belong to one controller, while the room owns
//! confirmed rules and readiness. No rendering, sockets or campaign settings.

use super::{Block, Bots, ChatText, Launch, Lobby, Manifest, Rules, Seat, LOBBY_CHAT_PRESETS};
use crate::MenuPad;
use halo_sim::controls::btn;
use pack_format::campaign::Difficulty;
use pack_format::InputTick;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Room,
    Rules,
    ConfirmLeave,
    Carnage,
    Chat,
    Kick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Ready, Warmup, Team, Vote, Chat, Kick, Bots, Rules, Start, Leave,
    Map, Mode, Variant, Score, FriendlyFire, Count, Difficulty, Apply, Back, Stay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    Moved,
    Opened,
    Back,
    DraftChanged,
    RulesChanged,
    Ready(bool),
    WarmupJoined,
    TeamSwitched,
    VoteCast,
    KickVoted,
    OpenTypeChat,
    ChatSent,
    Load(Launch),
    Leave,
    Blocked(Block),
    Unsupported,
    LaunchUnavailable,
    StartMatch,
}

pub struct Controller {
    seat: Seat,
    pad: MenuPad,
    page: Page,
    cursor: usize,
    chat_cursor: usize,
    draft: Rules,
    draft_revision: u32,
    available_maps: u32,
    last_missing_map: Option<super::Map>,
    network: Option<Manifest>,
    playable: bool,
    arena_mode: bool,
    warmup_open: bool,
    team_switch: bool,
    vote_open: bool,
    vote_cursor: usize,
    kick_open: bool,
    kick_cursor: usize,
}

impl Controller {
    /// Seed the edge detector with the sample that opened the lobby. Cross
    /// held from Host/Join must be released before it can confirm Ready.
    pub fn new(seat: Seat, entry: InputTick) -> Self {
        let mut pad = MenuPad::new();
        pad.pressed(entry.buttons, entry.lx, entry.ly, true);
        Self {
            seat, pad, page: Page::Room, cursor: 0, chat_cursor: 0,
            draft: Rules::DUEL, draft_revision: 0, available_maps: u32::MAX,
            last_missing_map: None, network: None, playable: false,
            arena_mode: false,
            warmup_open: false,
            team_switch: false,
            vote_open: false,
            vote_cursor: 0,
            kick_open: false,
            kick_cursor: 0,
        }
    }

    pub(super) fn last_missing_map(&self) -> Option<super::Map> {
        self.last_missing_map
    }

    pub fn with_available_maps(mut self, mask: u32) -> Self {
        self.available_maps = mask;
        self
    }

    pub(super) fn reseed(&mut self, input: InputTick) {
        self.pad = MenuPad::new();
        self.pad.pressed(input.buttons, input.lx, input.ly, true);
    }

    pub(super) fn set_playable(&mut self, playable: bool) {
        self.playable = playable;
    }

    pub(super) fn restrict(&mut self, manifest: Manifest) {
        self.available_maps = manifest.available();
        self.network = Some(manifest);
    }

    pub(super) fn limits(&self) -> Option<Manifest> { self.network }

    pub fn seat(&self) -> Seat { self.seat }
    pub fn page(&self) -> Page { self.page }
    pub fn can_switch_team(&self) -> bool { self.team_switch }
    pub fn vote_cursor(&self) -> usize { self.vote_cursor }
    pub fn chat_cursor(&self) -> usize { self.chat_cursor }
    pub fn kick_cursor(&self) -> usize { self.kick_cursor }
    pub fn close_chat(&mut self) {
        if self.page == Page::Chat {
            self.room_page(if self.arena_mode { Row::Chat } else { Row::Ready });
        }
    }
    pub fn focused(&self) -> Row {
        let rows = self.rows();
        rows[self.cursor.min(rows.len() - 1)]
    }

    pub fn displayed_rules(&self, room: &Lobby) -> Rules {
        if self.page == Page::Rules { self.draft } else { room.rules() }
    }

    pub fn rows(&self) -> &'static [Row] {
        use Row::*;
        match self.page {
            Page::Room => match (self.seat, self.arena_mode, self.warmup_open, self.team_switch, self.vote_open, self.kick_open) {
                (Seat::Host, _, _, _, _, _) => &[Ready, Bots, Rules, Start, Leave],
                (Seat::Guest, true, true, true, true, true) => &[Ready, Warmup, Team, Vote, Chat, Kick, Leave],
                (Seat::Guest, true, true, true, true, false) => &[Ready, Warmup, Team, Vote, Chat, Leave],
                (Seat::Guest, true, true, true, false, true) => &[Ready, Warmup, Team, Chat, Kick, Leave],
                (Seat::Guest, true, true, true, false, false) => &[Ready, Warmup, Team, Chat, Leave],
                (Seat::Guest, true, true, false, true, true) => &[Ready, Warmup, Vote, Chat, Kick, Leave],
                (Seat::Guest, true, true, false, true, false) => &[Ready, Warmup, Vote, Chat, Leave],
                (Seat::Guest, true, true, false, false, true) => &[Ready, Warmup, Chat, Kick, Leave],
                (Seat::Guest, true, true, false, false, false) => &[Ready, Warmup, Chat, Leave],
                (Seat::Guest, true, false, true, true, true) => &[Ready, Team, Vote, Chat, Kick, Leave],
                (Seat::Guest, true, false, true, true, false) => &[Ready, Team, Vote, Chat, Leave],
                (Seat::Guest, true, false, true, false, true) => &[Ready, Team, Chat, Kick, Leave],
                (Seat::Guest, true, false, true, false, false) => &[Ready, Team, Chat, Leave],
                (Seat::Guest, true, false, false, true, true) => &[Ready, Vote, Chat, Kick, Leave],
                (Seat::Guest, true, false, false, true, false) => &[Ready, Vote, Chat, Leave],
                (Seat::Guest, true, false, false, false, true) => &[Ready, Chat, Kick, Leave],
                (Seat::Guest, true, false, false, false, false) => &[Ready, Chat, Leave],
                (Seat::Guest, false, _, true, true, _) => &[Ready, Team, Vote, Rules, Leave],
                (Seat::Guest, false, _, true, false, _) => &[Ready, Team, Rules, Leave],
                (Seat::Guest, false, _, false, true, _) => &[Ready, Vote, Rules, Leave],
                (Seat::Guest, false, _, false, false, _) => &[Ready, Rules, Leave],
            },
            Page::ConfirmLeave => &[Stay, Leave],
            Page::Carnage | Page::Chat | Page::Kick => &[Back],
            Page::Rules => match (self.seat, self.draft.bots, self.draft.mode.is_team()) {
                (Seat::Host, super::Bots::Off, true) => &[Map, Mode, Variant, Score, FriendlyFire, Bots, Apply, Back],
                (Seat::Host, super::Bots::Off, false) => &[Map, Mode, Variant, Score, Bots, Apply, Back],
                (Seat::Host, _, true) => &[Map, Mode, Variant, Score, FriendlyFire, Bots, Difficulty, Apply, Back],
                (Seat::Host, _, false) => &[Map, Mode, Variant, Score, Bots, Count, Difficulty, Apply, Back],
                (Seat::Guest, super::Bots::Off, true) => &[Map, Mode, Variant, Score, FriendlyFire, Bots, Back],
                (Seat::Guest, super::Bots::Off, false) => &[Map, Mode, Variant, Score, Bots, Back],
                (Seat::Guest, _, true) => &[Map, Mode, Variant, Score, FriendlyFire, Bots, Difficulty, Back],
                (Seat::Guest, _, false) => &[Map, Mode, Variant, Score, Bots, Count, Difficulty, Back],
            },
        }
    }

    fn room_page(&mut self, focus: Row) {
        self.page = Page::Room;
        self.cursor = self.rows().iter().position(|&r| r == focus).unwrap_or(0);
    }

    fn back(&mut self) -> Effect {
        match self.page {
            Page::Room => {
                self.page = Page::ConfirmLeave;
                self.cursor = 0;
                return Effect::Opened;
            }
            Page::Rules => self.room_page(Row::Rules),
            Page::Chat => self.room_page(if self.arena_mode { Row::Chat } else { Row::Ready }),
            Page::Kick => self.room_page(if self.kick_open { Row::Kick } else { Row::Ready }),
            Page::ConfirmLeave => self.room_page(Row::Ready),
            Page::Carnage => self.room_page(Row::Ready),
        }
        Effect::Back
    }

    fn commit(&self, room: &mut Lobby, rules: Rules) -> Effect {
        if let Some(limits) = self.network {
            if limits.supports(rules).is_err() { return Effect::Unsupported; }
        }
        let before = room.revision();
        match room.apply_rules(self.seat, rules) {
            Err(reason) => Effect::Blocked(reason),
            Ok(()) if room.revision() == before => Effect::Back,
            Ok(()) => Effect::RulesChanged,
        }
    }

    /// One 30 Hz sample, at most one action. Start never acts as Apply or
    /// Leave. R is deliberately not a confirmation in the network lobby.
    pub fn update(&mut self, room: &mut Lobby, input: InputTick) -> Effect {
        let is_arena = room.arena_roster().is_some();
        let warmup_active = self.seat == Seat::Guest
            && room.arena_roster().is_some_and(|ar| ar.warmup);
        let can_switch = self.seat == Seat::Guest
            && room.rules().mode.is_team()
            && room.arena_roster().is_some_and(|ar| !ar.in_progress);
        let vote_active = self.seat == Seat::Guest
            && room.map_vote().is_some_and(|v| v.seconds_left > 0);
        let kick_active = self.seat == Seat::Guest
            && room.arena_roster().is_some_and(|ar| ar.count >= 3 && !ar.in_progress);
        if self.arena_mode != is_arena
            || self.warmup_open != warmup_active
            || self.team_switch != can_switch
            || self.vote_open != vote_active
            || self.kick_open != kick_active
        {
            let prev_focus = self.focused();
            self.arena_mode = is_arena;
            self.warmup_open = warmup_active;
            self.team_switch = can_switch;
            self.vote_open = vote_active;
            self.kick_open = kick_active;
            if !kick_active && self.page == Page::Kick {
                self.room_page(Row::Ready);
            }
            if let Some(vs) = room.map_vote() {
                if self.vote_cursor >= vs.option_count() {
                    self.vote_cursor = 0;
                }
            }
            if self.page == Page::Room {
                let target = if prev_focus == Row::Vote && !vote_active {
                    Row::Ready
                } else {
                    prev_focus
                };
                self.cursor = self.rows().iter().position(|&r| r == target).unwrap_or(0);
            } else {
                let max = self.rows().len();
                if self.cursor >= max {
                    self.cursor = max.saturating_sub(1);
                }
            }
        }
        if room.take_carnage_pending() && !room.loading() {
            self.page = Page::Carnage;
            self.cursor = 0;
        }
        if self.page == Page::Carnage {
            let press = self.pad.pressed(input.buttons, input.lx, input.ly, true);
            if press & (btn::CROSS | btn::CIRCLE | btn::START) != 0 {
                self.room_page(if self.vote_open { Row::Vote } else { Row::Ready });
                return Effect::Back;
            }
            return Effect::None;
        }
        let held = self.pad.prev_buttons;
        let press = self.pad.pressed(input.buttons, input.lx, input.ly, true);
        if self.page == Page::Rules && room.revision() != self.draft_revision {
            self.room_page(Row::Rules);
            return Effect::Blocked(Block::StaleRevision);
        }
        if room.loading() {
            if press & btn::CIRCLE != 0 {
                if let Some(status) = room.load_status() {
                    room.cancel_load(status.ticket.revision);
                    return Effect::Back;
                }
            }
            return Effect::None;
        }
        if press & btn::CIRCLE != 0 { return self.back(); }

        if self.page == Page::Kick {
            let Some(ar) = room.arena_roster() else {
                self.room_page(Row::Ready);
                return Effect::Back;
            };
            let mut targets = [0u8; super::MAX_ARENA_PLAYERS];
            let mut tcnt = 0usize;
            for seat in 0..(ar.count as usize).min(super::MAX_ARENA_PLAYERS) {
                if seat != ar.local_seat as usize {
                    targets[tcnt] = seat as u8;
                    tcnt += 1;
                }
            }
            if tcnt == 0 {
                self.room_page(Row::Ready);
                return Effect::Back;
            }
            if self.kick_cursor >= tcnt {
                self.kick_cursor = tcnt - 1;
            }
            if press & (btn::UP | btn::DOWN) != 0 {
                self.kick_cursor = (self.kick_cursor + if press & btn::UP != 0 { tcnt - 1 } else { 1 }) % tcnt;
                return Effect::Moved;
            }
            if press & btn::CROSS != 0 {
                room.request_kick(targets[self.kick_cursor]);
                self.room_page(if self.kick_open { Row::Kick } else { Row::Ready });
                return Effect::KickVoted;
            }
            return Effect::None;
        }

        if self.page == Page::Chat {
            let max_idx = LOBBY_CHAT_PRESETS.len();
            if press & btn::SQUARE != 0 {
                return self.back();
            }
            if press & btn::UP != 0 {
                self.chat_cursor = match self.chat_cursor {
                    0 => max_idx.saturating_sub(1).max(1),
                    1 | 2 => 0,
                    n => n - 2,
                };
                return Effect::Moved;
            }
            if press & btn::DOWN != 0 {
                self.chat_cursor = if self.chat_cursor == 0 {
                    1
                } else if self.chat_cursor + 2 > max_idx {
                    0
                } else {
                    self.chat_cursor + 2
                };
                return Effect::Moved;
            }
            if press & (btn::LEFT | btn::RIGHT) != 0 && self.chat_cursor >= 1 {
                let toggled = ((self.chat_cursor - 1) ^ 1) + 1;
                if toggled <= max_idx {
                    self.chat_cursor = toggled;
                    return Effect::Moved;
                }
            }
            if press & btn::CROSS != 0 {
                if self.chat_cursor == 0 {
                    return Effect::OpenTypeChat;
                }
                let idx = (self.chat_cursor - 1).min(LOBBY_CHAT_PRESETS.len() - 1);
                if let Some(chat) = ChatText::from_str(LOBBY_CHAT_PRESETS[idx]) {
                    room.request_chat(chat);
                }
                self.close_chat();
                return Effect::ChatSent;
            }
            return Effect::None;
        }

        if self.page == Page::Room && press & btn::SQUARE != 0 {
            self.page = Page::Chat;
            self.chat_cursor = 0;
            return Effect::Opened;
        }

        if self.page == Page::Room && self.team_switch && press & btn::TRIANGLE != 0 {
            if let Some(ar) = room.arena_roster() {
                let next = 1 - ar.team(ar.local_seat as usize);
                room.request_team(next);
                return Effect::TeamSwitched;
            }
        }

        let row = self.focused();
        let cross = press & btn::CROSS != 0;
        if self.page == Page::Room && (press & btn::START != 0 || (cross && row == Row::Start)) {
            if self.network.is_some() {
                return match room.can_start(self.seat) {
                    Ok(()) if self.playable => Effect::StartMatch,
                    Ok(()) => Effect::LaunchUnavailable,
                    Err(reason) => Effect::Blocked(reason),
                };
            }
            return match room.begin_load(self.seat) {
                Ok(launch) => Effect::Load(launch),
                Err(reason) => Effect::Blocked(reason),
            };
        }
        if press & (btn::UP | btn::DOWN) != 0 {
            let n = self.rows().len();
            self.cursor = (self.cursor + if press & btn::UP != 0 { n - 1 } else { 1 }) % n;
            return Effect::Moved;
        }
        let horizontal = press & (btn::LEFT | btn::RIGHT);
        if !cross && horizontal == 0 { return Effect::None; }
        // A held direction may scroll or cycle values, but never flip Bots/Team
        // repeatedly, especially on the room page where it invalidates Ready.
        if matches!(row, Row::Bots | Row::Team | Row::FriendlyFire) && !cross && horizontal & !held == 0 {
            return Effect::None;
        }
        match row {
            Row::Ready if cross => {
                let value = !room.is_ready(self.seat);
                match room.set_ready(self.seat, room.revision(), value) {
                    Ok(()) => Effect::Ready(value),
                    Err(reason) => Effect::Blocked(reason),
                }
            }
            Row::Warmup if cross => {
                if room.is_ready(self.seat) && self.warmup_open {
                    room.request_warmup();
                    Effect::WarmupJoined
                } else {
                    Effect::Blocked(Block::NotReady)
                }
            }
            Row::Team if self.team_switch => {
                if let Some(ar) = room.arena_roster() {
                    let next = 1 - ar.team(ar.local_seat as usize);
                    room.request_team(next);
                    Effect::TeamSwitched
                } else {
                    Effect::None
                }
            }
            Row::Vote if self.vote_open => {
                if let Some(vs) = room.map_vote() {
                    let n = vs.option_count().max(1);
                    if !cross {
                        let left = horizontal == btn::LEFT;
                        self.vote_cursor = (self.vote_cursor + if left { n - 1 } else { 1 }) % n;
                        Effect::Moved
                    } else {
                        room.request_vote(self.vote_cursor as u8);
                        Effect::VoteCast
                    }
                } else {
                    Effect::None
                }
            }
            Row::Chat if cross => {
                self.page = Page::Chat;
                self.chat_cursor = 0;
                Effect::Opened
            }
            Row::Kick if cross && self.kick_open => {
                self.page = Page::Kick;
                self.kick_cursor = 0;
                Effect::Opened
            }
            Row::Rules if cross => {
                self.draft = room.rules();
                self.draft_revision = room.revision();
                self.page = Page::Rules;
                self.cursor = 0;
                Effect::Opened
            }
            Row::Bots if self.page == Page::Room => {
                let mut rules = room.rules();
                rules.bots = toggle_bots(rules.bots);
                self.commit(room, rules)
            }
            Row::Apply if cross => {
                let effect = self.commit(room, self.draft);
                self.room_page(Row::Rules);
                effect
            }
            Row::Map | Row::Mode | Row::Variant | Row::Score | Row::FriendlyFire | Row::Bots | Row::Count | Row::Difficulty => {
                if self.seat != Seat::Host { return Effect::Blocked(Block::HostOnly); }
                let mut next = self.draft;
                let left = !cross && horizontal == btn::LEFT;
                if row == Row::Map {
                    let mut cand = next.map;
                    let mut found = None;
                    let mut first_missing = None;
                    for _ in 1..super::Map::PVP_ALL.len() {
                        cand = if left { cand.prev() } else { cand.next() };
                        if self.available_maps & cand.mask() != 0 {
                            found = Some(cand);
                            break;
                        } else if first_missing.is_none() {
                            first_missing = Some(cand);
                        }
                    }
                    let Some(chosen) = found else {
                        self.last_missing_map = first_missing;
                        return Effect::Blocked(Block::MapUnavailable);
                    };
                    self.last_missing_map = None;
                    next.map = chosen;
                } else {
                    adjust(&mut next, row, left);
                    if self.available_maps & (next.map.mask()) == 0 {
                        self.last_missing_map = Some(next.map);
                        return Effect::Blocked(Block::MapUnavailable);
                    }
                }
                if self.network.is_some_and(|m| !m.capabilities.supports(next)) {
                    return Effect::Unsupported;
                }
                self.draft = next;
                Effect::DraftChanged
            }
            Row::Leave if cross && self.page == Page::ConfirmLeave => Effect::Leave,
            Row::Back | Row::Stay | Row::Leave if cross => self.back(),
            _ => Effect::None,
        }
    }
}

fn toggle_bots(bots: Bots) -> Bots {
    match bots {
        Bots::Off => Bots::Two(Difficulty::Normal),
        _ => Bots::Off,
    }
}

fn adjust(rules: &mut Rules, row: Row, left: bool) {
    match row {
        Row::Map => {
            rules.map = rules.map.other();
        }
        Row::Mode => {
            rules.mode = if left { rules.mode.prev() } else { rules.mode.next() };
            if !rules.mode.valid_score_limit(rules.score_limit) {
                rules.score_limit = rules.mode.default_score_limit();
            }
            if rules.mode.is_team() {
                if let Bots::One(d) = rules.bots {
                    rules.bots = Bots::Two(d);
                }
            }
        }
        Row::Variant => {
            rules.variant = if left { rules.variant.prev() } else { rules.variant.next() };
        }
        Row::Score => {
            let limits = rules.mode.score_limits();
            let i = limits.iter().position(|&n| n == rules.score_limit).unwrap_or(0);
            rules.score_limit = limits[(i + if left { 2 } else { 1 }) % 3];
        }
        Row::FriendlyFire => {
            rules.friendly_fire = !rules.friendly_fire;
        }
        Row::Bots => rules.bots = toggle_bots(rules.bots),
        Row::Count => {
            rules.bots = match rules.bots {
                Bots::One(d) => Bots::Two(d),
                Bots::Two(d) => Bots::One(d),
                Bots::Off => Bots::Off,
            };
        }
        Row::Difficulty => {
            let next = |d: Difficulty| Difficulty::from_u8((d as u8 + if left { 3 } else { 1 }) % 4);
            rules.bots = match rules.bots {
                Bots::One(d) => Bots::One(next(d)),
                Bots::Two(d) => Bots::Two(next(d)),
                Bots::Off => Bots::Off,
            };
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
