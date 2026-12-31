//! Portable server browser state. One sweep per six seconds, one retry.
//! Only a fresh direct reply makes a listing selectable.
use crate::directory::{self as wire, Info, Message::*, ReleaseNotice, LIMIT, MAX_PACKET};
use core::net::{Ipv4Addr, SocketAddrV4 as Addr};

const ROWS: usize = LIMIT + 8;
const TIMEOUT: u32 = 3000;
const INTERVAL: u32 = 6000;
const ROW_RETRY_MS: u32 = 700;
const MAX_ROW_PROBES: u8 = 2;
const MISS_EXPIRE: u32 = 2 * INTERVAL + TIMEOUT;
const BROADCAST: Addr = Addr::new(Ipv4Addr::BROADCAST, crate::relay::DEFAULT_PORT);

#[derive(Copy, Clone, Debug)]
pub struct Row {
    pub address: Addr,
    pub info: Info,
    pub ping: Option<u16>,
    seen: u32,
    listed: u32,
    probed: Option<u32>,
    probe_count: u8,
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
    /// Latest & minimum release versions reported by `halo-directory` (persisted into Lobby).
    pub release_notice: Option<ReleaseNotice>,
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
        release_notice: None,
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
                probe_count: 0,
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
            || now.wrapping_sub(start) >= TIMEOUT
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
            VersionReply(notice) if Some(from) == self.master => {
                self.release_notice = Some(notice);
            }
            Pong(info)
                if self.lan
                    || self.saved == Some(from)
                    || self.favorites.contains(&Some(from))
                    || self.rows().any(|r| r.address == from) =>
            {
                // A delayed first probe must not reopen a room that the retry
                // reported full. Recover the previous send time from the RTT.
                if let Some(row) = self.rows().find(|r| r.address == from) {
                    if let Some(rtt) = row.ping {
                        let previous = row.seen.wrapping_sub(rtt as u32);
                        if previous.wrapping_sub(start) <= TIMEOUT
                            && sent.wrapping_sub(start) <= previous.wrapping_sub(start)
                        {
                            return false;
                        }
                    }
                }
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
            for row in self.rows.iter_mut().flatten() {
                row.probe_count = 0;
            }
        }
        let start = self.started.unwrap();
        let age = now.wrapping_sub(start);
        self.searching = age < TIMEOUT;
        for slot in &mut self.rows {
            if let Some(row) = slot {
                // Retain the row for a second sweep, but stop accepting joins
                // when this sweep closes without a direct response.
                let since_reply = now.wrapping_sub(row.seen);
                if since_reply >= MISS_EXPIRE || (!self.searching && since_reply > age) {
                    row.ping = None;
                }
                if since_reply >= MISS_EXPIRE && now.wrapping_sub(row.listed) >= MISS_EXPIRE {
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
            if let Some(master) = self.master {
                if !self.directory_answered {
                    send(master, wire::encode(&mut buf, id, Query));
                }
                // Immediate VersionQuery at t=0 triggers halo-directory's GitHub check;
                // the +800ms retry picks up any freshly-cut GitHub Release reply cleanly.
                send(master, wire::encode(&mut buf, id, VersionQuery));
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
        // Stagger the unicast burst over several frames on handheld Wi-Fi, giving
        // every row (including rows discovered after the 800ms Query retry) two
        // independent probe attempts per sweep.
        let mut count = 0;
        for row in self.rows.iter_mut().flatten() {
            if row.ping.is_some() && now.wrapping_sub(row.seen) <= age {
                continue;
            }
            if row.probe_count >= MAX_ROW_PROBES {
                continue;
            }
            if row.probe_count > 0
                && row
                    .probed
                    .is_some_and(|t| now.wrapping_sub(t) < ROW_RETRY_MS)
            {
                continue;
            }
            send(row.address, ping);
            row.probed = Some(now);
            row.probe_count = row.probe_count.saturating_add(1);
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
            name: *b"FOOTHILLS           ",
            region: 1,
            map: Map::BattleCreek,
            players: 0,
            capacity: 2,
            mode: pack_format::campaign::MpMode::SlayerFfa,
            variant: pack_format::campaign::MpVariant::Classic,
            playing: false,
            open: true,
            minimum: GAME_VERSION,
            simulation: SIMULATION_REVISION,
            locked: false,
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
            // Distinct probes, each with a 32 ms RTT across the clock wrap.
            let now = (id as u32).wrapping_add(32);
            assert!(s.receive(now, server, wire::encode(&mut buf, id, Pong(entry))));
            id += 1;
            assert_eq!(s.rows().next().unwrap().joinable(), join);
            assert_eq!(s.rows().next().unwrap().ping, Some(32));
        }
        s.tick(6000, |_, _| {});
        assert!(!s.receive(6001, server, wire::encode(&mut buf, id, Pong(info))));
        // Keep the row visible while disabling selection after a missed sweep.
        s.tick(9100, |_, _| panic!());
        assert_eq!(s.rows().count(), 1);
        assert!(!s.rows().next().unwrap().joinable());
        assert!(s.directory_offline());
        // Two missed sweeps evict the unresponsive row cleanly.
        s.tick(12000, |_, _| {});
        s.tick(15100, |_, _| panic!());
        assert_eq!(s.rows().count(), 0);
        assert!(s.directory_offline());
    }

    #[test]
    fn old_ping_cannot_reopen_full_room_and_fresh_ping_restores_it() {
        let server = "127.0.0.1:27400".parse().unwrap();
        let mut scan = Scan::NEW;
        scan.lan = false;
        scan.saved = Some(server);
        let open = Info {
            name: *b"FOOTHILLS           ", region: 1, map: Map::BattleCreek,
            players: 1, capacity: 2, mode: pack_format::campaign::MpMode::SlayerFfa, variant: pack_format::campaign::MpVariant::Classic, playing: false, open: true,
            minimum: GAME_VERSION, simulation: SIMULATION_REVISION, locked: false,
        };
        let mut buf = [0; MAX_PACKET];
        let base = u32::MAX - 300;
        let mut first = 0;
        let mut retry = 0;
        scan.tick(base, |_, b| first = wire::decode(b).unwrap().0);
        scan.tick(499, |_, b| retry = wire::decode(b).unwrap().0);
        let full = Info { players: 2, ..open };
        assert!(scan.receive(530, server, wire::encode(&mut buf, retry, Pong(full))));
        for id in [first, retry] {
            assert!(!scan.receive(550, server, wire::encode(&mut buf, id, Pong(open))));
        }
        let row = scan.rows().next().unwrap();
        assert!(!row.joinable());
        assert_eq!(row.ping, Some(31));
        scan.tick(5700, |_, b| first = wire::decode(b).unwrap().0);
        assert!(scan.receive(5710, server, wire::encode(&mut buf, first, Pong(open))));
        assert!(scan.rows().next().unwrap().joinable());
        scan.tick(11700, |_, _| {});
        scan.tick(12500, |_, b| retry = wire::decode(b).unwrap().0);
        scan.tick(14700, |_, _| {});
        assert!(!scan.receive(14701, server, wire::encode(&mut buf, retry, Pong(open))));
        assert!(!scan.rows().next().unwrap().joinable());
        scan.tick(17700, |_, b| retry = wire::decode(b).unwrap().0);
        assert!(scan.receive(17730, server, wire::encode(&mut buf, retry, Pong(open))));
        assert!(scan.rows().next().unwrap().joinable());
    }

    #[test]
    fn late_directory_list_still_gets_two_ping_attempts() {
        let master = "127.0.0.1:27450".parse().unwrap();
        let server = "127.0.0.1:27400".parse().unwrap();
        let mut s = Scan::NEW;
        s.master = Some(master);
        s.lan = false;
        let mut buf = [0; MAX_PACKET];
        let info = Info {
            name: *b"US EAST SLAYER      ",
            region: 1,
            map: Map::BattleCreek,
            players: 1,
            capacity: 6,
            mode: pack_format::campaign::MpMode::SlayerFfa,
            variant: pack_format::campaign::MpVariant::Classic,
            playing: false,
            open: true,
            minimum: GAME_VERSION,
            simulation: SIMULATION_REVISION,
            locked: false,
        };
        let mut query_id = 0;
        s.tick(1000, |a, b| {
            assert_eq!(a, master);
            query_id = wire::decode(b).unwrap().0;
        });
        // First Query dropped; retry Query fires at +800ms.
        s.tick(1800, |a, b| {
            assert_eq!(a, master);
            query_id = wire::decode(b).unwrap().0;
        });
        // Directory List arrives at +900ms (past the 800ms mark).
        let reply = wire::encode_list(&mut buf, query_id, [(server, info)].into_iter());
        assert!(s.receive(1900, master, reply));
        // Initial Ping fires immediately at 1900ms.
        let mut pings = 0usize;
        let mut last_ping_id = 0u64;
        s.tick(1900, |a, b| {
            assert_eq!(a, server);
            pings += 1;
            last_ping_id = wire::decode(b).unwrap().0;
        });
        assert_eq!(pings, 1);
        // No spam before ROW_RETRY_MS.
        s.tick(2200, |_, _| panic!("premature retry"));
        // Retry Ping fires after ROW_RETRY_MS (1900 + 700 = 2600ms).
        s.tick(2600, |a, b| {
            assert_eq!(a, server);
            pings += 1;
            last_ping_id = wire::decode(b).unwrap().0;
        });
        assert_eq!(pings, 2);
        // No 3rd ping in the same sweep.
        s.tick(3500, |_, _| panic!("exceeded max row probes"));
        // Pong to the retry Ping succeeds and records exact RTT.
        assert!(s.receive(2720, server, wire::encode(&mut buf, last_ping_id, Pong(info))));
        let row = s.rows().next().unwrap();
        assert_eq!(row.ping, Some(120));
        assert!(row.joinable());
    }
}
