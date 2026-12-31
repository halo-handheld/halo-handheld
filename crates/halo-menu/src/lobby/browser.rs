//! The server list is a subpage of Direct IP. Keep input and focus keyed by
//! endpoint so an expired row cannot move a confirmation onto another host.
use super::view::{Draw, Ink};
use crate::{text::decimal, MenuSfx, MenuState};
use core::net::SocketAddrV4;
use halo_net::{
    browse::{Row, Scan},
    directory::{ENABLED, REGIONS},
    lobby::Map,
};
use halo_sim::controls::btn;

pub struct Browser {
    pub enabled: bool,
    pub open: bool,
    pub refresh: bool,
    pub favorites_dirty: bool,
    /// When true, automatically joins the busiest open compatible server as soon as scan finds one.
    pub quick_join_pending: bool,
    pub scan: Scan,
    pub notice: Option<&'static str>,
    focus: Option<SocketAddrV4>,
    filter: usize,
}

impl Browser {
    pub const NEW: Self = Self {
        enabled: ENABLED,
        open: false,
        refresh: false,
        favorites_dirty: false,
        quick_join_pending: false,
        scan: Scan::NEW,
        notice: None,
        focus: None,
        filter: 0,
    };
    fn rows(&self) -> impl Iterator<Item = &Row> {
        self.scan.rows().filter(|r| match self.filter {
            0 => true,
            1 => self.scan.favorites.contains(&Some(r.address)),
            n => r.info.region as usize == n - 2,
        })
    }
    pub fn sync(&mut self) {
        let addr = self
            .rows()
            .find(|r| Some(r.address) == self.focus)
            .or_else(|| self.rows().next())
            .map(|r| r.address);
        self.focus = addr;
    }
    fn selected(&self) -> Option<Row> {
        self.rows().find(|r| Some(r.address) == self.focus).copied()
    }

    /// Pick the busiest open compatible server with an installed map.
    /// Ranking: highest active player count -> lowest ping -> favorite -> first seen.
    pub fn best_quick_join(&self, installed_mask: u32) -> Option<Row> {
        let mut best: Option<Row> = None;
        for &r in self.scan.rows() {
            // Private (password) rooms are never auto-joined; players must pick them deliberately.
            if !r.joinable() || r.info.locked || (installed_mask & r.info.map.mask()) == 0 {
                continue;
            }
            let r_fav = self.scan.favorites.contains(&Some(r.address));
            let r_ping = r.ping.unwrap_or(u16::MAX);
            let better = match best {
                None => true,
                Some(b) => {
                    let b_fav = self.scan.favorites.contains(&Some(b.address));
                    let b_ping = b.ping.unwrap_or(u16::MAX);
                    (r.info.players, core::cmp::Reverse(r_ping), r_fav)
                        > (b.info.players, core::cmp::Reverse(b_ping), b_fav)
                }
            };
            if better {
                best = Some(r);
            }
        }
        best
    }
    fn favorite(&mut self, addr: SocketAddrV4) -> bool {
        let f = &mut self.scan.favorites;
        if let Some(slot) = f.iter_mut().find(|x| **x == Some(addr)) {
            *slot = None;
        } else if let Some(slot) = f.iter_mut().find(|x| x.is_none()) {
            *slot = Some(addr);
        } else {
            return false;
        }
        self.favorites_dirty = true;
        self.sync();
        true
    }
    fn filter_label(&self) -> &'static str {
        match self.filter {
            0 => "ALL",
            1 => "FAVORITES",
            n => REGIONS[n - 2],
        }
    }
    fn start(&mut self) {
        self.open = true;
        self.refresh = true;
        self.scan.reset();
        self.focus = None;
        self.notice = Some("CONNECTING TO WI-FI");
    }

    /// Format an in-game update notification banner when `halo-directory` reports a newer
    /// GitHub Release (`latest > GAME_VERSION`) or a required version (`GAME_VERSION < minimum`).
    /// Returns `Some((required, text))`, or `None` when the client is up to date.
    pub fn format_update_notice<'a>(&self, buf: &'a mut [u8; 40]) -> Option<(bool, &'a str)> {
        let notice = self.scan.release_notice?;
        let required = notice.update_required();
        if !required && !notice.update_available() {
            return None;
        }
        let ver = if required { notice.minimum } else { notice.latest };
        let mut vbuf = [0u8; 20];
        let vstr = ver.format_str(&mut vbuf);
        let mut n = 0usize;
        let push = |dst: &mut [u8; 40], idx: &mut usize, src: &[u8]| {
            for &b in src {
                if *idx < dst.len() {
                    dst[*idx] = b;
                    *idx += 1;
                }
            }
        };
        if required {
            push(buf, &mut n, b"UPDATE REQUIRED: ");
            push(buf, &mut n, vstr.as_bytes());
        } else {
            push(buf, &mut n, b"NEW VERSION ");
            push(buf, &mut n, vstr.as_bytes());
            push(buf, &mut n, b" OUT!");
        }
        core::str::from_utf8(&buf[..n]).ok().map(|s| (required, s))
    }
}
impl MenuState {
    pub(super) fn browser_input(&mut self, pressed: u32) {
        if pressed == 0 {
            return;
        }
        let b = &mut self.server.browser;
        self.last_sfx = MenuSfx::Cursor;
        if pressed & btn::CIRCLE != 0 {
            b.open = false;
            b.quick_join_pending = false;
            self.screen = crate::MenuScreen::MultiplayerHome;
            self.cursor = 1;
            self.status_ticks = 0;
            self.last_sfx = MenuSfx::Back;
        } else if pressed & btn::SELECT != 0 {
            b.open = false;
            b.quick_join_pending = false;
            self.last_sfx = MenuSfx::Back;
        } else if pressed & btn::SQUARE != 0 {
            b.quick_join_pending = false;
            b.start();
        } else if pressed & btn::L != 0 {
            self.quick_join_now();
        } else if pressed & btn::TRIANGLE != 0 {
            loop {
                b.filter = (b.filter + 1) % (REGIONS.len() + 2);
                if b.filter <= 1 || b.rows().next().is_some() {
                    break;
                }
            }
            b.sync();
        } else if pressed & (btn::UP | btn::DOWN) != 0 {
            let n = b.rows().count();
            if n > 0 {
                let index = b
                    .rows()
                    .position(|r| Some(r.address) == b.focus)
                    .unwrap_or(0);
                let next = if pressed & btn::UP != 0 {
                    (index + n - 1) % n
                } else {
                    (index + 1) % n
                };
                let addr = b.rows().nth(next).map(|r| r.address);
                b.focus = addr;
            }
        } else if pressed & btn::R != 0 {
            if let Some(addr) = b.focus {
                if !b.favorite(addr) {
                    self.set_status("FAVORITES FULL");
                    self.last_sfx = MenuSfx::Error;
                }
            }
        } else if pressed & btn::CROSS != 0 {
            let Some(row) = b.selected() else { return };
            if !row.joinable()
                || self.network.is_none()
                || self.installed_missions_mask & row.info.map.mask() == 0
            {
                self.last_sfx = MenuSfx::Error;
                return;
            }
            b.quick_join_pending = false;
            self.server.endpoint.ip = row.address.ip().octets();
            self.server.endpoint.port = row.address.port();
            self.status_ticks = 0;
            self.server.clear_password();
            if row.info.locked {
                // Ask for the password through the OSK; the join resumes in `finish_text`.
                self.server.password_join = true;
                self.request_text(crate::TextField::ServerPassword);
                return;
            }
            self.server.browser.open = false;
            self.begin_network(false);
        } else {
            self.last_sfx = MenuSfx::None;
        }
    }
    pub(crate) fn open_browser(&mut self) {
        self.status_ticks = 0;
        self.server.browser.filter = 0;
        self.server.browser.quick_join_pending = false;
        self.server.browser.start();
        self.last_sfx = MenuSfx::Forward;
    }
    pub(crate) fn open_quick_join(&mut self) {
        self.status_ticks = 0;
        self.server.browser.filter = 0;
        self.server.browser.start();
        self.server.browser.quick_join_pending = true;
        self.set_status("QUICK JOINING BUSIEST SERVER...");
        self.last_sfx = MenuSfx::Forward;
    }
    /// Join the busiest open compatible server immediately if available.
    pub fn quick_join_now(&mut self) -> bool {
        if self.network.is_none() {
            self.last_sfx = MenuSfx::Error;
            self.set_status("NETWORKING UNAVAILABLE");
            return false;
        }
        let Some(row) = self.server.browser.best_quick_join(self.installed_missions_mask) else {
            self.last_sfx = MenuSfx::Error;
            self.set_status("NO OPEN COMPATIBLE SERVERS");
            return false;
        };
        self.server.browser.open = false;
        self.server.browser.quick_join_pending = false;
        self.server.clear_password();
        self.server.endpoint.ip = row.address.ip().octets();
        self.server.endpoint.port = row.address.port();
        self.status_ticks = 0;
        self.begin_network(false);
        true
    }
    /// Called by the PSP browser pump after polling directory/pings: once the scan finishes
    /// (or finds an open server with live players), auto-joins when `quick_join_pending` is set.
    pub fn poll_quick_join(&mut self) -> bool {
        if !self.server.browser.open || !self.server.browser.quick_join_pending {
            return false;
        }
        if let Some(best) = self.server.browser.best_quick_join(self.installed_missions_mask) {
            // Wait for scan to finish so we always pick the truly busiest server, unless already finished.
            if !self.server.browser.scan.searching || best.info.players > 0 && best.ping.is_some() {
                return self.quick_join_now();
            }
            return false;
        }
        if !self.server.browser.scan.searching {
            self.server.browser.quick_join_pending = false;
            self.set_status("NO OPEN COMPATIBLE SERVERS");
            self.last_sfx = MenuSfx::Error;
        }
        false
    }
}

pub(super) fn draw(menu: &MenuState, draw: &mut impl FnMut(Draw<'_>)) {
    use Draw::*;
    use Ink::{Gold, Good, Header as HeaderInk, Label, Muted, Selected, Slow};
    let b = &menu.server.browser;
    draw(Header("SERVER BROWSER"));
    draw(Panel(12, 44, 468, 186));
    for (x, title) in [
        (30, "SERVER"),
        (182, "REGION"),
        (248, "MAP"),
        (356, "PLR"),
        (398, "PING MS"),
    ] {
        draw(Text(x, 50, HeaderInk, title));
    }
    let total_rows = b.rows().count();
    let index = b
        .rows()
        .position(|r| Some(r.address) == b.focus)
        .unwrap_or(0);
    let visible_rows = 5usize;
    let scroll_start = index.saturating_sub(visible_rows - 1).min(total_rows.saturating_sub(visible_rows));
    let has_scroll = total_rows > visible_rows;
    let focus_x1: i16 = if has_scroll { 456 } else { 463 };
    let mut buf = [0; 5];
    for (i, r) in b.rows().skip(scroll_start).take(visible_rows).enumerate() {
        let y = 72 + i as i16 * 22;
        let active = Some(r.address) == b.focus;
        if active {
            draw(Focus(17, y - 2, focus_x1, y + 17));
        }
        let ink = if !r.joinable() {
            Muted
        } else if active {
            Selected
        } else {
            Label
        };
        if b.scan.favorites.contains(&Some(r.address)) {
            draw(Text(21, y, Gold, "*"));
        }
        draw(Column(32, y, 146, ink, if r.info.title() == "COVENANT FIREFIGHT" { "COV. FIREFIGHT" } else { r.info.title() }));
        draw(Text(182, y, ink, REGIONS[r.info.region as usize]));
        if r.info.locked {
            draw(LockIcon(234, y + 1));
        }
        draw(Text(
            248,
            y,
            ink,
            match r.info.map {
                Map::BattleCreek => "BATTLE CREEK",
                Map::BloodGulch => "BLOOD GULCH",
                Map::HangEmHigh => "HANG EM HIGH",
                Map::ChillOut => "CHILL OUT",
                Map::Wizard => "WIZARD",
                Map::Damnation => "DAMNATION",
                Map::Sidewinder => "SIDEWINDER",
                Map::FirefightHalo => "HALO",
                Map::FirefightSpark => "343 SPARK",
            },
        ));
        let count = [b'0' + r.info.players, b'/', b'0' + r.info.capacity];
        draw(Text(
            356,
            y,
            ink,
            core::str::from_utf8(&count).unwrap_or(""),
        ));
        if !r.info.compatible() {
            draw(Text(398, y, Gold, "UPDATE"));
        } else if let Some(ms) = r.ping {
            draw(Text(
                398,
                y,
                match ms {
                    0..=80 => Good,
                    81..=160 => Gold,
                    _ => Slow,
                },
                decimal(ms, &mut buf),
            ));
        } else {
            draw(Text(396, y, Muted, "--"));
        }
    }
    if has_scroll {
        draw(ScrollBar {
            x: 460,
            y0: 70,
            y1: 179,
            offset: scroll_start as u16,
            visible: visible_rows as u16,
            total: total_rows as u16,
        });
    }
    if b.focus.is_none() {
        let busy = b.notice.is_some() || b.scan.searching || b.quick_join_pending;
        let msg = b.notice.unwrap_or(if b.scan.searching {
            "SEARCHING FOR SERVERS..."
        } else if b.filter == 1 {
            "NO FAVORITES ONLINE"
        } else if b.scan.directory_offline() {
            "DIRECTORY OFFLINE - TRY DIRECT IP"
        } else {
            "NO SERVERS FOUND"
        });
        if busy {
            draw(Spinner { cx: 46, cy: 118, radius: 11 });
            draw(Text(70, 111, Selected, msg));
        } else {
            draw(Text(30, 110, HeaderInk, msg));
        }
    } else if b.quick_join_pending {
        draw(Spinner { cx: 448, cy: 56, radius: 6 });
    }
    draw(Panel(12, 190, 468, 237));
    draw(Text(24, 195, Gold, b.filter_label()));
    if !menu.status_str().is_empty() {
        draw(Text(121, 195, Gold, menu.status_str()));
    } else if let Some(r) = b.selected() {
        let mode_str = match r.info.variant {
            pack_format::campaign::MpVariant::Classic => r.info.mode.short_name(),
            v => v.short_name(),
        };
        draw(Column(121, 195, 118, HeaderInk, mode_str));
        let mut vbuf = [0u8; 48];
        let status = if !r.info.compatible() {
            super::network::format_version_mismatch(&mut vbuf, r.info.minimum)
        } else if r.ping.is_none() {
            "NO REPLY"
        } else if r.info.players >= r.info.capacity {
            "SERVER FULL"
        } else if !r.info.open {
            "MATCH LOCKED"
        } else if menu.installed_missions_mask & r.info.map.mask() == 0 {
            "MAP MISSING"
        } else if r.info.locked {
            "[X] ENTER PASSWORD"
        } else if r.info.playing {
            "[X] JOIN IN PROGRESS"
        } else {
            "[X] JOIN LOBBY"
        };
        draw(Text(245, 195, Selected, status));
    } else {
        draw(Text(
            121,
            195,
            Label,
            if b.scan.master.is_some() {
                "DIRECTORY + LOCAL"
            } else {
                "LOCAL NETWORK"
            },
        ));
    }
    draw(Text(
        24,
        215,
        Label,
        "[L] QUICK JOIN   [TRI] FILTER   [R] FAV   [SQ] REFRESH",
    ));
    let mut ubuf = [0u8; 40];
    if let Some((_req, banner)) = b.format_update_notice(&mut ubuf) {
        draw(Text(24, 245, HeaderInk, "[SELECT] IP  [O] BACK"));
        draw(Column(200, 245, 268, Gold, banner));
    } else {
        draw(Text(24, 245, HeaderInk, "[SELECT] DIRECT IP   [O] BACK"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::net::Ipv4Addr;
    use halo_net::{
        directory::{encode, Info, Message, MAX_PACKET},
        lobby::{GAME_VERSION, SIMULATION_REVISION},
    };

    #[test]
    fn quick_join_picks_busiest_open_compatible_server_with_installed_map() {
        let mut b = Browser::NEW;
        let master = SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, 250), 27450);
        b.scan.master = Some(master);
        let mk = |ip_last: u8, players: u8, capacity: u8, open: bool, map: Map| {
            (
                SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, ip_last), 27400),
                Info {
                    name: *b"TEST SERVER         ",
                    region: 1,
                    map,
                    players,
                    capacity,
                    mode: pack_format::campaign::MpMode::SlayerFfa,
                    variant: pack_format::campaign::MpVariant::Classic,
                    playing: false,
                    open,
                    minimum: GAME_VERSION,
                    simulation: SIMULATION_REVISION,
                    locked: false,
                },
            )
        };
        let entries = [
            (mk(1, 6, 6, true, Map::BloodGulch), 15u32),  // full -> skipped
            (mk(2, 0, 6, true, Map::BattleCreek), 20u32), // 0 players
            (mk(3, 4, 6, true, Map::ChillOut), 70u32),    // 4 players, 70ms
            (mk(4, 4, 6, true, Map::HangEmHigh), 35u32),  // 4 players, 35ms (BEST)
            (mk(5, 5, 6, false, Map::BloodGulch), 10u32), // locked -> skipped
        ];
        let mut pkt = [0u8; MAX_PACKET];
        let mut query_id = None;
        b.scan.tick(1000, |_, bytes| {
            if let Some((id, Message::Query)) = halo_net::directory::decode(bytes) {
                query_id = Some(id);
            }
        });
        let list = halo_net::directory::encode_list(
            &mut pkt,
            query_id.unwrap(),
            entries.iter().map(|(e, _)| *e),
        );
        b.scan.receive(1000, master, list);
        let mut pings: [(SocketAddrV4, u64); 8] = [(master, 0); 8];
        let mut pcnt = 0usize;
        b.scan.tick(1000, |dst, bytes| {
            if let Some((id, Message::Ping)) = halo_net::directory::decode(bytes) {
                if pcnt < pings.len() {
                    pings[pcnt] = (dst, id);
                    pcnt += 1;
                }
            }
        });
        for &(dst, pid) in &pings[..pcnt] {
            if let Some(((_, info), rtt)) = entries.iter().find(|((a, _), _)| *a == dst) {
                let pong = encode(&mut pkt, pid, Message::Pong(*info));
                b.scan.receive(1000 + *rtt, dst, pong);
            }
        }

        let picked = b.best_quick_join(u32::MAX).unwrap();
        assert_eq!(picked.address.ip().octets()[3], 4);

        let no_hangem = u32::MAX & !Map::HangEmHigh.mask();
        let picked2 = b.best_quick_join(no_hangem).unwrap();
        assert_eq!(picked2.address.ip().octets()[3], 3);
    }

    fn info(locked: bool, players: u8, map: Map) -> Info {
        Info {
            name: *b"PRIVATE ROOM        ",
            region: 1,
            map,
            players,
            capacity: 6,
            mode: pack_format::campaign::MpMode::SlayerFfa,
            variant: pack_format::campaign::MpVariant::Classic,
            playing: false,
            open: true,
            minimum: GAME_VERSION,
            simulation: SIMULATION_REVISION,
            locked,
        }
    }

    /// Feed directory rows (and instant pongs) into a browser scan.
    fn load(b: &mut Browser, entries: &[(SocketAddrV4, Info, u32)]) {
        let master = SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, 250), 27450);
        b.scan.master = Some(master);
        let mut pkt = [0u8; MAX_PACKET];
        let mut query_id = None;
        b.scan.tick(1000, |_, bytes| {
            if let Some((id, Message::Query)) = halo_net::directory::decode(bytes) {
                query_id = Some(id);
            }
        });
        let list = halo_net::directory::encode_list(
            &mut pkt,
            query_id.unwrap(),
            entries.iter().map(|&(a, i, _)| (a, i)),
        );
        b.scan.receive(1000, master, list);
        let mut pings = [(master, 0u64); 8];
        let mut n = 0usize;
        b.scan.tick(1000, |dst, bytes| {
            if let Some((id, Message::Ping)) = halo_net::directory::decode(bytes) {
                pings[n] = (dst, id);
                n += 1;
            }
        });
        for &(dst, id) in &pings[..n] {
            let &(_, i, rtt) = entries.iter().find(|(a, ..)| *a == dst).unwrap();
            let pong = encode(&mut pkt, id, Message::Pong(i));
            b.scan.receive(1000 + rtt, dst, pong);
        }
    }

    fn addr(last: u8) -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, last), 27400)
    }

    #[test]
    fn quick_join_skips_locked_rooms_even_when_they_are_busiest() {
        let mut b = Browser::NEW;
        load(&mut b, &[
            (addr(1), info(true, 5, Map::BloodGulch), 10),  // busiest + fastest but locked
            (addr(2), info(false, 1, Map::BloodGulch), 90), // open
        ]);
        assert!(b.rows().find(|r| r.address == addr(1)).unwrap().joinable());
        assert_eq!(b.best_quick_join(u32::MAX).unwrap().address, addr(2));

        let mut only_locked = Browser::NEW;
        load(&mut only_locked, &[(addr(1), info(true, 5, Map::BloodGulch), 10)]);
        assert!(only_locked.best_quick_join(u32::MAX).is_none());
    }

    fn menu_with_rows(entries: &[(SocketAddrV4, Info, u32)]) -> MenuState {
        let mut m = MenuState::new(crate::MenuScreen::DedicatedServer, 0, false);
        m.network = Some(super::super::network::Display::new(super::super::Seat::Guest, true));
        m.installed_missions_mask = u32::MAX;
        m.server.browser.open = true;
        load(&mut m.server.browser, entries);
        m.server.browser.sync();
        m
    }

    #[test]
    fn locked_row_shows_marker_and_prompts_for_password_before_connecting() {
        use crate::TextField;
        let mut m = menu_with_rows(&[(addr(1), info(true, 1, Map::BloodGulch), 20)]);
        let (mut lock, mut hint) = (0, 0);
        draw(&m, &mut |d| {
            if let Draw::LockIcon(_, _) = d { lock += 1; }
            if let Draw::Text(_, _, _, "[X] ENTER PASSWORD") = d { hint += 1; }
        });
        assert_eq!((lock, hint), (1, 1));
        // X opens the OSK instead of connecting.
        m.browser_input(btn::CROSS);
        assert_eq!(m.text_request(), Some(TextField::ServerPassword));
        assert_ne!(m.screen, crate::MenuScreen::AdHocLobby);
        // Cancelling abandons the join and stores nothing.
        m.finish_text(None);
        assert_ne!(m.screen, crate::MenuScreen::AdHocLobby);
        assert!(m.server.password().is_empty() && !m.server.password_join);
        // Invalid input is rejected without connecting.
        m.browser_input(btn::CROSS);
        m.finish_text(Some(""));
        assert_ne!(m.screen, crate::MenuScreen::AdHocLobby);
        assert!(m.server.password().is_empty());
        // A valid password connects to the chosen server.
        m.browser_input(btn::CROSS);
        m.finish_text(Some("MOSS 117"));
        assert_eq!(m.screen, crate::MenuScreen::AdHocLobby);
        assert_eq!(m.server.password(), b"MOSS 117");
        assert_eq!(m.server.endpoint.ip, [198, 51, 100, 1]);
    }

    #[test]
    fn open_rows_never_show_a_lock_or_ask_for_a_password() {
        let mut m = menu_with_rows(&[(addr(2), info(false, 1, Map::BloodGulch), 20)]);
        let mut lock = 0;
        draw(&m, &mut |d| {
            if let Draw::LockIcon(_, _) = d { lock += 1; }
        });
        assert_eq!(lock, 0);
        m.server.set_password(b"stale");
        m.browser_input(btn::CROSS);
        assert!(m.text_request().is_none());
        assert_eq!(m.screen, crate::MenuScreen::AdHocLobby);
        assert!(m.server.password().is_empty());
    }
}
