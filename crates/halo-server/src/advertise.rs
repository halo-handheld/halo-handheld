//! Registration, LAN discovery and direct probes share the bound game port.
use super::Arena;
use halo_net::directory::{self as wire, Info, Message::*, MAX_PACKET};
use std::net::{SocketAddr, ToSocketAddrs};

pub(super) struct Advertiser {
    pub name: [u8; wire::NAME_LEN],
    pub region: u8,
    pub master_host: Option<String>,
    pub master: Option<SocketAddr>,
    pub secret: Option<Vec<u8>>,
    last_sent: Option<u32>,
    last_challenge: Option<u32>,
    last_resolved: Option<u32>,
}

fn resolve_master(host: &str) -> Result<SocketAddr, String> {
    host.to_socket_addrs()
        .map_err(|e| e.to_string())?
        .find(|s| matches!(s, SocketAddr::V4(a) if wire::valid(*a)))
        .ok_or_else(|| "Expected IPv4 directory HOST:PORT".to_owned())
}

impl Advertiser {
    #[cfg(test)]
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
        if name.is_empty() || name.len() > wire::NAME_LEN || !name.bytes().all(|c| (32..=126).contains(&c)) {
            return Err(format!("Name must be 1-{} printable ASCII characters", wire::NAME_LEN));
        }
        let mut label = [b' '; wire::NAME_LEN];
        label[..name.len()].copy_from_slice(name.as_bytes());
        label.make_ascii_uppercase();
        let region = wire::REGIONS
            .iter()
            .position(|r| r.eq_ignore_ascii_case(region))
            .ok_or("Invalid region")? as u8;
        let (master_host, master) = match master {
            Some(host) => (Some(host.to_owned()), Some(resolve_master(host)?)),
            None => (None, None),
        };
        Ok(Self {
            name: label,
            region,
            master_host,
            master,
            secret: secret.filter(|s| !s.is_empty()),
            last_sent: None,
            last_challenge: None,
            last_resolved: None,
        })
    }

    /// Re-resolve `--master` hostname if directory challenges go silent for >45s
    /// (or every 5 minutes) so remote servers follow master DNS IP changes automatically.
    fn maybe_refresh_master(&mut self, now: u32) {
        let Some(host) = self.master_host.as_deref() else {
            return;
        };
        // Skip DNS work if master_host is already a literal IPv4:port.
        if host.parse::<SocketAddr>().is_ok() {
            return;
        }
        let silent_too_long = self
            .last_sent
            .is_some()
            && self
                .last_challenge
                .map_or(true, |t| now.wrapping_sub(t) >= 45_000);
        let periodic = self
            .last_resolved
            .map_or(true, |t| now.wrapping_sub(t) >= 300_000);
        let throttled = self
            .last_resolved
            .is_some_and(|t| now.wrapping_sub(t) < 30_000);
        if (silent_too_long || periodic) && !throttled {
            self.last_resolved = Some(now);
            if let Ok(resolved) = resolve_master(host) {
                if self.master != Some(resolved) {
                    println!("Directory master {host} resolved to {resolved}");
                    self.master = Some(resolved);
                }
            }
        }
    }
}

impl Arena {
    pub(super) fn server_info(&self, ad: &Advertiser, playing: bool, jip: bool) -> Info {
        let players = self.occupied_count() as u8;
        Info {
            name: ad.name,
            region: ad.region,
            map: self.rules.map,
            players,
            capacity: self.max_players as u8,
            mode: self.rules.mode,
            variant: self.rules.variant,
            playing,
            open: self.has_open_seat(playing, jip, players as usize),
            minimum: self.required_version,
            simulation: self.manifest.simulation,
            locked: self.password.is_some(),
        }
    }
    pub(super) fn has_open_seat(&self, playing: bool, jip: bool, occupied: usize) -> bool {
        ((!self.loading && !playing) || jip) && occupied < self.max_players
    }
    pub(super) fn heartbeat(&mut self, now: u32, playing: bool, jip: bool) {
        if let Some(ad) = self.advertiser.as_mut() {
            if ad.last_sent.is_some_and(|t| now.wrapping_sub(t) < 15_000) {
                return;
            }
            ad.maybe_refresh_master(now);
        }
        let Some(ad) = self.advertiser.as_ref() else {
            return;
        };
        let Some(master) = ad.master else { return };
        let mut buf = [0; MAX_PACKET];
        let bytes = wire::encode(&mut buf, 0, Register(self.server_info(ad, playing, jip)));
        let _ = self.socket.send_to(bytes, master);
        if let Some(ad) = self.advertiser.as_mut() {
            ad.last_sent = Some(now);
        }
    }
    pub(super) fn discovery_reply(&mut self, now: u32, from: SocketAddr, bytes: &[u8], playing: bool, jip: bool) {
        let Some(ad) = self.advertiser.as_ref() else {
            return;
        };
        let Some((id, packet)) = wire::decode(bytes) else {
            return;
        };
        let (reply_id, reply, got_challenge) = match packet {
            Challenge if Some(from) == ad.master => {
                let ack_id = match ad.secret.as_deref() {
                    Some(sec) => wire::sign_challenge(id, sec),
                    None => id,
                };
                (ack_id, Ack, true)
            }
            Ping => (id, Pong(self.server_info(ad, playing, jip)), false),
            _ => return,
        };
        if got_challenge {
            if let Some(ad_mut) = self.advertiser.as_mut() {
                ad_mut.last_challenge = Some(now);
            }
        }
        let mut buf = [0; MAX_PACKET];
        let _ = self.socket.send_to(wire::encode(&mut buf, reply_id, reply), from);
    }
}
