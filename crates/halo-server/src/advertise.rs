//! Registration, LAN discovery and direct probes share the bound game port.
use super::{Arena, MpMode};
use halo_net::directory::{self as wire, Info, Message::*, MAX_PACKET};
use std::net::{SocketAddr, ToSocketAddrs};

pub(super) struct Advertiser {
    pub name: [u8; 16],
    pub region: u8,
    pub master: Option<SocketAddr>,
    pub secret: Option<Vec<u8>>,
    last_sent: Option<u32>,
}

impl Advertiser {
    pub fn new(name: &str, region: &str, master: Option<&str>) -> Result<Self, String> {
        Self::new_with_secret(name, region, master, None)
    }

    pub fn new_with_secret(
        name: &str,
        region: &str,
        master: Option<&str>,
        secret: Option<Vec<u8>>,
    ) -> Result<Self, String> {
        let name = name.trim();
        if name.is_empty() || name.len() > 16 || !name.bytes().all(|c| (32..=126).contains(&c)) {
            return Err("Name must be 1-16 printable ASCII characters".into());
        }
        let mut label = [b' '; 16];
        label[..name.len()].copy_from_slice(name.as_bytes());
        label.make_ascii_uppercase();
        let region = wire::REGIONS
            .iter()
            .position(|r| r.eq_ignore_ascii_case(region))
            .ok_or("Invalid region")? as u8;
        let master = match master {
            Some(host) => Some(
                host.to_socket_addrs()
                    .map_err(|e| e.to_string())?
                    .find(|s| matches!(s,SocketAddr::V4(a) if wire::valid(*a)))
                    .ok_or("Expected IPv4 directory HOST:PORT")?,
            ),
            None => None,
        };
        Ok(Self {
            name: label,
            region,
            master,
            secret: secret.filter(|s| !s.is_empty()),
            last_sent: None,
        })
    }
}

impl Arena {
    fn server_info(&self, ad: &Advertiser, playing: bool, jip: bool) -> Info {
        let players = self.occupied_count() as u8;
        Info {
            name: ad.name,
            region: ad.region,
            map: self.rules.map,
            players,
            capacity: self.max_players as u8,
            team: self.rules.mode == MpMode::TeamSlayer,
            playing,
            open: self.has_open_seat(playing, jip, players as usize),
            minimum: self.required_version,
            simulation: self.manifest.simulation,
        }
    }
    pub(super) fn has_open_seat(&self, playing: bool, jip: bool, occupied: usize) -> bool {
        ((!self.loading && !playing) || jip) && occupied < self.max_players
    }
    pub(super) fn heartbeat(&mut self, now: u32, playing: bool, jip: bool) {
        let Some(ad) = self.advertiser.as_ref() else {
            return;
        };
        let Some(master) = ad.master else { return };
        if ad.last_sent.is_some_and(|t| now.wrapping_sub(t) < 15_000) {
            return;
        }
        let mut buf = [0; MAX_PACKET];
        let bytes = wire::encode(&mut buf, 0, Register(self.server_info(ad, playing, jip)));
        let _ = self.socket.send_to(bytes, master);
        self.advertiser.as_mut().unwrap().last_sent = Some(now);
    }
    pub(super) fn discovery_reply(&self, from: SocketAddr, bytes: &[u8], playing: bool, jip: bool) {
        let Some(ad) = self.advertiser.as_ref() else {
            return;
        };
        let Some((id, packet)) = wire::decode(bytes) else {
            return;
        };
        let (reply_id, reply) = match packet {
            Challenge if Some(from) == ad.master => {
                let ack_id = match ad.secret.as_deref() {
                    Some(sec) => wire::sign_challenge(id, sec),
                    None => id,
                };
                (ack_id, Ack)
            }
            Ping => (id, Pong(self.server_info(ad, playing, jip))),
            _ => return,
        };
        let mut buf = [0; MAX_PACKET];
        let _ = self.socket.send_to(wire::encode(&mut buf, reply_id, reply), from);
    }
}
