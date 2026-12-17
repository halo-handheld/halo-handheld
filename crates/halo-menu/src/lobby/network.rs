//! Drive the handheld lobby immediately after MenuState input. Discovery
//! keys and sockets stay here. The renderer sees only labels and focus.
use super::{input::Controller, Lobby, Manifest, Map, Rules, Seat};
use crate::{MenuScreen, MenuSfx, MenuState};
use halo_net::{
    discovery::{Discovery, Label, Listing, Stage},
    lobby::protocol::{Admission, Guest, Phase, Refusal, REFRESH_MS},
    transport::{Link, Peer, Transport},
};
use halo_sim::controls::btn;
use pack_format::InputTick;

/// Platform glue for local content, UI diagnostics and session IDs. An
/// adapter can expose its own clock origin through the frame's now_ms.
pub trait Backend {
    type Adapter: Discovery;
    fn prepare(&mut self) -> Result<Manifest, &'static str>;
    fn map_problem(&self, _map: Map) -> Option<&'static str> { None }
    fn seed(&mut self) -> u32;
    fn explain(error: <Self::Adapter as Transport>::Error) -> &'static str;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Preparing, Opening, Scanning, Rooms, Connecting, Peers,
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
    pressed: u32,
}

impl Display {
    fn new(side: Seat) -> Self {
        Self {
            page: Page::Preparing, side, code: Label::EMPTY,
            rows: [None; VISIBLE], focus: None, more: false, cancel: false, missing: None, pressed: 0,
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
        self.network = Some(Display::new(if host { Seat::Host } else { Seat::Guest }));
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

pub struct Network<B: Backend> {
    backend: B,
    step: Step<B::Adapter>,
    list: Browser<B::Adapter>,
    refreshed: u32,
}

impl<B: Backend> Network<B> {
    /// Attaching enables the menu actions. No adapter or files open at boot.
    pub fn attach(menu: &mut MenuState, backend: B) -> Self {
        menu.network = Some(Display::new(Seat::Host));
        Self { backend, step: Step::Idle, list: List::empty(), refreshed: 0 }
    }

    pub fn frame(&mut self, menu: &mut MenuState, input: InputTick, now: u32) {
        if menu.screen != MenuScreen::AdHocLobby {
            if !matches!(self.step, Step::Idle) { self.close(menu, now); }
            return;
        }
        let Some(mut view) = menu.network.take() else { return };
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
            Err(message) => self.exit(menu, view.side, Some(message)),
        }
    }

    fn close(&mut self, menu: &mut MenuState, now: u32) {
        if let Step::Live(link) = core::mem::replace(&mut self.step, Step::Idle) {
            if let Some((room, _)) = menu.room.as_mut() { link.cancel(room, now); }
        }
        menu.room = None;
        self.list = List::empty();
    }

    fn exit(&mut self, menu: &mut MenuState, side: Seat, error: Option<&str>) {
        self.list = List::empty();
        menu.leave_lobby();
        menu.cursor = if side == Seat::Host { 1 } else { 2 };
        menu.network = Some(Display::new(side));
        if let Some(message) = error {
            menu.set_status(message);
            menu.last_sfx = MenuSfx::Error;
        }
    }

    fn advance(&mut self, step: Step<B::Adapter>, menu: &mut MenuState, view: &mut Display,
               input: InputTick, now: u32) -> Result<Step<B::Adapter>, &'static str> {
        let confirm = view.pressed & btn::CROSS != 0;
        let host = view.side == Seat::Host;
        match step {
            Step::Idle => Ok(Step::Prepare), // Display the preflight frame before card I/O.
            Step::Prepare => {
                let manifest = self.backend.prepare()?;
                if manifest.available() == 0 { return Err("NO COMPATIBLE MAPS"); }
                if manifest.simulation == 0 { return Err("INCOMPATIBLE BUILD"); }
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
                    view.page = Page::Scanning;
                    B::Adapter::scan(now).map_err(B::explain)?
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
                    view.page = Page::Scanning;
                    return Ok(Step::Open(content));
                }
                match adapter.poll(now).map_err(B::explain)? {
                    Stage::Scanning | Stage::Connecting => {}
                    Stage::Rooms => {
                        let new = view.page != Page::Rooms;
                        if new {
                            self.list = List::empty();
                            adapter.rooms(|r| self.list.push(Key::Room(r.key), r.name, r.detail));
                            self.list.index = (self.list.len > 0).then_some(0);
                            view.page = Page::Rooms;
                        }
                        if self.list.present(view, view.pressed) {
                            menu.last_sfx = MenuSfx::Cursor;
                        } else if !new && confirm {
                            if let Some(Listing { key: Key::Room(key), name, .. }) = self.list.selected() {
                                adapter.join(key, now).map_err(B::explain)?;
                                view.code = name;
                                view.page = Page::Connecting;
                                menu.last_sfx = MenuSfx::Forward;
                                self.list = List::empty();
                            }
                        }
                    }
                    Stage::Connected if host => {
                        let seed = self.backend.seed().max(1);
                        let peer = Peer::Host(Admission::new(content, seed));
                        let link = Link::new(adapter, peer).map_err(B::explain)?;
                        let mut room = Lobby::new();
                        let map = Map::ALL.into_iter().find(|&m| content.maps[m] != 0)
                            .ok_or("NO COMPATIBLE MAPS")?;
                        room.apply_rules(Seat::Host, Rules { map, ..Rules::DUEL })
                            .map_err(|_| "CHECK MATCH RULES")?;
                        let mut controller = Controller::new(Seat::Host, input);
                        controller.restrict(content);
                        menu.room = Some((room, controller));
                        view.page = Page::Room;
                        return Ok(Step::Live(link));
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
                                    .map_err(|_| "FAILED TO JOIN")?;
                                let link = Link::new(adapter, Peer::Guest(guest)).map_err(B::explain)?;
                                let mut controller = Controller::new(Seat::Guest, input);
                                controller.restrict(content);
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
                let (room, controller) = menu.room.as_mut().ok_or("LOBBY CLOSED")?;
                let accept = confirm && matches!(view.page, Page::Offer(_));
                link.tick(room, now, accept).map_err(B::explain)?;
                match link.peer() {
                    Peer::Host(host) => {
                        controller.restrict(host.compatible());
                        if let Some(missing) = view.missing.take() {
                            menu.set_status(self.backend.map_problem(missing).unwrap_or("MAP NOT SHARED"));
                        }
                    }
                    Peer::Guest(guest) => match guest.phase() {
                        Phase::Joining => view.page = Page::Contact,
                        Phase::Offered(rules) => view.page = Page::Offer(rules),
                        Phase::Accepting(_) => view.page = Page::Accepting,
                        Phase::Joined if view.page != Page::Room => {
                            // Do not carry the Accept edge into Ready.
                            controller.reseed(input);
                            view.page = Page::Room;
                            menu.last_sfx = MenuSfx::Forward;
                        }
                        Phase::Joined => {}
                        Phase::Rejected(reason) => return Err(refusal(reason)),
                        Phase::TimedOut => return Err("HOST TIMED OUT"),
                        Phase::Cancelled => return Err("LOBBY CLOSED"),
                    },
                }
                Ok(Step::Live(link))
            }
        }
    }
}

fn refusal(reason: Refusal) -> &'static str {
    match reason {
        Refusal::Full => "ROOM FULL",
        Refusal::Closed => "ROOM CLOSED",
        Refusal::Simulation => "GAME VERSIONS DIFFER",
        Refusal::Map => "MAP MISSING OR DIFFERENT",
        Refusal::UnsupportedRules => "ROOM RULES NOT SUPPORTED",
    }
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
                Some((room, _)) if room.can_start(Seat::Host).is_ok() => "READY",
                Some((room, _)) if room.has_guest() => "JOINED",
                _ => "OPEN",
            },
            _ => "WAIT",
        }
    }
}
