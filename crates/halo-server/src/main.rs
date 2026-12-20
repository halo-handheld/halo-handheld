//! Single persistent LAN arena. The relay envelope is used for discovery and
//! framing only. Clients can never send packets to one another.
#[cfg(test)]
mod match_check;
mod round;
use halo_net::{
    lobby::{
        protocol::{self, Admission},
        *,
    },
    play,
    relay::*,
};
use halo_sim::{multiplayer::Duel, World};
use pack_format::{
    campaign::{mission_by_id, PlayerProfile},
    slayer,
};
use round::{Round, Step};
use std::{
    io,
    net::{SocketAddr, UdpSocket},
    path::PathBuf,
    time::{Duration, Instant},
};
const ID: u32 = 0x53525652;
const ROOM: [u8; 8] = *b"SLAYER01";

struct Client {
    id: u32,
    addr: SocketAddr,
    admission: Admission<u32>,
    lobby: Lobby,
    last: u32,
    joined: bool,
}
fn send(socket: &UdpSocket, to: SocketAddr, msg: ServerMsg<'_>) {
    let mut buf = [0; MAX_FRAME];
    if let Some(bytes) = encode_server(&msg, &mut buf) {
        let _ = socket.send_to(bytes, to);
    }
}
impl Client {
    fn data(&self, socket: &UdpSocket, bytes: &[u8]) {
        send(
            socket,
            self.addr,
            ServerMsg::Data {
                src_id: ID,
                dst_id: self.id,
                payload: bytes,
            },
        );
    }
    fn reply(&self, socket: &UdpSocket, pkt: protocol::Packet) {
        let mut buf = [0; protocol::MAX_PACKET];
        if let Ok(bytes) = pkt.encode(&mut buf) {
            self.data(socket, bytes)
        }
    }
}

struct Arena {
    socket: UdpSocket,
    clients: [Option<Client>; 2],
    last_discovery: Option<(SocketAddr, u32)>,
    manifest: Manifest,
    rules: Rules,
    seed: u32,
    loading: bool,
}
impl Arena {
    fn disconnect(&mut self, i: usize) {
        if self.clients[i].take().is_some() {
            println!("Left seat {}. Arena remains online.", i + 1);
            self.reset();
        }
    }
    fn reset(&mut self) {
        self.loading = false;
        for c in self.clients.iter_mut().flatten() {
            c.lobby.cancel_load(c.lobby.revision());
            for seat in [Seat::Host, Seat::Guest] {
                let _ = c.lobby.set_ready(seat, c.lobby.revision(), false);
            }
        }
    }
    fn join(&mut self, id: u32, addr: SocketAddr, now: u32) {
        let existing = self
            .clients
            .iter()
            .position(|c| c.as_ref().is_some_and(|c| c.id == id && c.addr == addr));
        if existing.is_none() {
            if id == ID
                || id == 0
                || self
                    .clients
                    .iter()
                    .flatten()
                    .any(|c| c.id == id || c.addr == addr)
            {
                return send(
                    &self.socket,
                    addr,
                    ServerMsg::Error {
                        code: ERR_BAD_REQUEST,
                    },
                );
            }
            let Some(i) = self.clients.iter().position(Option::is_none) else {
                return send(
                    &self.socket,
                    addr,
                    ServerMsg::Error {
                        code: ERR_ROOM_FULL,
                    },
                );
            };
            self.seed = self.seed.wrapping_add(1).max(1);
            let mut lobby = Lobby::new();
            lobby.apply_rules(Seat::Host, self.rules).unwrap();
            self.clients[i] = Some(Client {
                id,
                addr,
                lobby,
                admission: Admission::new(self.manifest, self.seed),
                last: now,
                joined: false,
            });
            println!("Reserved seat {}", i + 1);
        }
        let mut peers = [PeerEntry::default(); MAX_PEERS];
        peers[0] = PeerEntry {
            client_id: ID,
            name: *b"DEDICATED       ",
        };
        send(
            &self.socket,
            addr,
            ServerMsg::RoomOk {
                client_id: id,
                code: ROOM,
                peer_count: 1,
                peers,
            },
        );
    }
    fn receive(&mut self, now: u32, mut game: Option<&mut Round<'_>>) -> io::Result<()> {
        let mut buf = [0; MAX_FRAME + 1];
        for _ in 0..96 {
            let (n, addr) = match self.socket.recv_from(&mut buf) {
                Ok(pair) => pair,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => continue,
                Err(e) => return Err(e),
            };
            if n > MAX_FRAME {
                continue;
            }
            let Some(msg) = decode_client(&buf[..n]) else {
                continue;
            };
            match msg {
                ClientMsg::ListRooms { .. } => {
                    let mut rooms = [RoomEntry::default(); MAX_ROOMS];
                    let mut label = [0; 16];
                    let name: &[u8] = match self.rules.map {
                        Map::BattleCreek => b"BATTLE CREEK",
                        Map::BloodGulch => b"BLOOD GULCH",
                        Map::HangEmHigh => b"HANG EM HIGH",
                    };
                    label[..name.len()].copy_from_slice(name);
                    rooms[0] = RoomEntry {
                        code: ROOM,
                        host_id: ID,
                        host_name: label,
                    };
                    let count = usize::from(self.clients.iter().any(Option::is_none));
                    // Trace discovery before admission, without logging each refresh.
                    if self.last_discovery.map_or(true, |(prev, t)| {
                        now.wrapping_sub(t) >= if prev == addr { 30_000 } else { 500 }
                    }) {
                        println!("Room list request from {addr}, rooms={count}");
                        self.last_discovery = Some((addr, now));
                    }
                    send(&self.socket, addr, ServerMsg::RoomList { count, rooms });
                }
                ClientMsg::JoinRoom {
                    client_id, code, ..
                } if code == ROOM => self.join(client_id, addr, now),
                ClientMsg::Data {
                    src_id,
                    dst_id: ID,
                    payload,
                } => {
                    let Some((i, c)) = self.clients.iter_mut().enumerate().find_map(|(i, s)| {
                        s.as_mut()
                            .filter(|c| c.id == src_id && c.addr == addr)
                            .map(|c| (i, c))
                    }) else {
                        continue;
                    };
                    if play::Packet::is_game(payload) {
                        if let Some(g) = game.as_deref_mut() {
                            if c.lobby
                                .load_status()
                                .is_some_and(|s| s.confirmed && s.ticket == g.tickets[i])
                            {
                                if let Some(reply) = g.receive(i, payload) {
                                    let mut buf = [0; play::MAX_BYTES];
                                    if let Some(data) = reply.encode(g.tickets[i], &mut buf) {
                                        c.data(&self.socket, data);
                                    }
                                }
                            }
                        }
                    } else if let Ok(reply) =
                        c.admission.receive(&mut c.lobby, src_id, now, payload)
                    {
                        if c.lobby.has_guest() {
                            c.last = now;
                            c.joined = true
                        }
                        if let Some(pkt) = reply {
                            c.reply(&self.socket, pkt)
                        }
                    }
                }
                ClientMsg::Leave { client_id } => {
                    if let Some(i) = self.clients.iter().position(|c| {
                        c.as_ref()
                            .is_some_and(|c| c.id == client_id && c.addr == addr)
                    }) {
                        self.disconnect(i)
                    }
                }
                _ => send(
                    &self.socket,
                    addr,
                    ServerMsg::Error {
                        code: ERR_BAD_REQUEST,
                    },
                ),
            }
        }
        Ok(())
    }

    fn poll(&mut self, now: u32) -> Option<[LoadTicket; 2]> {
        for i in 0..2 {
            let other = self.clients[1 - i]
                .as_ref()
                .filter(|c| c.lobby.has_guest())
                .map(|c| (c.lobby.profile(Seat::Guest), c.lobby.is_ready(Seat::Guest)));
            let Some(c) = &mut self.clients[i] else {
                continue;
            };
            if !self.loading && c.lobby.has_guest() {
                let (profile, ready) = other.unwrap_or((self.manifest.profile, false));
                let changed =
                    c.lobby.profile(Seat::Host) != profile || c.lobby.is_ready(Seat::Host) != ready;
                c.lobby.set_profile(Seat::Host, profile);
                let _ = c.lobby.set_ready(Seat::Host, c.lobby.revision(), ready);
                if changed {
                    if let Ok(pkt) = c.admission.snapshot(&c.lobby) {
                        c.reply(&self.socket, pkt);
                    }
                }
            }
            if let Ok(Some((_, pkt))) = c.admission.poll(&mut c.lobby, now) {
                c.reply(&self.socket, pkt)
            }
            if (c.joined && !c.lobby.has_guest()) || (!c.joined && now.wrapping_sub(c.last) > 6000)
            {
                self.disconnect(i);
            }
        }
        let [Some(a), Some(b)] = &mut self.clients else {
            return None;
        };
        if !self.loading
            && a.lobby.can_start(Seat::Host).is_ok()
            && b.lobby.can_start(Seat::Host).is_ok()
        {
            if a.admission.begin_load(&mut a.lobby, now).is_err()
                || b.admission.begin_load(&mut b.lobby, now).is_err()
            {
                self.reset();
                return None;
            }
            println!("Loading {:?}", self.rules.map);
            self.loading = true;
        }
        if !self.loading {
            return None;
        }
        match (a.lobby.load_status(), b.lobby.load_status()) {
            (Some(x), Some(y)) if x.confirmed && y.confirmed => Some([x.ticket, y.ticket]),
            // Neither replica should enter its short gameplay timeout while
            // the other Memory Stick is still inside the 30-second loader.
            (Some(x), Some(y)) if x.peer_loaded && y.peer_loaded => {
                for c in [a, b] {
                    if let Some(t) = c.lobby.take_load() {
                        let content = LoadedMap {
                            map: self.rules.map,
                            digest: self.manifest.maps[self.rules.map],
                        };
                        c.lobby.finish_load(t, Ok(content), now);
                    }
                }
                None
            }
            (Some(_), Some(_)) => None,
            _ => {
                self.reset();
                None
            }
        }
    }
}

fn run() -> Result<(), String> {
    let mut bind = "127.0.0.1:27400".to_owned();
    let mut packs = PathBuf::from("target/ppsspp-pair/host/PSP/GAME/HALO/packs");
    let mut rules = Rules::DUEL;
    let mut args = std::env::args().skip(1);
    while let Some(k) = args.next() {
        let v = args
            .next()
            .ok_or("Expected --bind IP:PORT, --packs DIR, --map NAME or --limit 15|25|50")?;
        match k.as_str() {
            "--bind" => bind = v,
            "--packs" => packs = v.into(),
            "--map" => {
                rules.map = Map::ALL
                    .into_iter()
                    .find(|m| mission_by_id(*m as u8).code == v)
                    .ok_or("Unknown map")?
            }
            "--limit" => rules.score_limit = v.parse().map_err(|_| "Invalid score")?,
            _ => return Err(format!("Unknown option {k}")),
        }
    }
    if !rules.valid() {
        return Err("Score limit must be 15, 25 or 50".into());
    }
    serve(bind, packs, rules)
}

fn serve(bind: String, packs: PathBuf, rules: Rules) -> Result<(), String> {
    let dir = packs.join(mission_by_id(rules.map as u8).code);
    let read = |name: &str| {
        std::fs::read(dir.join(name)).map_err(|e| format!("{} {e}", dir.join(name).display()))
    };
    let (bsp, shared, props) = (
        read("bsp0.hpak")?,
        read("shared.hpak")?,
        read("props.hpak")?,
    );
    let mut check =
        slayer::MapCheck::new(rules.map as u8, &bsp, &shared, &props).ok_or("Invalid map")?;
    let digest = loop {
        if let Some(d) = check.step() {
            break d;
        }
    };
    let manifest = Manifest {
        simulation: SIMULATION_REVISION,
        capabilities: Capabilities::DUEL,
        maps: Maps::from_fn(|m| if m == rules.map { digest } else { 0 }),
        profile: PlayerProfile::from_bytes(b"OPEN SLOT", 0),
    };
    let mut world = World::new([0.; 3], 0.);
    Duel::from_map(&mut world, rules, Seat::Host, &bsp, &props)
        .map_err(|e| format!("Invalid pack {e:?}"))?;
    let socket = UdpSocket::bind(&bind).map_err(|e| format!("Bind {bind} {e}"))?;
    socket.set_nonblocking(true).map_err(|e| e.to_string())?;
    let mut arena = Arena {
        socket,
        clients: [None, None],
        last_discovery: None,
        manifest,
        rules,
        loading: false,
        seed: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos(),
    };
    println!(
        "Listening {bind} {:?} first to {} digest={digest:08x}",
        rules.map, rules.score_limit
    );
    let origin = Instant::now();
    let mut next = origin;
    let interval = Duration::from_secs_f64(1. / 30.);
    let mut game = None;
    #[cfg(test)]
    let mut first = true;
    #[cfg(test)]
    let crossing = std::env::var_os("HALO_PAIR_CROSSING").is_some();
    loop {
        let now = origin.elapsed().as_millis() as u32;
        arena
            .receive(now, game.as_mut())
            .map_err(|e| e.to_string())?;
        let Some(tickets) = arena.poll(now) else {
            if game.take().is_some() {
                println!("Match stopped. Lobby open.")
            }
            next = Instant::now() + interval;
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        if game.is_none() {
            let mut duel = Duel::from_map(&mut world, rules, Seat::Host, &bsp, &props)
                .map_err(|e| format!("{e:?}"))?;
            duel.set_armor_colors([0, 1].map(|i| {
                arena.clients[i]
                    .as_ref()
                    .unwrap()
                    .lobby
                    .profile(Seat::Guest)
                    .ffa_color
            }));
            let nonce = now.wrapping_add(arena.seed);
            #[cfg(test)]
            let nonce = if crossing {
                match_check::CROSSING_SEED
            } else if first {
                match_check::SEED
            } else {
                nonce
            };
            game = Some(Round::new(duel, tickets, nonce));
            #[cfg(test)]
            if crossing {
                game.as_mut().unwrap().crossing = true;
            } else if first {
                game.as_mut().unwrap().pads = Some(match_check::Pads::new(&bsp, &props));
                first = false;
            }
            println!("Countdown");
        }
        let g = game.as_mut().unwrap();
        match g.step() {
            Step::Send(packets) => {
                for (i, pkt) in packets.into_iter().enumerate() {
                    let mut buf = [0; play::MAX_BYTES];
                    if let Some(bytes) = pkt.encode(tickets[i], &mut buf) {
                        arena.clients[i]
                            .as_ref()
                            .unwrap()
                            .data(&arena.socket, bytes)
                    }
                }
                if matches!(packets[0].body, play::Body::Snapshot { .. })
                    && packets[0].tick % 30 == 0
                {
                    if let play::Body::Snapshot { players, .. } = packets[1].body {
                        println!(
                            "Playing tick={} fired={},{} inputs={:?}",
                            packets[0].tick,
                            players[0].shots.fired,
                            players[1].shots.fired,
                            g.inputs_applied()
                        );
                    }
                }
            }
            Step::Complete => {
                let results = g.results.unwrap();
                for i in 0..2 {
                    arena.clients[i]
                        .as_mut()
                        .unwrap()
                        .lobby
                        .finish_round(tickets[i], results[i])
                }
                println!(
                    "Final score {:?} deaths={:?} tick={}",
                    results[1].kills, results[1].deaths, results[1].tick
                );
                arena.loading = false;
                game = None;
            }
            Step::Abort => {
                println!("Round cancelled");
                arena.reset();
                game = None
            }
            Step::Wait => {}
        }
        next += interval;
        if next + interval * 3 < Instant::now() {
            next = Instant::now()
        }
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}
fn main() {
    let result = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn arena() -> Arena {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        Arena {
            socket,
            manifest: Manifest {
                maps: Maps::new(123, 0, 0),
                simulation: SIMULATION_REVISION,
                capabilities: Capabilities::DUEL,
                profile: PlayerProfile::DEFAULT,
            },
            rules: Rules::DUEL,
            seed: 1,
            loading: false,
            clients: [None, None],
            last_discovery: None,
        }
    }

    #[test]
    fn duplicate_join_full_room_wrong_endpoint_and_replacement() {
        let mut game = arena();
        let clients: [UdpSocket; 3] =
            std::array::from_fn(|_| UdpSocket::bind("127.0.0.1:0").unwrap());
        let addr = |i: usize| clients[i].local_addr().unwrap();
        game.join(10, addr(0), 0);
        game.join(10, addr(0), 1);
        game.join(10, addr(2), 2);
        assert!(game.clients[1].is_none());
        game.join(11, addr(1), 3);
        game.join(12, addr(2), 4);
        let leave = |i: usize, game: &mut Arena| {
            let mut buf = [0; MAX_FRAME];
            let data = encode_client(&ClientMsg::Leave { client_id: 10 }, &mut buf).unwrap();
            clients[i]
                .send_to(data, game.socket.local_addr().unwrap())
                .unwrap();
            // A successful send does not imply the loopback datagram is
            // already readable. Ensure even the wrong sender is exercised.
            game.socket.set_nonblocking(false).unwrap();
            game.socket
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let (_, sender) = game.socket.peek_from(&mut buf).unwrap();
            assert_eq!(sender, addr(i));
            game.socket.set_nonblocking(true).unwrap();
            game.receive(5, None).unwrap();
        };
        leave(2, &mut game);
        assert_eq!(game.clients[0].as_ref().unwrap().id, 10);
        leave(0, &mut game);
        assert!(game.clients[0].is_none());
        game.join(12, addr(2), 6);
        assert_eq!(game.clients[0].as_ref().unwrap().id, 12);
        assert_eq!(game.clients[1].as_ref().unwrap().id, 11);
        game.poll(6050);
        assert!(game.clients.iter().all(Option::is_none));
    }
    fn submit(
        c: &mut Client,
        sequence: u32,
        now: u32,
        session: u32,
        message: protocol::Message,
    ) -> protocol::Packet {
        let request = protocol::Packet {
            session,
            attempt: c.id,
            sequence,
            revision: if session == 0 { 0 } else { c.lobby.revision() },
            message,
        };
        let mut buf = [0; protocol::MAX_PACKET];
        let raw = request.encode(&mut buf).unwrap();
        c.admission
            .receive(&mut c.lobby, c.id, now, raw)
            .unwrap()
            .unwrap()
    }

    fn loading_pair() -> (Arena, [u32; 2]) {
        use protocol::Message::*;
        let mut s = arena();
        let mut sessions = [0; 2];
        for i in 0..2 {
            s.join(
                11 + i as u32,
                SocketAddr::from(([127, 0, 0, 1], 31000 + i as u16)),
                0,
            );
            let c = s.clients[i].as_mut().unwrap();
            let mut manifest = s.manifest;
            manifest.profile =
                PlayerProfile::from_bytes(if i == 0 { b"ONE" } else { b"TWO" }, i as u8);
            let offer = submit(c, 1, 0, 0, Hello(manifest));
            sessions[i] = offer.session;
            submit(c, 2, 1, offer.session, Accept);
            c.joined = true;
            submit(c, 3, 2, offer.session, Ready(true));
        }
        assert!(s.poll(3).is_none());
        assert!(s.loading);
        (s, sessions)
    }

    #[test]
    fn departure_during_load_invalidates_the_survivors_ticket_and_reopens_the_seat() {
        let (mut s, _) = loading_pair();
        let old = s.clients[1].as_mut().unwrap().lobby.take_load().unwrap();
        s.disconnect(0);
        assert!(s.poll(10).is_none());
        let remaining = &mut s.clients[1].as_mut().unwrap().lobby;
        assert!(!remaining.load_pending(old, 10));
        assert!(!remaining.loading());
        assert!(!remaining.is_ready(Seat::Guest));
        assert_eq!(remaining.profile(Seat::Host), s.manifest.profile);
        s.join(71, SocketAddr::from(([127, 0, 0, 1], 31003)), 11);
        assert_eq!(s.clients[0].as_ref().unwrap().id, 71);
        assert_eq!(s.clients[1].as_ref().unwrap().id, 12);
    }

    fn confirmed_pair() -> (Arena, [LoadTicket; 2]) {
        use protocol::Message::Progress;
        let (mut s, sessions) = loading_pair();
        let get = |s: &Arena, i: usize| s.clients[i].as_ref().unwrap().lobby.load_status().unwrap();
        let ta = get(&s, 0).ticket;
        let progress = |s: &mut Arena, i: usize, seq: u32, now: u32, stage: LoadStage| {
            let t = get(s, i).ticket;
            submit(
                s.clients[i].as_mut().unwrap(),
                seq,
                now,
                sessions[i],
                Progress {
                    round: t.round,
                    digest: t.digest,
                    stage,
                },
            );
        };
        progress(&mut s, 0, 4, 100, LoadStage::Loaded);
        assert!(s.poll(6500).is_none());
        assert!(!get(&s, 0).local_loaded);
        progress(&mut s, 1, 4, 6501, LoadStage::Loaded);
        assert!(s.poll(6502).is_none());
        assert!(get(&s, 0).local_loaded && get(&s, 1).local_loaded);
        for i in 0..2 {
            progress(&mut s, i, 5, 6503, LoadStage::Confirmed);
        }
        let tickets = s.poll(6504).unwrap();
        assert_eq!(tickets[0], ta);
        assert_ne!(tickets[0].session, tickets[1].session);
        assert_eq!(
            s.clients[0]
                .as_ref()
                .unwrap()
                .lobby
                .profile(Seat::Host)
                .as_str(),
            "TWO"
        );
        (s, tickets)
    }

    #[test]
    fn postgame_departure_clears_the_old_winner_without_closing_the_arena() {
        let (mut s, tickets) = confirmed_pair();
        for (i, t) in tickets.into_iter().enumerate() {
            let mut kills = [1, 15];
            if i == 1 {
                kills.reverse();
            }
            let r = play::RoundResult::from_totals(t, 4315, kills, [kills[1], kills[0]]).unwrap();
            let room = &mut s.clients[i].as_mut().unwrap().lobby;
            room.finish_round(t, r);
            assert_eq!(room.last_result(), Some(r));
            assert!(!room.loading() && !room.is_ready(Seat::Guest));
        }
        s.loading = false;
        assert!(s.poll(6505).is_none());
        assert!(s.clients[1].as_ref().unwrap().lobby.last_result().is_some());
        s.disconnect(0);
        assert!(s.poll(6506).is_none());
        let survivor = &s.clients[1].as_ref().unwrap().lobby;
        assert_eq!(survivor.last_result(), None);
        assert_eq!(survivor.profile(Seat::Host), s.manifest.profile);
        assert!(!survivor.is_ready(Seat::Host));
    }

    #[test]
    fn slow_load_and_cancel_reset_both_clients_and_reject_stale_results() {
        let (mut s, tickets) = confirmed_pair();
        s.disconnect(0);
        let c = s.clients[1].as_mut().unwrap();
        assert!(!c.lobby.loading() && !c.lobby.is_ready(Seat::Guest));
        let result = play::RoundResult::from_totals(tickets[1], 800, [0, 15], [15, 0]).unwrap();
        c.lobby.finish_round(tickets[1], result);
        assert_eq!(c.lobby.last_result(), None);
    }
}
