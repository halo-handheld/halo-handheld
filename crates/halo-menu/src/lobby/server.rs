//! Direct connect, fixed-size and independent of the handheld's network API.
use super::view::{Draw, Ink};
use crate::{MenuScreen, MenuSfx, MenuState, TextField};
use halo_net::relay::{RelayConfig, DEFAULT_PORT};
use halo_sim::controls::btn;

pub struct Server {
    pub browser: super::browser::Browser,
    pub endpoint: RelayConfig,
    pub active: bool,
    pub legacy_relay: bool,
}
impl Server {
    pub(crate) const DEFAULT: Self = Self {
        browser: super::browser::Browser::NEW,
        endpoint: RelayConfig {
            ip: [173, 255, 236, 101],
            port: DEFAULT_PORT,
            ap_index: 0,
            ap_ssid: [0; 32],
            ap_ssid_len: 0,
        },
        active: false,
        legacy_relay: false,
    };
}

impl MenuState {
    pub(crate) fn server_input(&mut self, pressed: u32) {
        if self.server.browser.enabled {
            if self.server.browser.open { return self.browser_input(pressed); }
            if pressed & btn::TRIANGLE != 0 { return self.open_browser(); }
        }
        if pressed & btn::CIRCLE != 0 {
            self.screen = MenuScreen::MultiplayerHome;
            self.cursor = 1;
            self.status_ticks = 0;
            self.last_sfx = MenuSfx::Back;
            return;
        }
        let cfg = &self.server.endpoint;
        if pressed & btn::START != 0 || (self.cursor == 0 && pressed & btn::CROSS != 0) {
            if cfg.ip[0] == 0 || cfg.ip[0] >= 224 || cfg.port == 0 {
                self.set_status("CHECK SERVER ADDRESS");
                self.last_sfx = MenuSfx::Error;
            } else if self.network.is_some() {
                self.status_ticks = 0;
                self.begin_network(false);
            } else {
                self.set_status("NETWORK UNAVAILABLE");
                self.last_sfx = MenuSfx::Error;
            }
            return;
        }
        let rows = self.row_count();
        if pressed & btn::UP != 0 {
            self.cursor = (self.cursor + rows - 1) % rows;
        } else if pressed & btn::DOWN != 0 {
            self.cursor = (self.cursor + 1) % rows;
        } else if pressed & btn::CROSS != 0 {
            self.request_text(if self.cursor == 1 {
                TextField::ServerIp
            } else {
                TextField::ServerPort
            });
            return;
        } else {
            return;
        }
        self.status_ticks = 0;
        self.last_sfx = MenuSfx::Cursor;
    }
}

pub(super) fn draw(menu: &MenuState, draw: &mut impl FnMut(Draw<'_>)) {
    use Draw::*;
    use Ink::{Gold, Label, Muted, Selected};
    if menu.server.browser.enabled && menu.server.browser.open {
        return super::browser::draw(menu, draw);
    }
    draw(Header("DIRECT IP CONNECT"));
    draw(Panel(30, 56, 450, 140));
    let mut buf = [0; 15];
    for (index, label) in [(1, "SERVER IP"), (2, "PORT")] {
        let y = 70 + (index as i16 - 1) * 34;
        let active = menu.cursor == index;
        if active {
            draw(Focus(38, y - 4, 442, y + 20));
        }
        let value = if index == 1 {
            TextField::ServerIp.value(menu, &mut buf)
        } else {
            TextField::ServerPort.value(menu, &mut buf)
        };
        draw(Text(46, y, if active { Selected } else { Label }, label));
        draw(Text(238, y, if active { Gold } else { Label }, value));
    }
    draw(Panel(30, 152, 450, 196));
    if menu.cursor == 0 {
        draw(Focus(38, 161, 442, 186));
    }
    draw(Text(
        46,
        165,
        if menu.cursor == 0 { Gold } else { Label },
        "SAVE AND FIND MATCH",
    ));
    if menu.server.browser.enabled {
        draw(Text(249, 165, Ink::Header, "[TRIANGLE] BROWSE"));
    }
    let hint = match menu.cursor {
        0 => "SLAYER   /   TEAM SLAYER   /   2-6 PLAYERS",
        1 => "[X] EDIT SERVER IP",
        _ => "[X] EDIT PORT",
    };
    draw(Panel(30, 207, 450, 261));
    if menu.status_str().is_empty() {
        draw(Text(46, 214, Ink::Header, hint));
    } else {
        draw(Text(46, 214, Gold, menu.status_str()));
    }
    draw(Text(
        46,
        237,
        Muted,
        "UP/DOWN SELECT   START CONNECT   [O] BACK",
    ));
}
