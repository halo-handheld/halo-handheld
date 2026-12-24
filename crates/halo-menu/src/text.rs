//! A single modal text request. The platform owns the keyboard and its buffers.
use crate::{MenuSfx, MenuState};
use halo_net::lobby::{
    protocol::{valid_password, PASSWORD_MAX},
    ChatText, LOBBY_CHAT_MAX_LEN,
};
use halo_net::relay::parse_ipv4;
use pack_format::campaign::{PlayerProfile, PROFILE_NAME_MAX, SERVICE_TAG_MAX};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextField {
    PlayerName,
    ServiceTag,
    ServerIp,
    ServerPort,
    LobbyChat,
    /// Private-lobby join password (never prefilled, never logged).
    ServerPassword,
}

impl TextField {
    pub const fn limit(self) -> usize {
        match self {
            Self::PlayerName => PROFILE_NAME_MAX,
            Self::ServiceTag => SERVICE_TAG_MAX,
            Self::ServerIp => 15,
            Self::ServerPort => 5,
            Self::LobbyChat => LOBBY_CHAT_MAX_LEN,
            Self::ServerPassword => PASSWORD_MAX,
        }
    }

    /// Use the same value in the menu and in the platform's initial text.
    pub fn value<'a>(self, menu: &'a MenuState, buf: &'a mut [u8; 15]) -> &'a str {
        let cfg = &menu.server.endpoint;
        match self {
            Self::PlayerName => menu.profile.as_str(),
            Self::ServiceTag => menu.profile.service_tag_str(),
            Self::ServerPort => decimal(cfg.port, buf),
            Self::ServerIp => ipv4(cfg.ip, buf),
            Self::LobbyChat | Self::ServerPassword => "",
        }
    }
}

pub(crate) fn ipv4(ip: [u8; 4], buf: &mut [u8; 15]) -> &str {
    let mut n = 0;
    for octet in ip {
        if n != 0 {
            buf[n] = b'.';
            n += 1;
        }
        let mut digits = [0; 3];
        let part = decimal(octet.into(), &mut digits).as_bytes();
        buf[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    core::str::from_utf8(&buf[..n]).unwrap_or("")
}

pub(crate) fn decimal(mut n: u16, buf: &mut [u8]) -> &str {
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

impl MenuState {
    pub fn text_request(&self) -> Option<TextField> {
        self.text_request
    }

    pub(crate) fn request_text(&mut self, field: TextField) {
        self.text_request = Some(field);
        self.status_ticks = 0;
        self.last_sfx = MenuSfx::Forward;
    }

    pub fn keyboard_failed(&mut self) {
        self.text_request = None;
        self.server.password_join = false;
        self.set_status("KEYBOARD UNAVAILABLE");
        self.last_sfx = MenuSfx::Error;
    }

    /// None cancels. Reject invalid input without silently rewriting a saved value.
    pub fn finish_text(&mut self, input: Option<&str>) {
        let Some(field) = self.text_request.take() else {
            return;
        };
        let Some(s) = input else {
            // Cancelling the password prompt abandons the pending locked-room join.
            self.server.password_join = false;
            return;
        };
        let error = match field {
            TextField::PlayerName => {
                if PlayerProfile::is_valid_input(s) {
                    let next = PlayerProfile::from_bytes(s.as_bytes(), self.profile.ffa_color)
                        .with_helmet(self.profile.helmet)
                        .with_visor(self.profile.visor_color)
                        .with_armor(self.profile.armor)
                        .with_service_tag(&self.profile.service_tag);
                    if next.as_str() != self.profile.as_str() {
                        self.set_profile(next);
                        self.profile_dirty = true;
                        self.set_status("PLAYER NAME SAVED");
                    }
                    return;
                }
                "USE A-Z  0-9  ACCENTS  CJK (12B MAX)"
            }
            TextField::ServiceTag => {
                let t = s.trim_matches(' ');
                if t.len() <= SERVICE_TAG_MAX && t.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    let next = self.profile.with_service_tag(t.as_bytes());
                    if next.service_tag != self.profile.service_tag {
                        self.set_profile(next);
                        self.profile_dirty = true;
                        self.set_status(if t.is_empty() { "SERVICE TAG CLEARED" } else { "SERVICE TAG SAVED" });
                    }
                    return;
                }
                "USE A-Z  0-9  (4 MAX)"
            }
            TextField::ServerIp => {
                if let Some(ip) = parse_ipv4(s).filter(|ip| {
                    (1..224).contains(&ip[0]) && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                }) {
                    self.server.endpoint.ip = ip;
                    return;
                }
                "CHECK SERVER ADDRESS"
            }
            TextField::ServerPort => {
                if let Ok(port) = s.parse::<u16>() {
                    if port != 0
                        && s.len() <= field.limit()
                        && s.bytes().all(|b| b.is_ascii_digit())
                    {
                        self.server.endpoint.port = port;
                        return;
                    }
                }
                "USE PORT 1 TO 65535"
            }
            TextField::LobbyChat => {
                if let Some(chat) = ChatText::from_str(s) {
                    if let Some((room, controller)) = self.room.as_mut() {
                        room.request_chat(chat);
                        controller.close_chat();
                        self.last_sfx = MenuSfx::Forward;
                    }
                    return;
                }
                "ENTER PRINTABLE TEXT"
            }
            TextField::ServerPassword => {
                let join = core::mem::take(&mut self.server.password_join);
                if valid_password(s.as_bytes()) {
                    self.server.set_password(s.as_bytes());
                    if join {
                        // Locked room chosen in the Server Browser: connect now.
                        self.server.browser.open = false;
                        self.server.browser.quick_join_pending = false;
                        self.status_ticks = 0;
                        self.begin_network(false);
                    } else {
                        self.set_status("SERVER PASSWORD SET");
                    }
                    return;
                }
                "PASSWORD: 1-16 PRINTABLE CHARACTERS"
            }
        };
        self.set_status(error);
        self.last_sfx = MenuSfx::Error;
    }
}
