//! Direct connect, fixed-size and independent of the handheld's network API.
use super::view::{Draw, Ink};
use crate::{MenuScreen, MenuSfx, MenuState};
use halo_net::relay::{RelayConfig, DEFAULT_PORT};
use halo_sim::controls::btn;

pub struct Server {
    pub endpoint: RelayConfig,
    pub active: bool,
    pub legacy_relay: bool,
}
impl Server {
    pub(crate) const DEFAULT: Self = Self {
        endpoint: RelayConfig {
            ip: [192, 168, 1, 100],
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
        if pressed & btn::CIRCLE != 0 {
            self.screen = MenuScreen::MultiplayerHome;
            self.cursor = 4;
            self.status_ticks = 0;
            self.last_sfx = MenuSfx::Back;
            return;
        }
        let cfg = &mut self.server.endpoint;
        if pressed & (btn::START | btn::CROSS) != 0 {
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
        if pressed & btn::LEFT != 0 {
            self.cursor = (self.cursor + 5) % 6
        } else if pressed & btn::RIGHT != 0 {
            self.cursor = (self.cursor + 1) % 6
        } else {
            let delta = if pressed & btn::UP != 0 {
                1
            } else if pressed & btn::DOWN != 0 {
                -1
            } else if pressed & btn::L != 0 {
                -10
            } else if pressed & btn::R != 0 {
                10
            } else if pressed & btn::TRIANGLE != 0 {
                100
            } else if pressed & btn::SQUARE != 0 {
                -100
            } else {
                return;
            };
            match self.cursor {
                i @ 0..=3 => cfg.ip[i] = (i32::from(cfg.ip[i]) + delta).rem_euclid(256) as u8,
                4 => cfg.port = ((i32::from(cfg.port) - 1 + delta).rem_euclid(65535) + 1) as u16,
                _ => {
                    cfg.ap_index = (cfg.ap_index + delta.signum()).rem_euclid(11);
                    cfg.ap_ssid_len = 0;
                }
            }
        }
        self.status_ticks = 0;
        self.last_sfx = MenuSfx::Cursor;
    }
}

fn number(mut n: u16, buf: &mut [u8; 5]) -> &str {
    let mut start = buf.len();
    loop {
        start -= 1;
        buf[start] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    core::str::from_utf8(&buf[start..]).unwrap_or("")
}
pub(super) fn draw(menu: &MenuState, draw: &mut impl FnMut(Draw<'_>)) {
    use Draw::*;
    use Ink::{Gold, Label, Muted, Selected};
    let cfg = menu.server.endpoint;
    draw(Header("DEDICATED SERVER"));
    draw(Panel(30, 48, 450, 144));
    draw(Text(46, 56, Ink::Header, "SERVER IP"));
    draw(Text(346, 56, Ink::Header, "PORT"));
    let mut buf = [0; 5];
    for i in 0..5 {
        let x = if i == 4 { 346 } else { 46 + 69 * i as i16 };
        let n = if i == 4 { cfg.port } else { cfg.ip[i] as u16 };
        if i == menu.cursor {
            draw(Focus(x - 6, 78, x + if i == 4 { 78 } else { 42 }, 100))
        }
        draw(Text(
            x,
            81,
            if i == menu.cursor { Selected } else { Label },
            number(n, &mut buf),
        ));
        if i < 3 {
            draw(Text(x + 50, 81, Muted, "."))
        }
    }
    if menu.cursor == 5 {
        draw(Focus(39, 109, 440, 132))
    }
    draw(Text(46, 112, Label, "WI-FI PROFILE"));
    draw(Text(
        346,
        112,
        Gold,
        if cfg.ap_index == 0 {
            "AUTO"
        } else {
            number(cfg.ap_index as u16, &mut buf)
        },
    ));
    draw(Panel(30, 151, 450, 201));
    draw(Text(46, 156, Ink::Header, "SLAYER   /   1V1   /   NO BOTS"));
    draw(Text(
        46,
        177,
        Gold,
        if menu.status_str().is_empty() {
            "[X] SAVE AND FIND MATCH"
        } else {
            menu.status_str()
        },
    ));
    draw(Panel(30, 206, 450, 234));
    draw(Text(46, 211, Label, "LEFT/RIGHT FIELD   UP/DOWN VALUE"));
    draw(Text(
        31,
        243,
        Muted,
        "L/R 10   SQUARE/TRIANGLE 100   [O] BACK",
    ));
}
