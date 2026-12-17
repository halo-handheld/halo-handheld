//! Zero-allocation UDP relay protocol shared between `halo-relay` (dedicated server)
//! and `halo-psp` (`sceNetApctl` + `sceNetInet` infrastructure Wi-Fi client).
//!
//! Frame layout (all integers little-endian):
//!   [0..4]  MAGIC = b"HLRY"
//!   [4]     VERSION = 1
//!   [5]     opcode
//!   [6..]   opcode-specific payload (<= 1,214 bytes total, safely below 1,500 B MTU)

use crate::transport::RECEIVE_CAP;

pub const MAGIC: [u8; 4] = *b"HLRY";
pub const VERSION: u8 = 1;
pub const DEFAULT_PORT: u16 = 27400;
pub const MAX_ROOMS: usize = 16;
pub const MAX_PEERS: usize = 8;
pub const DATA_HEADER_LEN: usize = 14;
pub const MAX_FRAME: usize = DATA_HEADER_LEN + RECEIVE_CAP;

pub const OP_HOST_ROOM: u8 = 0x01;
pub const OP_LIST_ROOMS: u8 = 0x02;
pub const OP_JOIN_ROOM: u8 = 0x03;
pub const OP_LEAVE: u8 = 0x04;
pub const OP_CLIENT_DATA: u8 = 0x05;

pub const OP_ROOM_OK: u8 = 0x81;
pub const OP_ROOM_LIST: u8 = 0x82;
pub const OP_SERVER_DATA: u8 = 0x85;
pub const OP_ERROR: u8 = 0x8F;

pub const ERR_NOT_FOUND: u8 = 1;
pub const ERR_ROOM_FULL: u8 = 2;
pub const ERR_BAD_REQUEST: u8 = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RoomEntry {
    pub code: [u8; 8],
    pub host_id: u32,
    pub host_name: [u8; 16],
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PeerEntry {
    pub client_id: u32,
    pub name: [u8; 16],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientMsg<'a> {
    HostRoom {
        client_id: u32,
        code: [u8; 8],
        name: [u8; 16],
    },
    ListRooms {
        client_id: u32,
    },
    JoinRoom {
        client_id: u32,
        code: [u8; 8],
        name: [u8; 16],
    },
    Leave {
        client_id: u32,
    },
    Data {
        src_id: u32,
        dst_id: u32,
        payload: &'a [u8],
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerMsg<'a> {
    RoomOk {
        client_id: u32,
        code: [u8; 8],
        peer_count: usize,
        peers: [PeerEntry; MAX_PEERS],
    },
    RoomList {
        count: usize,
        rooms: [RoomEntry; MAX_ROOMS],
    },
    Data {
        src_id: u32,
        dst_id: u32,
        payload: &'a [u8],
    },
    Error {
        code: u8,
    },
}

fn write_header(buf: &mut [u8], opcode: u8) -> bool {
    if buf.len() < 6 {
        return false;
    }
    buf[0..4].copy_from_slice(&MAGIC);
    buf[4] = VERSION;
    buf[5] = opcode;
    true
}

fn check_header(bytes: &[u8]) -> Option<u8> {
    if bytes.len() < 6 || bytes[0..4] != MAGIC || bytes[4] != VERSION {
        return None;
    }
    Some(bytes[5])
}

pub fn encode_client<'a>(msg: &ClientMsg<'_>, buf: &'a mut [u8]) -> Option<&'a [u8]> {
    match *msg {
        ClientMsg::HostRoom { client_id, code, name } => {
            if buf.len() < 34 || !write_header(buf, OP_HOST_ROOM) {
                return None;
            }
            buf[6..10].copy_from_slice(&client_id.to_le_bytes());
            buf[10..18].copy_from_slice(&code);
            buf[18..34].copy_from_slice(&name);
            Some(&buf[..34])
        }
        ClientMsg::ListRooms { client_id } => {
            if buf.len() < 10 || !write_header(buf, OP_LIST_ROOMS) {
                return None;
            }
            buf[6..10].copy_from_slice(&client_id.to_le_bytes());
            Some(&buf[..10])
        }
        ClientMsg::JoinRoom { client_id, code, name } => {
            if buf.len() < 34 || !write_header(buf, OP_JOIN_ROOM) {
                return None;
            }
            buf[6..10].copy_from_slice(&client_id.to_le_bytes());
            buf[10..18].copy_from_slice(&code);
            buf[18..34].copy_from_slice(&name);
            Some(&buf[..34])
        }
        ClientMsg::Leave { client_id } => {
            if buf.len() < 10 || !write_header(buf, OP_LEAVE) {
                return None;
            }
            buf[6..10].copy_from_slice(&client_id.to_le_bytes());
            Some(&buf[..10])
        }
        ClientMsg::Data { src_id, dst_id, payload } => {
            if payload.is_empty() || payload.len() > RECEIVE_CAP {
                return None;
            }
            let total = DATA_HEADER_LEN + payload.len();
            if buf.len() < total || !write_header(buf, OP_CLIENT_DATA) {
                return None;
            }
            buf[6..10].copy_from_slice(&src_id.to_le_bytes());
            buf[10..14].copy_from_slice(&dst_id.to_le_bytes());
            buf[14..total].copy_from_slice(payload);
            Some(&buf[..total])
        }
    }
}

pub fn decode_client(bytes: &[u8]) -> Option<ClientMsg<'_>> {
    match check_header(bytes)? {
        OP_HOST_ROOM if bytes.len() == 34 => {
            let client_id = u32::from_le_bytes(bytes[6..10].try_into().ok()?);
            let code = bytes[10..18].try_into().ok()?;
            let name = bytes[18..34].try_into().ok()?;
            Some(ClientMsg::HostRoom { client_id, code, name })
        }
        OP_LIST_ROOMS if bytes.len() == 10 => {
            let client_id = u32::from_le_bytes(bytes[6..10].try_into().ok()?);
            Some(ClientMsg::ListRooms { client_id })
        }
        OP_JOIN_ROOM if bytes.len() == 34 => {
            let client_id = u32::from_le_bytes(bytes[6..10].try_into().ok()?);
            let code = bytes[10..18].try_into().ok()?;
            let name = bytes[18..34].try_into().ok()?;
            Some(ClientMsg::JoinRoom { client_id, code, name })
        }
        OP_LEAVE if bytes.len() == 10 => {
            let client_id = u32::from_le_bytes(bytes[6..10].try_into().ok()?);
            Some(ClientMsg::Leave { client_id })
        }
        OP_CLIENT_DATA if bytes.len() > DATA_HEADER_LEN && bytes.len() <= MAX_FRAME => {
            let src_id = u32::from_le_bytes(bytes[6..10].try_into().ok()?);
            let dst_id = u32::from_le_bytes(bytes[10..14].try_into().ok()?);
            Some(ClientMsg::Data {
                src_id,
                dst_id,
                payload: &bytes[DATA_HEADER_LEN..],
            })
        }
        _ => None,
    }
}

pub fn encode_server<'a>(msg: &ServerMsg<'_>, buf: &'a mut [u8]) -> Option<&'a [u8]> {
    match *msg {
        ServerMsg::RoomOk { client_id, code, peer_count, peers } => {
            let count = peer_count.min(MAX_PEERS);
            let total = 19 + count * 20;
            if buf.len() < total || !write_header(buf, OP_ROOM_OK) {
                return None;
            }
            buf[6..10].copy_from_slice(&client_id.to_le_bytes());
            buf[10..18].copy_from_slice(&code);
            buf[18] = count as u8;
            for i in 0..count {
                let off = 19 + i * 20;
                buf[off..off + 4].copy_from_slice(&peers[i].client_id.to_le_bytes());
                buf[off + 4..off + 20].copy_from_slice(&peers[i].name);
            }
            Some(&buf[..total])
        }
        ServerMsg::RoomList { count, rooms } => {
            let n = count.min(MAX_ROOMS);
            let total = 7 + n * 28;
            if buf.len() < total || !write_header(buf, OP_ROOM_LIST) {
                return None;
            }
            buf[6] = n as u8;
            for i in 0..n {
                let off = 7 + i * 28;
                buf[off..off + 8].copy_from_slice(&rooms[i].code);
                buf[off + 8..off + 12].copy_from_slice(&rooms[i].host_id.to_le_bytes());
                buf[off + 12..off + 28].copy_from_slice(&rooms[i].host_name);
            }
            Some(&buf[..total])
        }
        ServerMsg::Data { src_id, dst_id, payload } => {
            if payload.is_empty() || payload.len() > RECEIVE_CAP {
                return None;
            }
            let total = DATA_HEADER_LEN + payload.len();
            if buf.len() < total || !write_header(buf, OP_SERVER_DATA) {
                return None;
            }
            buf[6..10].copy_from_slice(&src_id.to_le_bytes());
            buf[10..14].copy_from_slice(&dst_id.to_le_bytes());
            buf[14..total].copy_from_slice(payload);
            Some(&buf[..total])
        }
        ServerMsg::Error { code } => {
            if buf.len() < 7 || !write_header(buf, OP_ERROR) {
                return None;
            }
            buf[6] = code;
            Some(&buf[..7])
        }
    }
}

pub fn decode_server(bytes: &[u8]) -> Option<ServerMsg<'_>> {
    match check_header(bytes)? {
        OP_ROOM_OK if bytes.len() >= 19 => {
            let client_id = u32::from_le_bytes(bytes[6..10].try_into().ok()?);
            let code = bytes[10..18].try_into().ok()?;
            let count = bytes[18] as usize;
            if count > MAX_PEERS || bytes.len() != 19 + count * 20 {
                return None;
            }
            let mut peers = [PeerEntry::default(); MAX_PEERS];
            for i in 0..count {
                let off = 19 + i * 20;
                peers[i] = PeerEntry {
                    client_id: u32::from_le_bytes(bytes[off..off + 4].try_into().ok()?),
                    name: bytes[off + 4..off + 20].try_into().ok()?,
                };
            }
            Some(ServerMsg::RoomOk { client_id, code, peer_count: count, peers })
        }
        OP_ROOM_LIST if bytes.len() >= 7 => {
            let count = bytes[6] as usize;
            if count > MAX_ROOMS || bytes.len() != 7 + count * 28 {
                return None;
            }
            let mut rooms = [RoomEntry::default(); MAX_ROOMS];
            for i in 0..count {
                let off = 7 + i * 28;
                rooms[i] = RoomEntry {
                    code: bytes[off..off + 8].try_into().ok()?,
                    host_id: u32::from_le_bytes(bytes[off + 8..off + 12].try_into().ok()?),
                    host_name: bytes[off + 12..off + 28].try_into().ok()?,
                };
            }
            Some(ServerMsg::RoomList { count, rooms })
        }
        OP_SERVER_DATA if bytes.len() > DATA_HEADER_LEN && bytes.len() <= MAX_FRAME => {
            let src_id = u32::from_le_bytes(bytes[6..10].try_into().ok()?);
            let dst_id = u32::from_le_bytes(bytes[10..14].try_into().ok()?);
            Some(ServerMsg::Data {
                src_id,
                dst_id,
                payload: &bytes[DATA_HEADER_LEN..],
            })
        }
        OP_ERROR if bytes.len() == 7 => Some(ServerMsg::Error { code: bytes[6] }),
        _ => None,
    }
}

/// Parsed `ms0:/PSP/GAME/HALO/relay.txt` settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayConfig {
    pub ip: [u8; 4],
    pub port: u16,
    /// Optional explicit PSP Wi-Fi profile index (`1..=10`), or `0` for auto-select.
    pub ap_index: i32,
    /// Optional Wi-Fi SSID filter (ASCII, null-padded) from line 2 when not numeric.
    pub ap_ssid: [u8; 32],
    pub ap_ssid_len: usize,
}

/// Parse `relay.txt`:
///   Line 1: `a.b.c.d` or `a.b.c.d:port` (comments starting with `#` and blank lines ignored)
///   Line 2 (optional): Wi-Fi profile slot (`1`..`10`) or exact saved SSID name
pub fn parse_relay_config(bytes: &[u8]) -> Option<RelayConfig> {
    let text = core::str::from_utf8(bytes).ok()?;
    let mut lines = text
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'));
    let first = lines.next()?;
    let (ip_str, port) = match first.split_once(':') {
        Some((h, p)) => (h.trim(), p.trim().parse::<u16>().ok()?),
        None => (first, DEFAULT_PORT),
    };
    if port == 0 {
        return None;
    }
    let ip = parse_ipv4(ip_str)?;
    let mut ap_index = 0i32;
    let mut ap_ssid = [0u8; 32];
    let mut ap_ssid_len = 0usize;
    if let Some(second) = lines.next() {
        if let Ok(idx) = second.parse::<i32>() {
            if (1..=10).contains(&idx) {
                ap_index = idx;
            }
        } else {
            let raw = second.as_bytes();
            ap_ssid_len = raw.len().min(32);
            ap_ssid[..ap_ssid_len].copy_from_slice(&raw[..ap_ssid_len]);
        }
    }
    Some(RelayConfig { ip, port, ap_index, ap_ssid, ap_ssid_len })
}

pub fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = s.split('.');
    for slot in &mut out {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 3 {
            return None;
        }
        *slot = p.parse::<u8>().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_client_and_server_roundtrip() {
        let mut buf = [0u8; MAX_FRAME];
        let host = ClientMsg::HostRoom {
            client_id: 0x1122_3344,
            code: *b"HPABCDEF",
            name: *b"PSP-3000\0\0\0\0\0\0\0\0",
        };
        let enc = encode_client(&host, &mut buf).unwrap();
        assert_eq!(decode_client(enc), Some(host));

        let data = ClientMsg::Data { src_id: 7, dst_id: 9, payload: &[1, 2, 3, 4, 5] };
        let enc = encode_client(&data, &mut buf).unwrap();
        assert_eq!(decode_client(enc), Some(data));

        let mut peers = [PeerEntry::default(); MAX_PEERS];
        peers[0] = PeerEntry { client_id: 7, name: *b"Host\0\0\0\0\0\0\0\0\0\0\0\0" };
        peers[1] = PeerEntry { client_id: 9, name: *b"Guest\0\0\0\0\0\0\0\0\0\0\0" };
        let ok = ServerMsg::RoomOk {
            client_id: 7,
            code: *b"HPABCDEF",
            peer_count: 2,
            peers,
        };
        let enc = encode_server(&ok, &mut buf).unwrap();
        assert_eq!(decode_server(enc), Some(ok));

        let mut rooms = [RoomEntry::default(); MAX_ROOMS];
        rooms[0] = RoomEntry {
            code: *b"HPABCDEF",
            host_id: 7,
            host_name: *b"Host\0\0\0\0\0\0\0\0\0\0\0\0",
        };
        let list = ServerMsg::RoomList { count: 1, rooms };
        let enc = encode_server(&list, &mut buf).unwrap();
        assert_eq!(decode_server(enc), Some(list));
    }

    #[test]
    fn relay_rejects_bad_magic_and_truncation() {
        assert_eq!(decode_client(b"BAD!"), None);
        assert_eq!(decode_server(b"HLRY\x01\x81short"), None);
        let mut buf = [0u8; MAX_FRAME];
        assert_eq!(encode_client(&ClientMsg::Data { src_id: 1, dst_id: 2, payload: &[] }, &mut buf), None);
    }

    #[test]
    fn relay_config_parses_ip_port_and_wifi_profile() {
        let cfg = parse_relay_config(b"# Halo server\n192.0.2.10:27400\nMyHomeWiFi\n").unwrap();
        assert_eq!(cfg.ip, [192, 0, 2, 10]);
        assert_eq!(cfg.port, 27400);
        assert_eq!(cfg.ap_index, 0);
        assert_eq!(&cfg.ap_ssid[..cfg.ap_ssid_len], b"MyHomeWiFi");

        let cfg2 = parse_relay_config(b"198.51.100.3\n2\n").unwrap();
        assert_eq!(cfg2.ip, [198, 51, 100, 3]);
        assert_eq!(cfg2.port, DEFAULT_PORT);
        assert_eq!(cfg2.ap_index, 2);

        assert_eq!(parse_relay_config(b"not-an-ip\n"), None);
    }
}
