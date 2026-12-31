//! Drive the handheld lobby immediately after MenuState input. Discovery
//! keys and sockets stay here. The renderer sees only labels and focus.
use super::{input::Controller, Lobby, Manifest, Map, Rules, Seat};
use crate::{MenuScreen, MenuSfx, MenuState};
use halo_net::{
    discovery::{Discovery, Label, Listing, ScanProgress, Stage},
    lobby::{
        protocol::{Admission, Guest, Phase, Refusal, REFRESH_MS},
        GameVersion, LoadFailure, GAME_VERSION, MIN_COMPAT_VERSION,
    },
    play::{Driver, Movement},
    transport::{Link, Peer, Transport},
};
use halo_sim::controls::btn;
use pack_format::InputTick;

/// Platform glue for local content, UI diagnostics and session IDs. An
/// adapter can expose its own clock origin through the frame's now_ms.
pub trait Backend {
    type Adapter: Discovery;
    fn dedicated(&mut self, _config: halo_net::relay::RelayConfig, _now:u32)
        -> Result<Self::Adapter, &'static str> { Err("SERVER PLAY UNAVAILABLE") }
    fn prepare(&mut self) -> Result<Manifest, &'static str>;
    /// Optional non-blocking per-frame step for content hashing so the joining spinner animates live.
    /// Returns `Ok(None)` while still working, or `Ok(Some(manifest))` once ready.
    fn prepare_step(&mut self) -> Result<Option<Manifest>, &'static str> {
        self.prepare().map(Some)
    }
    fn map_problem(&self, _map: Map) -> Option<&'static str> { None }
    fn seed(&mut self) -> u32;
    fn explain(error: <Self::Adapter as Transport>::Error) -> &'static str;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Preparing, Opening, Scanning(ScanProgress), Rooms, Connecting, Peers,
    Contact, Offer(Rules), Accepting, Room,
}

pub(super) const VISIBLE: usize = 5;
const MAX: usize = 16;

pub(crate) struct Display {
    pub(super) page: Page,
    pub(super) side: Seat,
    pub(super) code: Label,
    pub(super) rows: [Option<(Label, Label)>; VISIBLE],
    pub(super) focus: Option<usize>,
    pub(super) more: bool,
    pub(super) cancel: bool,
    pub(super) missing: Option<Map>,
    pub(super) dedicated: bool,
    pub(super) playable: bool,
    pub(super) start_requested: bool,
    pressed: u32,
}

impl Display {
    pub(super) fn new(side: Seat, playable: bool) -> Self {
        Self {
            dedicated: false, page: Page::Preparing, side, code: Label::EMPTY,
            rows: [None; VISIBLE], focus: None, more: false, cancel: false, missing: None,
            playable, start_requested: false, pressed: 0,
        }
    }

    pub(crate) fn capture(&mut self, pressed: u32) -> bool {
        if self.page == Page::Room { return false; }
        self.pressed = pressed;
        self.cancel = pressed & btn::CIRCLE != 0;
        true
    }
}

impl MenuState {
    pub(crate) fn begin_network(&mut self, host: bool) {
        let playable = self.network.as_ref().is_some_and(|d| d.playable);
        self.server.active = self.screen == MenuScreen::DedicatedServer;
        let mut view = Display::new(if host { Seat::Host } else { Seat::Guest }, playable);
        view.dedicated = self.server.active;
        self.network = Some(view);
        self.room = None;
        self.screen = MenuScreen::AdHocLobby;
        self.last_sfx = MenuSfx::Forward;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Key<R, A> { Room(R), Player(A) }

struct List<K> {
    items: [Option<Listing<K>>; MAX],
    len: usize,
    index: Option<usize>,
}

impl<K: Copy + Eq> List<K> {
    fn empty() -> Self { Self { items: [None; MAX], len: 0, index: None } }

    fn push(&mut self, key: K, name: Label, detail: Label) {
        if self.len < MAX {
            self.items[self.len] = Some(Listing { key, name, detail });
            self.len += 1;
        }
    }

    fn selected(&self) -> Option<Listing<K>> { self.items[self.index?] }

    fn present(&mut self, display: &mut Display, pressed: u32) -> bool {
        let moved = self.len > 0 && pressed & (btn::UP | btn::DOWN) != 0;
        if moved {
            self.index = Some(match self.index {
                None => 0,
                Some(i) if pressed & btn::UP != 0 => (i + self.len - 1) % self.len,
                Some(i) => (i + 1) % self.len,
            });
        }
        let first = self.index.unwrap_or(0) / VISIBLE * VISIBLE;
        display.focus = self.index.map(|i| i - first);
        display.more = self.len > VISIBLE;
        for (i, row) in display.rows.iter_mut().enumerate() {
            *row = self.items.get(first + i).copied().flatten().map(|r| (r.name, r.detail));
        }
        moved
    }
}

enum Step<T: Discovery> {
    Idle, Prepare, Open(Manifest), Browse(T, Manifest), Live(Link<T>),
}

type Browser<T> = List<Key<<T as Discovery>::Room, <T as Transport>::Address>>;

enum AdvanceErr {
    Static(&'static str),
    Version(GameVersion),
}

impl From<&'static str> for AdvanceErr {
    fn from(s: &'static str) -> Self {
        Self::Static(s)
    }
}

pub struct Network<B: Backend> {
    backend: B,
    step: Step<B::Adapter>,
    list: Browser<B::Adapter>,
    refreshed: u32,
    playable: bool,
    reported_failure: Option<LoadFailure>,
    last_countdown_secs: u8,
}

impl<B: Backend> Network<B> {
    /// Attaching enables the menu actions. No adapter or files open at boot.
    pub fn attach(menu: &mut MenuState, backend: B) -> Self {
        menu.network = Some(Display::new(Seat::Host, false));
        Self {
            backend, step: Step::Idle, list: List::empty(), refreshed: 0,
            playable: false, reported_failure: None, last_countdown_secs: 0,
        }
    }

    /// Unlock live synchronized loading and 1v1 duel gameplay for devices that
    /// drive `DuelLoad` and `NetworkDuel`.
    pub fn with_play(mut self, menu: &mut MenuState) -> Self {
        self.playable = true;
        if let Some(view) = menu.network.as_mut() {
            view.playable = true;
        }
        self
    }

    pub fn has_live_link(&self) -> bool {
        matches!(self.step, Step::Live(_))
    }

    /// Service the active transport during gameplay (including Countdown, Playing,
    /// Results, and Pause). Returns `false` if the network link closed or failed.
    pub fn tick_game(
        &mut self,
        menu: &mut MenuState,
        now: u32,
        game: &mut impl Driver,
        input: Movement,
    ) -> bool {
        let side = menu.network.as_ref().map_or(Seat::Host, |d| d.side);
        let Step::Live(mut link) = core::mem::replace(&mut self.step, Step::Idle) else {
            self.exit(menu, side, Some("E208: LOBBY CLOSED"));
            return false;
        };
        let Some((room, _)) = menu.room.as_mut() else {
            self.exit(menu, side, Some("E208: LOBBY CLOSED"));
            return false;
        };
        let res = link.tick_game(room, now, game, input).map_err(B::explain);
        let dedicated = menu.network.as_ref().is_some_and(|d| d.dedicated);
        let peer_err = match link.peer() {
            Peer::Guest(guest) => match guest.phase() {
                Phase::Rejected(reason) => Some(AdvanceErr::Static(refusal(reason))),
                Phase::VersionMismatch { required, .. } => Some(AdvanceErr::Version(required)),
                Phase::TimedOut => Some(AdvanceErr::Static(if dedicated {
                    "E207: SERVER TIMED OUT"
                } else {
                    "E207: HOST TIMED OUT"
                })),
                Phase::Cancelled => Some(AdvanceErr::Static("E208: LOBBY CLOSED")),
                _ => None,
            },
            Peer::Host(_) => None,
        };
        match res {
            Ok(()) if peer_err.is_none() => {
                self.step = Step::Live(link);
                true
            }
            Ok(()) => {
                match peer_err {
                    Some(AdvanceErr::Version(req)) => self.exit_version(menu, side, req),
                    Some(AdvanceErr::Static(msg)) => self.exit(menu, side, Some(msg)),
                    None => self.exit(menu, side, None),
                }
                false
            }
            Err(message) => {
                self.exit(menu, side, Some(message));
                false
            }
        }
    }

    /// Return both peers to the connected Ad Hoc lobby after a round finishes
    /// or aborts without tearing down the live room transport.
    pub fn return_to_lobby(&mut self, menu: &mut MenuState, input: InputTick, status: Option<&str>) {
        if let Some((_, controller)) = menu.room.as_mut() {
            controller.reseed(input);
        }
        if let Some(view) = menu.network.as_mut() {
            view.page = Page::Room;
            view.cancel = false;
            view.start_requested = false;
            view.pressed = 0;
        }
        menu.screen = MenuScreen::AdHocLobby;
        if menu.server.active && menu.lobby().is_some_and(|l| l.load_failure() == Some(LoadFailure::Cancelled)) {
            // This is a revision reset after play. A map load never failed.
            self.reported_failure = Some(LoadFailure::Cancelled);
            menu.set_status("MATCH ENDED - LOBBY OPEN");
        } else if let Some(msg) = status {
            menu.set_status(msg);
        }
    }

    /// Explicitly leave an active match and tear down the Ad Hoc link cleanly.
    pub fn leave_game(&mut self, menu: &mut MenuState, now: u32) {
        let side = menu.network.as_ref().map_or(Seat::Host, |d| d.side);
        self.close(menu, now);
        self.exit(menu, side, None);
    }

    pub fn frame(&mut self, menu: &mut MenuState, input: InputTick, now: u32) {
        if menu.screen != MenuScreen::AdHocLobby {
            if !matches!(self.step, Step::Idle) { self.close(menu, now); }
            return;
        }
        let Some(mut view) = menu.network.take() else { return };
        view.playable = self.playable;
        if view.cancel {
            self.close(menu, now);
            self.exit(menu, view.side, None);
            return;
        }
        let step = core::mem::replace(&mut self.step, Step::Idle);
        match self.advance(step, menu, &mut view, input, now) {
            Ok(next) => {
                self.step = next;
                view.pressed = 0;
                menu.network = Some(view);
            }
            Err(AdvanceErr::Static(message)) => self.exit(menu, view.side, Some(message)),
            Err(AdvanceErr::Version(required)) => self.exit_version(menu, view.side, required),
        }
    }

    fn close(&mut self, menu: &mut MenuState, now: u32) {
        if let Step::Live(link) = core::mem::replace(&mut self.step, Step::Idle) {
            if let Some((room, _)) = menu.room.as_mut() { link.cancel(room, now); }
        }
        menu.room = None;
        self.list = List::empty();
        self.reported_failure = None;
        self.last_countdown_secs = 0;
    }

    fn exit_version(&mut self, menu: &mut MenuState, side: Seat, required: GameVersion) {
        let mut inner = [0u8; 48];
        let base = format_version_mismatch(&mut inner, required);
        let mut out = [0u8; 48];
        let prefix = b"E206: ";
        let mut n = 0usize;
        for &b in prefix.iter().chain(base.as_bytes().iter()) {
            if n < out.len() {
                out[n] = b;
                n += 1;
            }
        }
        let msg = core::str::from_utf8(&out[..n]).unwrap_or("E206: GAME UPDATE REQUIRED");
        self.exit(menu, side, Some(msg));
    }

    fn exit(&mut self, menu: &mut MenuState, side: Seat, error: Option<&str>) {
        self.list = List::empty();
        self.reported_failure = None;
        self.last_countdown_secs = 0;
        menu.leave_lobby();
        menu.server.clear_password();
        if menu.server.active {
            menu.screen = MenuScreen::DedicatedServer;
            menu.server.active = false;
            menu.cursor = 0;
            if menu.server.browser.enabled {
                menu.open_browser();
            }
        } else {
            menu.cursor = if side == Seat::Host { 2 } else { 3 };
        }
        menu.network = Some(Display::new(side, self.playable));
        if let Some(message) = error {
            menu.set_status(message);
            // Keep lobby-bounce errors readable on the Server Browser for 10s (instead of 4s)
            // so players never miss why a join bounced back.
            menu.status_ticks = 300;
            menu.last_sfx = MenuSfx::Error;
        }
    }

    fn advance(&mut self, step: Step<B::Adapter>, menu: &mut MenuState, view: &mut Display,
               input: InputTick, now: u32) -> Result<Step<B::Adapter>, AdvanceErr> {
        let confirm = view.pressed & btn::CROSS != 0;
        let host = view.side == Seat::Host;
        match step {
            Step::Idle => Ok(Step::Prepare), // Display the preflight frame before card I/O.
            Step::Prepare => {
                let Some(mut manifest) = self.backend.prepare_step()? else {
                    view.page = Page::Preparing;
                    return Ok(Step::Prepare);
                };
                manifest.profile = menu.profile;
                if view.dedicated {
                    manifest.capabilities = halo_net::lobby::Capabilities::ARENA;
                }
                if manifest.available() == 0 { return Err("E109: NO COMPATIBLE MAPS".into()); }
                if manifest.simulation == 0 { return Err("E110: INCOMPATIBLE BUILD".into()); }
                view.page = Page::Opening;
                Ok(Step::Open(manifest))
            }
            Step::Open(content) => {
                let adapter = if host {
                    let seed = self.backend.seed().max(1);
                    let (adapter, code) = B::Adapter::host(seed, now).map_err(B::explain)?;
                    view.code = code;
                    view.page = Page::Connecting;
                    adapter
                } else {
                    let adapter = if view.dedicated { self.backend.dedicated(menu.server.endpoint, now)? }
                        else { B::Adapter::scan(now).map_err(B::explain)? };
                    view.page = Page::Scanning(adapter.scan_progress());
                    adapter
                };
                Ok(Step::Browse(adapter, content))
            }
            Step::Browse(mut adapter, content) => {
                let rescan = view.pressed & btn::SQUARE != 0
                    || (confirm && self.list.len == 0 && view.page == Page::Rooms);
                if !host && rescan
                    && matches!(view.page, Page::Rooms | Page::Peers)
                {
                    self.list = List::empty();
                    view.code = Label::EMPTY;
                    view.page = Page::Opening;
                    return Ok(Step::Open(content));
                }
                match adapter.poll(now).map_err(B::explain)? {
                    Stage::Scanning => view.page = Page::Scanning(adapter.scan_progress()),
                    Stage::Connecting => {}
                    Stage::Rooms => {
                        let new = view.page != Page::Rooms;
                        if new || now.wrapping_sub(self.refreshed) >= REFRESH_MS {
                            let old = self.list.selected();
                            let was_empty = self.list.len == 0;
                            self.list = List::empty();
                            adapter.rooms(|r| self.list.push(Key::Room(r.key), r.name, r.detail));
                            self.list.index = if let Some(old) = old {
                                self.list.items.iter().position(|r| r.is_some_and(|p| p.key == old.key))
                                    .or_else(|| (self.list.len > 0).then_some(0))
                            } else {
                                (self.list.len > 0).then_some(0)
                            };
                            self.refreshed = now;
                            // Each dedicated lobby entry maps 1:1 to a single server room.
                            // Skip the redundant intermediate "AVAILABLE MATCHES" screen and
                            // join directly into the lobby so the player only has to Ready Up.
                            if view.dedicated && self.playable && self.list.len == 1 {
                                if let Some(Listing { key: Key::Room(key), name, .. }) = self.list.items[0] {
                                    adapter.join(key, now).map_err(B::explain)?;
                                    view.code = name;
                                    view.page = Page::Connecting;
                                    self.list = List::empty();
                                    self.refreshed = 0;
                                    return Ok(Step::Browse(adapter, content));
                                }
                            }
                            view.page = Page::Rooms;
                            if was_empty && self.list.len > 0 && !new {
                                view.pressed &= !btn::CROSS;
                            }
                        }
                        if self.list.present(view, view.pressed) {
                            menu.last_sfx = MenuSfx::Cursor;
                        } else if !new && (view.pressed & btn::CROSS != 0) {
                            if let Some(Listing { key: Key::Room(key), name, .. }) = self.list.selected() {
                                adapter.join(key, now).map_err(B::explain)?;
                                view.code = name;
                                view.page = Page::Connecting;
                                menu.last_sfx = MenuSfx::Forward;
                                self.list = List::empty();
                                self.refreshed = 0;
                            }
                        }
                    }
                    Stage::Connected if host => {
                        let seed = self.backend.seed().max(1);
                        let peer = Peer::Host(
                            Admission::new(content, seed).with_required_version(MIN_COMPAT_VERSION),
                        );
                        let link = Link::new(adapter, peer).map_err(B::explain)?;
                        let mut room = Lobby::new();
                        room.set_profile(Seat::Host, content.profile);
                        let map = Map::ALL.into_iter().find(|&m| content.maps[m] != 0)
                            .ok_or("E109: NO COMPATIBLE MAPS")?;
                        room.apply_rules(Seat::Host, Rules { map, ..Rules::DUEL })
                            .map_err(|_| "CHECK MATCH RULES")?;
                        let mut controller = Controller::new(Seat::Host, input);
                        controller.restrict(content);
                        controller.set_playable(self.playable);
                        menu.room = Some((room, controller));
                        view.page = Page::Room;
                        return Ok(Step::Live(link));
                    }
                    Stage::Connected if self.playable => {
                        // Streamlined playable join: skip manual peer selection and auto-contact the room's host!
                        let mut first_peer = None;
                        adapter.peers(|p| {
                            if first_peer.is_none() {
                                first_peer = Some(p.key);
                            }
                        }).map_err(B::explain)?;
                        if let Some(dst) = first_peer {
                            let guest = Guest::new(dst, content, self.backend.seed().max(1), now)
                                .map_err(|_| "E209: FAILED TO JOIN")?
                                .with_password(menu.server.password())
                                .with_loader();
                            let link = Link::new(adapter, Peer::Guest(guest)).map_err(B::explain)?;
                            let mut room = Lobby::new();
                            room.set_profile(Seat::Guest, content.profile);
                            let mut controller = Controller::new(Seat::Guest, input);
                            controller.restrict(content);
                            controller.set_playable(self.playable);
                            menu.room = Some((room, controller));
                            view.page = Page::Contact;
                            return Ok(Step::Live(link));
                        }
                        view.page = Page::Connecting;
                    }
                    Stage::Connected => {
                        let new = view.page != Page::Peers;
                        if new || now.wrapping_sub(self.refreshed) >= REFRESH_MS {
                            let old = self.list.selected();
                            self.list = List::empty();
                            adapter.peers(|p| self.list.push(Key::Player(p.key), p.name, p.detail))
                                .map_err(B::explain)?;
                            self.list.index = if let Some(old) = old {
                                self.list.items.iter().position(|r| r.is_some_and(|p| p.key == old.key))
                            } else {
                                // After losing focus, require a direction press. An
                                // automatic refresh must never redirect a later X.
                                (new && self.list.len > 0).then_some(0)
                            };
                            self.refreshed = now;
                            view.page = Page::Peers;
                            // A newly appeared peer must be shown before confirmation.
                            if old.is_none() { view.pressed &= !btn::CROSS; }
                        }
                        if self.list.present(view, view.pressed) {
                            menu.last_sfx = MenuSfx::Cursor;
                        } else if !new && view.pressed & btn::CROSS != 0 {
                            if let Some(Listing { key: Key::Player(dst), .. }) = self.list.selected() {
                                let guest = Guest::new(dst, content, self.backend.seed().max(1), now)
                                    .map_err(|_| "FAILED TO JOIN")?
                                    .with_password(menu.server.password());
                                let guest = if self.playable { guest.with_loader() } else { guest };
                                let link = Link::new(adapter, Peer::Guest(guest)).map_err(B::explain)?;
                                let mut controller = Controller::new(Seat::Guest, input);
                                controller.restrict(content);
                                controller.set_playable(self.playable);
                                menu.room = Some((Lobby::new(), controller));
                                view.page = Page::Contact;
                                menu.last_sfx = MenuSfx::Forward;
                                return Ok(Step::Live(link));
                            }
                        }
                    }
                }
                Ok(Step::Browse(adapter, content))
            }
            Step::Live(mut link) => {
                let mut status_err: Option<&'static str> = None;
                let mut status_info: Option<&'static str> = None;
                let mut joined_now = false;
                let mut countdown_beep = false;
                let mut countdown_go = false;
                {
                    let (room, controller) = menu.room.as_mut().ok_or("E208: LOBBY CLOSED")?;
                    if view.start_requested {
                        view.start_requested = false;
                        self.reported_failure = None;
                        if let Err(reason) = link.begin_load(room, now) {
                            status_err = Some(super::view::block_message(reason));
                        }
                    }
                    let auto_accept = self.playable
                        && matches!(link.peer(), Peer::Guest(g) if matches!(g.phase(), Phase::Offered(_)));
                    let accept = auto_accept || (confirm && matches!(view.page, Page::Offer(_)));
                    link.tick(room, now, accept).map_err(B::explain)?;
                    if room.loading() {
                        if self.last_countdown_secs > 0 {
                            countdown_go = true;
                        }
                        self.reported_failure = None;
                        self.last_countdown_secs = 0;
                    } else if let Some(failure) = room.load_failure() {
                        if self.reported_failure != Some(failure) {
                            self.reported_failure = Some(failure);
                            status_err = Some(load_failure_message(failure));
                        }
                        self.last_countdown_secs = 0;
                    } else {
                        self.reported_failure = None;
                        let cur_cd = room.arena_roster().map_or(0, |ar| ar.countdown_secs);
                        if cur_cd > 0 && cur_cd <= 5 && cur_cd != self.last_countdown_secs {
                            countdown_beep = true;
                        }
                        self.last_countdown_secs = cur_cd;
                    }
                    match link.peer() {
                        Peer::Host(host) => {
                            controller.restrict(host.compatible());
                            if let Some(missing) = view.missing.take() {
                                status_info = Some(
                                    self.backend.map_problem(missing)
                                        .or_else(|| {
                                            Map::PVP_ALL
                                                .into_iter()
                                                .filter(|&m| m != room.rules().map)
                                                .find_map(|m| self.backend.map_problem(m))
                                        })
                                        .unwrap_or("MAP NOT SHARED"),
                                );
                            }
                        }
                        Peer::Guest(guest) => match guest.phase() {
                            Phase::Joining => view.page = Page::Contact,
                            Phase::Offered(rules) => {
                                view.page = if self.playable { Page::Accepting } else { Page::Offer(rules) };
                            }
                            Phase::Accepting(_) => view.page = Page::Accepting,
                            Phase::Joined if view.page != Page::Room => {
                                // Do not carry the Accept edge into Ready.
                                controller.reseed(input);
                                view.page = Page::Room;
                                joined_now = true;
                            }
                            Phase::Joined => {}
                            Phase::Rejected(reason) => return Err(refusal(reason).into()),
                            Phase::VersionMismatch { required, .. } => {
                                return Err(AdvanceErr::Version(required));
                            }
                            Phase::TimedOut => {
                                return Err(if view.dedicated {
                                    "E207: SERVER TIMED OUT"
                                } else {
                                    "E207: HOST TIMED OUT"
                                }.into())
                            }
                            Phase::Cancelled => return Err("E208: LOBBY CLOSED".into()),
                        },
                    }
                }
                if joined_now {
                    menu.server.clear_password();
                    menu.last_sfx = MenuSfx::Forward;
                } else if countdown_go {
                    menu.last_sfx = MenuSfx::CountdownGo;
                } else if countdown_beep {
                    menu.last_sfx = MenuSfx::Countdown;
                }
                if let Some(msg) = status_info {
                    menu.set_status(msg);
                }
                if let Some(msg) = status_err {
                    menu.set_status(msg);
                    menu.last_sfx = MenuSfx::Error;
                }
                Ok(Step::Live(link))
            }
        }
    }
}

pub fn load_failure_message(reason: LoadFailure) -> &'static str {
    match reason {
        LoadFailure::Cancelled => "E301: MATCH LOAD CANCELLED",
        LoadFailure::Read => "E302: MAP FILE READ ERROR",
        LoadFailure::Content => "E303: MAP FILES DIFFER - RE-RUN SETUP",
        LoadFailure::Timeout => "E304: MATCH LOAD TIMED OUT",
        LoadFailure::PeerLeft => "E305: OTHER PLAYER LEFT",
    }
}

fn refusal(reason: Refusal) -> &'static str {
    match reason {
        Refusal::Full => "E201: ROOM FULL",
        Refusal::Closed => "E202: ROOM CLOSED",
        Refusal::Simulation => "E203: GAME VERSIONS DIFFER",
        Refusal::Map => "E204: MAP MISMATCH - RE-RUN SETUP",
        Refusal::UnsupportedRules => "E205: ROOM RULES NOT SUPPORTED",
        Refusal::Password => "E210: WRONG PASSWORD",
    }
}

pub fn format_version_mismatch<'a>(buf: &'a mut [u8; 48], required: GameVersion) -> &'a str {
    let mut vbuf = [0u8; 20];
    let ver = required.format_str(&mut vbuf);
    let mut n = 0usize;
    let push = |dst: &mut [u8; 48], idx: &mut usize, s: &[u8]| {
        for &b in s {
            if *idx < dst.len() {
                dst[*idx] = b;
                *idx += 1;
            }
        }
    };
    if GAME_VERSION < required {
        push(buf, &mut n, ver.as_bytes());
        push(buf, &mut n, b" REQUIRED");
    } else if GAME_VERSION > required {
        push(buf, &mut n, b"SERVER ON ");
        push(buf, &mut n, ver.as_bytes());
    } else {
        push(buf, &mut n, b"GAME UPDATE REQUIRED");
    }
    core::str::from_utf8(&buf[..n]).unwrap_or("GAME UPDATE REQUIRED")
}

impl MenuState {
    /// Milestones for the opt-in device launch trace. No addresses or player names.
    pub fn network_progress(&self) -> &'static str {
        if self.screen != MenuScreen::AdHocLobby { return "OFF"; }
        let Some(net) = &self.network else { return "OFF" };
        match net.page {
            Page::Rooms if net.rows[0].is_some() => "DISCOVERY",
            Page::Peers if net.rows[0].is_some() => "PEER",
            Page::Offer(_) => "OFFER",
            Page::Room => match self.room.as_ref() {
                Some((room, _)) if room.load_status().is_some_and(|s| s.confirmed) => "CONFIRMED",
                Some((room, _)) if room.loading() => "LOADING",
                Some((room, _)) if room.can_start(Seat::Host).is_ok() => "READY",
                Some((room, _)) if room.has_guest() => "JOINED",
                _ => "OPEN",
            },
            _ => "WAIT",
        }
    }
}

#[cfg(test)]
mod version_tests {
    use super::*;
    use halo_net::lobby::ReleasePhase;

    #[test]
    fn dedicated_browser_hides_endpoint_through_recovery() {
        use crate::lobby::view::{draw_frontend, Draw};
        let mut m = MenuState::new(MenuScreen::DedicatedServer, 0, false);
        m.server.endpoint.ip = [192, 168, 100, 254];
        m.server.endpoint.port = 65535;
        m.begin_network(false);
        for (progress, message) in [
            (ScanProgress::JoiningNetwork, "CONNECTING TO WI-FI"),
            (ScanProgress::Searching, "CONTACTING SERVER"),
            (ScanProgress::Reconnecting, "RECONNECTING TO WI-FI"),
            (ScanProgress::Retrying, "CONTACTING SERVER AGAIN"),
        ] {
            m.network.as_mut().unwrap().page = Page::Scanning(progress);
            let mut found = [false; 4];
            draw_frontend(&m, |item| {
                if let Draw::Text(_, _, _, text) = item {
                    for (i, target) in [message, "192.168.100.254", "65535", "[O] CANCEL"].iter().enumerate() {
                        found[i] |= text == *target;
                    }
                }
            });
            assert_eq!(found, [true, false, false, true], "{progress:?}");
        }
        let view = m.network.as_mut().unwrap();
        assert!(view.capture(btn::CIRCLE));
        assert!(view.cancel);
    }

    #[test]
    fn version_mismatch_formats_exact_required_version() {
        let mut buf = [0u8; 48];
        let mut vbuf = [0u8; 20];
        let newer = GameVersion {
            patch: GAME_VERSION.patch.saturating_add(1),
            ..GAME_VERSION
        };
        assert_eq!(
            format_version_mismatch(&mut buf, newer).strip_suffix(" REQUIRED"),
            Some(newer.format_str(&mut vbuf))
        );
        let future_rel = GameVersion {
            phase: ReleasePhase::Release,
            major: GAME_VERSION.major.saturating_add(1),
            minor: 0,
            patch: 0,
        };
        assert_eq!(
            format_version_mismatch(&mut buf, future_rel).strip_suffix(" REQUIRED"),
            Some(future_rel.format_str(&mut vbuf))
        );
        assert_eq!(format_version_mismatch(&mut buf, GAME_VERSION), "GAME UPDATE REQUIRED");
    }

    #[test]
    fn map_refusal_message_is_actionable_and_fits_status_bar() {
        for (reason, expected) in [
            (Refusal::Full, "E201: ROOM FULL"),
            (Refusal::Closed, "E202: ROOM CLOSED"),
            (Refusal::Simulation, "E203: GAME VERSIONS DIFFER"),
            (Refusal::Map, "E204: MAP MISMATCH - RE-RUN SETUP"),
            (Refusal::UnsupportedRules, "E205: ROOM RULES NOT SUPPORTED"),
            (Refusal::Password, "E210: WRONG PASSWORD"),
        ] {
            let msg = refusal(reason);
            assert_eq!(msg, expected);
            assert!(msg.len() <= 40, "{msg} too long for 480x272 browser status bar");
        }
        for (lf, expected) in [
            (LoadFailure::Cancelled, "E301: MATCH LOAD CANCELLED"),
            (LoadFailure::Read, "E302: MAP FILE READ ERROR"),
            (LoadFailure::Content, "E303: MAP FILES DIFFER - RE-RUN SETUP"),
            (LoadFailure::Timeout, "E304: MATCH LOAD TIMED OUT"),
            (LoadFailure::PeerLeft, "E305: OTHER PLAYER LEFT"),
        ] {
            let msg = load_failure_message(lf);
            assert_eq!(msg, expected);
            assert!(msg.len() <= 40, "{msg} too long for 480x272 status bar");
        }
        let mut m = MenuState::new(MenuScreen::DedicatedServer, 0, false);
        m.set_status(refusal(Refusal::Map));
        assert_eq!(m.status_str(), "E204: MAP MISMATCH - RE-RUN SETUP");
    }
}
