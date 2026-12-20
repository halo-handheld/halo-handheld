//! Portable server browser state. One sweep per six seconds, one retry.
//! Only a fresh direct reply makes a listing selectable.
use crate::directory::{self as wire, Info, Message::*, LIMIT, MAX_PACKET};
use core::net::{Ipv4Addr, SocketAddrV4 as Addr};

const ROWS: usize = LIMIT + 8;
const TIMEOUT: u32 = 2000;
const INTERVAL: u32 = 6000;
const BROADCAST: Addr = Addr::new(Ipv4Addr::BROADCAST, crate::relay::DEFAULT_PORT);

#[derive(Copy, Clone, Debug)]
pub struct Row {
    pub address: Addr,
    pub info: Info,
    pub ping: Option<u16>,
    seen: u32,
    listed: u32,
    probed: Option<u32>,
}

impl Row {
    pub fn joinable(&self) -> bool {
        self.ping.is_some()
            && self.info.compatible()
            && self.info.open
            && self.info.players < self.info.capacity
    }
}

pub struct Scan {
    rows: [Option<Row>; ROWS],
    started: Option<u32>,
    attempt: u8,
    directory_answered: bool,
    pub master: Option<Addr>,
    pub saved: Option<Addr>,
    pub lan: bool,
    pub favorites: [Option<Addr>; 6],
    pub searching: bool,
}

impl Scan {
    pub const NEW: Self = Self {
        rows: [None; ROWS],
        started: None,
        attempt: 0,
        directory_answered: false,
        master: None,
        saved: None,
        lan: true,
        favorites: [None; 6],
        searching: true,
    };
    pub fn reset(&mut self) {
        self.rows.fill(None);
        self.started = None;
        self.searching = true;
    }
    pub fn rows(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().flatten()
    }
    pub fn directory_offline(&self) -> bool {
        self.master.is_some() && !self.searching && !self.directory_answered
    }
    fn upsert(&mut self, addr: Addr, info: Info, now: u32, ms: Option<u16>) {
        if let Some(r) = self.rows.iter_mut().flatten().find(|r| r.address == addr) {
            if let Some(ms) = ms {
                r.seen = now;
                r.ping = Some(ms);
                r.info = info;
            } else {
                r.listed = now;
                if r.ping.is_none() {
                    r.info = info;
                }
            }
        } else if let Some(slot) = self.rows.iter_mut().find(|r| r.is_none()) {
            *slot = Some(Row {
                address: addr,
                info,
                ping: ms,
                seen: now,
                listed: now,
                probed: None,
            });
        }
    }
    /// The upper half identifies the current sweep. The lower half is the
    /// send timestamp echoed by a server, so late replies never fake low RTT.
    pub fn receive(&mut self, now: u32, from: Addr, bytes: &[u8]) -> bool {
        let Some(start) = self.started else {
            return false;
        };
        let Some((id, packet)) = wire::decode(bytes) else {
            return false;
        };
        let sent = id as u32;
        if !wire::valid(from)
            || (id >> 32) as u32 != start
            || now.wrapping_sub(sent) > TIMEOUT
            || sent.wrapping_sub(start) > TIMEOUT
        {
            return false;
        }
        match packet {
            List(bytes) if Some(from) == self.master && !self.directory_answered => {
                self.directory_answered = true;
                for (addr, info) in wire::entries(bytes) {
                    self.upsert(addr, info, now, None);
                }
            }
            Pong(info)
                if self.lan
                    || self.saved == Some(from)
                    || self.favorites.contains(&Some(from))
                    || self.rows().any(|r| r.address == from) =>
            {
                self.upsert(from, info, now, Some(now.wrapping_sub(sent) as u16));
            }
            _ => return false,
        }
        true
    }
    pub fn tick(&mut self, now: u32, mut send: impl FnMut(Addr, &[u8])) {
        if self.started.is_none_or(|t| now.wrapping_sub(t) >= INTERVAL) {
            self.started = Some(now);
            self.attempt = 0;
            self.directory_answered = false;
        }
        let start = self.started.unwrap();
        let age = now.wrapping_sub(start);
        self.searching = age < TIMEOUT;
        for slot in &mut self.rows {
            if let Some(row) = slot {
                if now.wrapping_sub(row.seen) >= INTERVAL + TIMEOUT {
                    row.ping = None;
                }
                if row.ping.is_none() && now.wrapping_sub(row.listed) >= INTERVAL + TIMEOUT {
                    *slot = None;
                }
            }
        }
        if !self.searching {
            return;
        }
        let id = ((start as u64) << 32) | now as u64;
        let mut buf = [0; MAX_PACKET];
        let retry = self.attempt == 1 && age >= 800;
        if self.attempt == 0 || retry {
            self.attempt += 1;
            if let Some(master) = self.master.filter(|_| !self.directory_answered) {
                send(master, wire::encode(&mut buf, id, Query));
            }
            let ping = wire::encode(&mut buf, id, Ping);
            if self.lan {
                send(BROADCAST, ping);
            }
            for addr in self
                .saved
                .into_iter()
                .chain(self.favorites.iter().flatten().copied())
            {
                if !self.rows().any(|r| r.address == addr) {
                    send(addr, ping);
                }
            }
        }
        let ping = wire::encode(&mut buf, id, Ping);
        // Stagger the unicast burst over several frames on handheld Wi-Fi.
        let mut count = 0;
        for row in self.rows.iter_mut().flatten() {
            if row.ping.is_some() && now.wrapping_sub(row.seen) <= age {
                continue;
            }
            if row.probed.is_some_and(|t| {
                now.wrapping_sub(t) <= age && (t.wrapping_sub(start) >= 800 || age < 800)
            }) {
                continue;
            }
            send(row.address, ping);
            row.probed = Some(now);
            count += 1;
            if count >= 4 {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lobby::*;
    #[test]
    fn directory_lan_and_saved_routes_work_without_a_master() {
        let mut scan = Scan::NEW;
        let saved = "192.168.1.101:28000".parse().unwrap();
        let favorite = "192.168.1.25:27400".parse().unwrap();
        scan.saved = Some(saved);
        scan.favorites[0] = Some(favorite);
        for t in [100, 900, 6100] {
            let mut targets = [BROADCAST, saved, favorite].into_iter();
            scan.tick(t, |addr, msg| {
                assert_eq!(Some(addr), targets.next());
                assert!(matches!(wire::decode(msg), Some((_, Ping))));
            });
            assert_eq!(targets.next(), None);
            scan.tick(t + 10, |_, _| panic!("repeated probe"));
        }
        assert!(!scan.directory_offline());
    }

    #[test]
    fn directory_requires_live_server_and_discards_stale_responses() {
        let master = "127.0.0.1:27450".parse().unwrap();
        let server = "127.0.0.1:27400".parse().unwrap();
        let mut s = Scan::NEW;
        s.master = Some(master);
        s.lan = false;
        let mut buf = [0; MAX_PACKET];
        let info = Info {
            name: *b"FOOTHILLS       ",
            region: 1,
            map: Map::BattleCreek,
            players: 0,
            capacity: 2,
            team: false,
            playing: false,
            open: true,
            minimum: GAME_VERSION,
            simulation: SIMULATION_REVISION,
        };
        let mut id = 0;
        let base = u32::MAX - 20;
        s.tick(base, |a, b| {
            assert_eq!(a, master);
            id = wire::decode(b).unwrap().0;
        });
        let reply = wire::encode_list(&mut buf, id, [(server, info)].into_iter());
        assert!(!s.receive(base, server, reply));
        assert!(s.receive(base, master, reply));
        assert!(!s.rows().next().unwrap().joinable());
        s.tick(base + 1, |a, b| {
            assert_eq!(a, server);
            id = wire::decode(b).unwrap().0;
        });
        for (entry, join) in [
            (info, true),
            (Info { players: 2, ..info }, false),
            (
                Info {
                    open: false,
                    ..info
                },
                false,
            ),
            (
                Info {
                    simulation: 0,
                    ..info
                },
                false,
            ),
            (
                Info {
                    minimum: GameVersion {
                        major: 9,
                        ..GAME_VERSION
                    },
                    ..info
                },
                false,
            ),
            (info, true),
        ] {
            assert!(s.receive(12, server, wire::encode(&mut buf, id, Pong(entry))));
            assert_eq!(s.rows().next().unwrap().joinable(), join);
            assert_eq!(s.rows().next().unwrap().ping, Some(32));
        }
        s.tick(6000, |_, _| {});
        assert!(!s.receive(6001, server, wire::encode(&mut buf, id, Pong(info))));
        s.tick(8100, |_, _| panic!());
        assert_eq!(s.rows().count(), 0);
        assert!(s.directory_offline());
    }
}
