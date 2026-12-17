//! Dedicated UDP relay & room directory server for Halo Handheld online multiplayer.
//!
//! Replaces PRO Online (`atpro.prx`) so real PSP hardware runs in full 64 MB mode
//! using native `sceNetApctl` + `sceNetInet` UDP sockets, interoperable across
//! Real PSP, PPSSPP, LAN, hotspot, and the internet.

use halo_net::relay::{
    decode_client, encode_server, ClientMsg, PeerEntry, RoomEntry, ServerMsg, ERR_NOT_FOUND,
    ERR_ROOM_FULL, MAX_FRAME, MAX_PEERS, MAX_ROOMS,
};
use std::collections::HashMap;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

const CLIENT_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Clone)]
struct ClientSlot {
    client_id: u32,
    addr: SocketAddr,
    name: [u8; 16],
    last_seen: Instant,
}

struct RoomState {
    code: [u8; 8],
    host_id: u32,
    clients: Vec<ClientSlot>,
}

pub struct RelayServer {
    socket: UdpSocket,
    rooms: HashMap<[u8; 8], RoomState>,
    client_room: HashMap<u32, [u8; 8]>,
    verbose: bool,
    tx_buf: [u8; MAX_FRAME],
    rx_buf: [u8; MAX_FRAME],
}

fn label_str(raw: &[u8]) -> String {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).trim().to_string()
}

impl RelayServer {
    pub fn bind(addr: &str, verbose: bool) -> io::Result<Self> {
        let socket = UdpSocket::bind(addr)?;
        socket.set_read_timeout(Some(Duration::from_millis(20)))?;
        Ok(Self {
            socket,
            rooms: HashMap::new(),
            client_room: HashMap::new(),
            verbose,
            tx_buf: [0u8; MAX_FRAME],
            rx_buf: [0u8; MAX_FRAME],
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// Process one incoming UDP datagram (if available before read timeout) and expire stale clients.
    pub fn step(&mut self) -> io::Result<bool> {
        let mut handled = false;
        match self.socket.recv_from(&mut self.rx_buf) {
            Ok((n, src)) => {
                let mut copy = [0u8; MAX_FRAME];
                copy[..n].copy_from_slice(&self.rx_buf[..n]);
                self.handle_packet(&copy[..n], src, Instant::now());
                handled = true;
            }
            Err(e)
                if e.kind() == io::ErrorKind::WouldBlock
                    || e.kind() == io::ErrorKind::TimedOut => {}
            Err(e) => return Err(e),
        }
        self.expire_stale(Instant::now());
        Ok(handled)
    }

    pub fn run_forever(&mut self) -> io::Result<()> {
        loop {
            let _ = self.step()?;
        }
    }

    fn send_msg(&mut self, dst: SocketAddr, msg: &ServerMsg<'_>) {
        if let Some(frame) = encode_server(msg, &mut self.tx_buf) {
            let _ = self.socket.send_to(frame, dst);
        }
    }

    fn build_room_ok(&self, room: &RoomState, target_id: u32) -> ServerMsg<'static> {
        let mut peers = [PeerEntry::default(); MAX_PEERS];
        let mut count = 0usize;
        for c in &room.clients {
            if count >= MAX_PEERS {
                break;
            }
            peers[count] = PeerEntry {
                client_id: c.client_id,
                name: c.name,
            };
            count += 1;
        }
        ServerMsg::RoomOk {
            client_id: target_id,
            code: room.code,
            peer_count: count,
            peers,
        }
    }

    fn broadcast_room_ok(&mut self, code: [u8; 8]) {
        let targets: Vec<(SocketAddr, ServerMsg<'static>)> = match self.rooms.get(&code) {
            Some(room) => room
                .clients
                .iter()
                .map(|c| (c.addr, self.build_room_ok(room, c.client_id)))
                .collect(),
            None => return,
        };
        for (addr, msg) in targets {
            self.send_msg(addr, &msg);
        }
    }

    fn remove_client(&mut self, client_id: u32, reason: &str) {
        let Some(code) = self.client_room.remove(&client_id) else {
            return;
        };
        let mut notify = false;
        if let Some(room) = self.rooms.get_mut(&code) {
            let old_len = room.clients.len();
            room.clients.retain(|c| c.client_id != client_id);
            if room.clients.len() != old_len && self.verbose {
                println!(
                    "[relay] - {reason} id=0x{client_id:08x} room={}",
                    label_str(&code)
                );
            }
            if room.clients.is_empty() || room.host_id == client_id {
                let evicted: Vec<u32> = room.clients.iter().map(|c| c.client_id).collect();
                for id in evicted {
                    self.client_room.remove(&id);
                }
                self.rooms.remove(&code);
                if self.verbose {
                    println!("[relay]   closed room {}", label_str(&code));
                }
            } else {
                notify = true;
            }
        }
        if notify {
            self.broadcast_room_ok(code);
        }
    }

    fn expire_stale(&mut self, now: Instant) {
        let mut expired = Vec::new();
        for room in self.rooms.values() {
            for c in &room.clients {
                if now.duration_since(c.last_seen) >= CLIENT_TIMEOUT {
                    expired.push(c.client_id);
                }
            }
        }
        for id in expired {
            self.remove_client(id, "EXPIRE");
        }
    }

    fn handle_packet(&mut self, bytes: &[u8], src: SocketAddr, now: Instant) {
        let Some(msg) = decode_client(bytes) else {
            return;
        };
        match msg {
            ClientMsg::HostRoom { client_id, code, name } => {
                if client_id == 0 {
                    return;
                }
                if let Some(&old_code) = self.client_room.get(&client_id) {
                    if old_code != code {
                        self.remove_client(client_id, "SWITCH");
                    }
                }
                let is_new = !self.rooms.contains_key(&code);
                if is_new && self.rooms.len() >= MAX_ROOMS {
                    self.send_msg(src, &ServerMsg::Error { code: ERR_ROOM_FULL });
                    return;
                }
                let room = self.rooms.entry(code).or_insert_with(|| RoomState {
                    code,
                    host_id: client_id,
                    clients: Vec::new(),
                });
                if let Some(slot) = room.clients.iter_mut().find(|c| c.client_id == client_id) {
                    slot.addr = src;
                    slot.name = name;
                    slot.last_seen = now;
                } else {
                    if room.clients.len() >= MAX_PEERS {
                        self.send_msg(src, &ServerMsg::Error { code: ERR_ROOM_FULL });
                        return;
                    }
                    room.clients.push(ClientSlot {
                        client_id,
                        addr: src,
                        name,
                        last_seen: now,
                    });
                }
                self.client_room.insert(client_id, code);
                if is_new && self.verbose {
                    println!(
                        "[relay] + HOST room={} by '{}' (id=0x{client_id:08x}, addr={src})",
                        label_str(&code),
                        label_str(&name),
                    );
                }
                let reply = self.build_room_ok(self.rooms.get(&code).unwrap(), client_id);
                self.send_msg(src, &reply);
            }
            ClientMsg::ListRooms { client_id: _ } => {
                let mut sorted: Vec<&RoomState> = self.rooms.values().collect();
                sorted.sort_by_key(|r| r.code);
                let mut list = [RoomEntry::default(); MAX_ROOMS];
                let mut count = 0usize;
                for room in sorted {
                    if count >= MAX_ROOMS {
                        break;
                    }
                    let host_name = room
                        .clients
                        .iter()
                        .find(|c| c.client_id == room.host_id)
                        .map(|c| c.name)
                        .unwrap_or([0; 16]);
                    list[count] = RoomEntry {
                        code: room.code,
                        host_id: room.host_id,
                        host_name,
                    };
                    count += 1;
                }
                self.send_msg(src, &ServerMsg::RoomList { count, rooms: list });
            }
            ClientMsg::JoinRoom { client_id, code, name } => {
                if client_id == 0 {
                    return;
                }
                if let Some(&old_code) = self.client_room.get(&client_id) {
                    if old_code != code {
                        self.remove_client(client_id, "SWITCH");
                    }
                }
                let Some(room) = self.rooms.get_mut(&code) else {
                    self.send_msg(src, &ServerMsg::Error { code: ERR_NOT_FOUND });
                    return;
                };
                let mut joined_new = false;
                if let Some(slot) = room.clients.iter_mut().find(|c| c.client_id == client_id) {
                    slot.addr = src;
                    slot.name = name;
                    slot.last_seen = now;
                } else {
                    if room.clients.len() >= MAX_PEERS {
                        self.send_msg(src, &ServerMsg::Error { code: ERR_ROOM_FULL });
                        return;
                    }
                    room.clients.push(ClientSlot {
                        client_id,
                        addr: src,
                        name,
                        last_seen: now,
                    });
                    joined_new = true;
                }
                self.client_room.insert(client_id, code);
                if joined_new {
                    if self.verbose {
                        println!(
                            "[relay] + JOIN room={} by '{}' (id=0x{client_id:08x}, addr={src})",
                            label_str(&code),
                            label_str(&name),
                        );
                    }
                    self.broadcast_room_ok(code);
                } else {
                    let reply = self.build_room_ok(self.rooms.get(&code).unwrap(), client_id);
                    self.send_msg(src, &reply);
                }
            }
            ClientMsg::Leave { client_id } => {
                self.remove_client(client_id, "LEAVE");
            }
            ClientMsg::Data { src_id, dst_id, payload } => {
                let Some(&code) = self.client_room.get(&src_id) else {
                    return;
                };
                let dst_addr = if let Some(room) = self.rooms.get_mut(&code) {
                    if let Some(sender) = room.clients.iter_mut().find(|c| c.client_id == src_id) {
                        // Verify source IP matches registered endpoint (prevents cross-host spoofing while
                        // tolerating ephemeral NAT/router UDP port rebinds).
                        if sender.addr.ip() != src.ip() {
                            return;
                        }
                        sender.addr = src;
                        sender.last_seen = now;
                    } else {
                        return;
                    }
                    room.clients
                        .iter()
                        .find(|c| c.client_id == dst_id)
                        .map(|c| c.addr)
                } else {
                    None
                };
                if let Some(dst_addr) = dst_addr {
                    self.send_msg(
                        dst_addr,
                        &ServerMsg::Data {
                            src_id,
                            dst_id,
                            payload,
                        },
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halo_net::relay::{decode_server, encode_client};
    use std::thread;

    #[test]
    fn relay_host_list_join_forward_and_leave() {
        let mut srv = RelayServer::bind("127.0.0.1:0", false).unwrap();
        let addr = srv.local_addr().unwrap();
        let handle = thread::spawn(move || {
            for _ in 0..80 {
                let _ = srv.step();
            }
        });

        let host = UdpSocket::bind("127.0.0.1:0").unwrap();
        host.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        host.connect(addr).unwrap();

        let guest = UdpSocket::bind("127.0.0.1:0").unwrap();
        guest.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        guest.connect(addr).unwrap();

        let mut tx = [0u8; MAX_FRAME];
        let mut rx = [0u8; MAX_FRAME];

        // 1. Host creates room
        let f = encode_client(
            &ClientMsg::HostRoom {
                client_id: 101,
                code: *b"HP001234",
                name: *b"PSP-Host\0\0\0\0\0\0\0\0",
            },
            &mut tx,
        )
        .unwrap();
        host.send(f).unwrap();
        let n = host.recv(&mut rx).unwrap();
        match decode_server(&rx[..n]).unwrap() {
            ServerMsg::RoomOk { client_id, code, peer_count, .. } => {
                assert_eq!(client_id, 101);
                assert_eq!(code, *b"HP001234");
                assert_eq!(peer_count, 1);
            }
            other => panic!("expected RoomOk, got {other:?}"),
        }

        // 2. Guest lists rooms
        let f = encode_client(&ClientMsg::ListRooms { client_id: 202 }, &mut tx).unwrap();
        guest.send(f).unwrap();
        let n = guest.recv(&mut rx).unwrap();
        match decode_server(&rx[..n]).unwrap() {
            ServerMsg::RoomList { count, rooms } => {
                assert_eq!(count, 1);
                assert_eq!(rooms[0].code, *b"HP001234");
                assert_eq!(rooms[0].host_id, 101);
            }
            other => panic!("expected RoomList, got {other:?}"),
        }

        // 3. Guest joins room -> both peers receive updated RoomOk with 2 peers
        let f = encode_client(
            &ClientMsg::JoinRoom {
                client_id: 202,
                code: *b"HP001234",
                name: *b"MacPPSSPP\0\0\0\0\0\0\0",
            },
            &mut tx,
        )
        .unwrap();
        guest.send(f).unwrap();
        for sock in [&guest, &host] {
            let n = sock.recv(&mut rx).unwrap();
            match decode_server(&rx[..n]).unwrap() {
                ServerMsg::RoomOk { peer_count, .. } => assert_eq!(peer_count, 2),
                other => panic!("expected 2-peer RoomOk, got {other:?}"),
            }
        }

        // 4. Guest sends gameplay datagram to Host -> Host receives it verbatim
        let payload = b"HALO_SLAYER_TICK_42";
        let f = encode_client(
            &ClientMsg::Data { src_id: 202, dst_id: 101, payload },
            &mut tx,
        )
        .unwrap();
        guest.send(f).unwrap();
        let n = host.recv(&mut rx).unwrap();
        match decode_server(&rx[..n]).unwrap() {
            ServerMsg::Data { src_id, dst_id, payload: got } => {
                assert_eq!((src_id, dst_id, got), (202, 101, payload.as_slice()));
            }
            other => panic!("expected Data, got {other:?}"),
        }

        // 5. Host leaves -> room closes and guest gets NOT_FOUND on next Join
        let f = encode_client(&ClientMsg::Leave { client_id: 101 }, &mut tx).unwrap();
        host.send(f).unwrap();
        let f = encode_client(
            &ClientMsg::JoinRoom {
                client_id: 202,
                code: *b"HP001234",
                name: *b"MacPPSSPP\0\0\0\0\0\0\0",
            },
            &mut tx,
        )
        .unwrap();
        guest.send(f).unwrap();
        let n = guest.recv(&mut rx).unwrap();
        assert_eq!(decode_server(&rx[..n]), Some(ServerMsg::Error { code: ERR_NOT_FOUND }));

        let _ = handle.join();
    }
}
