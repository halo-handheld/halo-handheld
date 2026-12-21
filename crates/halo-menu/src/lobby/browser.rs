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
            self.screen = crate::MenuScreen::MultiplayerHome;
            self.cursor = 1;
            self.status_ticks = 0;
            self.last_sfx = MenuSfx::Back;
        } else if pressed & btn::SELECT != 0 {
            b.open = false;
            self.last_sfx = MenuSfx::Back;
        } else if pressed & btn::SQUARE != 0 {
            b.start();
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
            b.open = false;
            self.server.endpoint.ip = row.address.ip().octets();
            self.server.endpoint.port = row.address.port();
            self.status_ticks = 0;
            self.begin_network(false);
        } else {
            self.last_sfx = MenuSfx::None;
        }
    }
    pub(crate) fn open_browser(&mut self) {
        self.status_ticks = 0;
        self.server.browser.filter = 0;
        self.server.browser.start();
        self.last_sfx = MenuSfx::Forward;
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
        (169, "REGION"),
        (243, "MAP"),
        (354, "PLR"),
        (396, "PING MS"),
    ] {
        draw(Text(x, 50, HeaderInk, title));
    }
    let index = b
        .rows()
        .position(|r| Some(r.address) == b.focus)
        .unwrap_or(0);
    let mut buf = [0; 5];
    for (i, r) in b.rows().skip(index.saturating_sub(4)).take(5).enumerate() {
        let y = 72 + i as i16 * 22;
        let active = Some(r.address) == b.focus;
        if active {
            draw(Focus(17, y - 2, 463, y + 17));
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
        draw(Column(32, y, 130, ink, r.info.title()));
        draw(Text(169, y, ink, REGIONS[r.info.region as usize]));
        draw(Text(
            243,
            y,
            ink,
            match r.info.map {
                Map::BattleCreek => "BATTLE CREEK",
                Map::BloodGulch => "BLOOD GULCH",
                Map::HangEmHigh => "HANG EM HIGH",
                Map::ChillOut => "CHILL OUT",
            },
        ));
        let count = [b'0' + r.info.players, b'/', b'0' + r.info.capacity];
        draw(Text(
            354,
            y,
            ink,
            core::str::from_utf8(&count).unwrap_or(""),
        ));
        if !r.info.compatible() {
            draw(Text(396, y, Gold, "UPDATE"));
        } else if let Some(ms) = r.ping {
            draw(Text(
                396,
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
    if b.focus.is_none() {
        let msg = b.notice.unwrap_or(if b.scan.searching {
            "SEARCHING FOR SERVERS..."
        } else if b.filter == 1 {
            "NO FAVORITES ONLINE"
        } else if b.scan.directory_offline() {
            "DIRECTORY OFFLINE - TRY DIRECT IP"
        } else {
            "NO SERVERS FOUND"
        });
        draw(Text(30, 110, HeaderInk, msg));
    }
    draw(Panel(12, 190, 468, 237));
    draw(Text(24, 195, Gold, b.filter_label()));
    if !menu.status_str().is_empty() {
        draw(Text(121, 195, Gold, menu.status_str()));
    } else if let Some(r) = b.selected() {
        draw(Text(
            121,
            195,
            HeaderInk,
            if r.info.team { "TEAM SLAYER" } else { "SLAYER" },
        ));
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
        "[TRIANGLE] FILTER    [R] FAVORITE    [SQUARE] REFRESH",
    ));
    let mut ubuf = [0u8; 40];
    if let Some((_req, banner)) = b.format_update_notice(&mut ubuf) {
        draw(Text(24, 245, HeaderInk, "[SELECT] IP  [O] BACK"));
        draw(Column(200, 245, 268, Gold, banner));
    } else {
        draw(Text(24, 245, HeaderInk, "[SELECT] DIRECT IP   [O] BACK"));
    }
}
