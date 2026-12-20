//! HDIR v1. Independent of the room and gameplay protocols. All numbers
//! are big endian. Query and ping are padded to cap UDP reply amplification.
use crate::lobby::{GameVersion, Map, GAME_VERSION, SIMULATION_REVISION};
use core::net::{Ipv4Addr, SocketAddrV4};

pub const LIMIT: usize = 16;
const HEADER: usize = 14;
const INFO: usize = 29;
const ROW: usize = INFO + 6;
pub const MAX_PACKET: usize = HEADER + LIMIT * ROW;
pub const REGIONS: [&str; 8] = [
    "LAN", "US-EAST", "US-WEST", "US-CENT", "EU-WEST", "EU-EAST", "AP-EAST", "SA-EAST",
];

/// One build switch across every target. Runtime switches can only disable it.
pub const ENABLED: bool = match option_env!("HALO_DISCOVERY") {
    Some(v) => !matches!(v.as_bytes(), b"0" | b"off" | b"false"),
    None => true,
};

pub fn disabled(value: &str) -> bool {
    matches!(value.trim(), "0")
        || value.trim().eq_ignore_ascii_case("off")
        || value.trim().eq_ignore_ascii_case("false")
}

pub fn valid(addr: SocketAddrV4) -> bool {
    addr.port() != 0 && matches!(addr.ip().octets()[0], 1..=223)
}

/// Keyed 64-bit challenge response MAC for authenticated `halo-directory` registration.
/// Uses a two-pass SplitMix64 + FNV-style keyed sponge (no external deps, `#![no_std]` safe).
pub fn sign_challenge(token: u64, secret: &[u8]) -> u64 {
    fn mix(mut x: u64) -> u64 {
        x ^= x >> 30;
        x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 27;
        x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }
    let mut state = mix(token ^ 0x9e37_79b9_7f4a_7c15 ^ (secret.len() as u64));
    for &b in secret {
        state = mix(state ^ (b as u64).wrapping_mul(0x0100_0000_01b3));
    }
    state = mix(state ^ token.rotate_left(29));
    for &b in secret.iter().rev() {
        state = mix(state ^ (b as u64).wrapping_mul(0x517c_c1b7_2722_0a95));
    }
    mix(state ^ 0xd6e8_feb8_6659_fd93)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Info {
    pub name: [u8; 16],
    pub region: u8,
    pub map: Map,
    pub players: u8,
    pub capacity: u8,
    pub team: bool,
    pub playing: bool,
    pub open: bool,
    pub minimum: GameVersion,
    pub simulation: u32,
}

impl Info {
    pub fn compatible(&self) -> bool {
        GAME_VERSION >= self.minimum && self.simulation == SIMULATION_REVISION
    }
    pub fn title(&self) -> &str {
        core::str::from_utf8(&self.name).unwrap_or("").trim_end()
    }
    fn write(&self, out: &mut [u8]) {
        out[..16].copy_from_slice(&self.name);
        out[16..21].copy_from_slice(&[
            self.region,
            self.map as u8,
            self.players,
            self.capacity,
            self.team as u8 | (self.playing as u8) << 1 | (self.open as u8) << 2,
        ]);
        out[21..25].copy_from_slice(&self.minimum.to_wire());
        out[25..29].copy_from_slice(&self.simulation.to_be_bytes());
    }
    fn read(b: &[u8]) -> Option<Self> {
        if b.len() != INFO
            || !b[..16].iter().all(|c| (32..=126).contains(c))
            || b[..16].iter().all(|&c| c == 32)
            || b[16] as usize >= REGIONS.len()
            || !(2..=6).contains(&b[19])
            || b[18] > b[19]
            || b[20] > 7
        {
            return None;
        }
        Some(Self {
            name: b[..16].try_into().ok()?,
            region: b[16],
            map: Map::from_id(b[17])?,
            players: b[18],
            capacity: b[19],
            team: b[20] & 1 != 0,
            playing: b[20] & 2 != 0,
            open: b[20] & 4 != 0,
            minimum: GameVersion::from_wire(b[21..25].try_into().ok()?)?,
            simulation: u32::from_be_bytes(b[25..29].try_into().ok()?),
        })
    }
}

pub type Entry = (SocketAddrV4, Info);

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Message<'a> {
    Register(Info),
    Challenge,
    Ack,
    Query,
    Ping,
    Pong(Info),
    List(&'a [u8]),
}
use Message::*;

fn header(out: &mut [u8], tag: u8, id: u64) {
    out[..5].copy_from_slice(b"HDIR\x01");
    out[5] = tag;
    out[6..HEADER].copy_from_slice(&id.to_be_bytes());
}

pub fn encode<'a>(out: &'a mut [u8; MAX_PACKET], id: u64, message: Message<'_>) -> &'a [u8] {
    let (tag, n) = match message {
        Register(info) | Pong(info) => {
            info.write(&mut out[HEADER..]);
            (if matches!(message, Register(_)) { 1 } else { 7 }, INFO)
        }
        Challenge => (2, 0),
        Ack => (3, 0),
        Query => {
            out[HEADER..].fill(0);
            (4, MAX_PACKET - HEADER)
        }
        Ping => {
            out[HEADER..HEADER + INFO].fill(0);
            (6, INFO)
        }
        List(bytes) => {
            let len = bytes.len().min(MAX_PACKET - HEADER);
            out[HEADER..HEADER + len].copy_from_slice(&bytes[..len]);
            (5, len)
        }
    };
    header(out, tag, id);
    &out[..HEADER + n]
}

pub fn encode_list(
    out: &mut [u8; MAX_PACKET],
    id: u64,
    rows: impl Iterator<Item = Entry>,
) -> &[u8] {
    header(out, 5, id);
    let mut used = HEADER;
    for (addr, info) in rows.take(LIMIT) {
        out[used..used + 4].copy_from_slice(&addr.ip().octets());
        out[used + 4..used + 6].copy_from_slice(&addr.port().to_be_bytes());
        info.write(&mut out[used + 6..]);
        used += ROW;
    }
    &out[..used]
}

pub fn entries(b: &[u8]) -> impl Iterator<Item = Entry> + '_ {
    b.chunks_exact(ROW).take(LIMIT).filter_map(|row| {
        let addr = SocketAddrV4::new(
            Ipv4Addr::new(row[0], row[1], row[2], row[3]),
            u16::from_be_bytes([row[4], row[5]]),
        );
        valid(addr).then_some((addr, Info::read(&row[6..])?))
    })
}

pub fn decode(bytes: &[u8]) -> Option<(u64, Message<'_>)> {
    if bytes.len() > MAX_PACKET || bytes.get(..5)? != b"HDIR\x01" {
        return None;
    }
    let b = bytes.get(HEADER..)?;
    let id = u64::from_be_bytes(bytes[6..HEADER].try_into().ok()?);
    Some((
        id,
        match bytes[5] {
            1 => Register(Info::read(b)?),
            2 if b.is_empty() => Challenge,
            3 if b.is_empty() => Ack,
            4 if bytes.len() == MAX_PACKET => Query,
            5 if b.len() % ROW == 0 && entries(b).count() == b.len() / ROW => List(b),
            6 if b.len() == INFO => Ping,
            7 => Pong(Info::read(b)?),
            _ => return None,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protocol_is_bounded_and_rejects_bad_data() {
        let info = Info {
            name: *b"HOME SERVER     ",
            region: 0,
            map: Map::BloodGulch,
            players: 2,
            capacity: 6,
            team: true,
            playing: true,
            open: true,
            minimum: GAME_VERSION,
            simulation: SIMULATION_REVISION,
        };
        let addr = "127.0.0.1:27400".parse().unwrap();
        let mut buf = [0; MAX_PACKET];
        for msg in [Register(info), Challenge, Ack, Query, Ping, Pong(info)] {
            let wire = encode(&mut buf, 123, msg);
            assert_eq!(decode(wire), Some((123, msg)));
            for n in 0..wire.len() {
                assert!(decode(&wire[..n]).is_none());
            }
        }
        let full = encode_list(&mut buf, 44, core::iter::repeat((addr, info)));
        assert_eq!(full.len(), MAX_PACKET);
        let Some((44, List(bytes))) = decode(full) else {
            panic!()
        };
        assert!(entries(bytes).eq(core::iter::repeat((addr, info)).take(LIMIT)));
        for i in [
            0,
            4,
            5,
            HEADER,
            HEADER + 6,
            HEADER + 22,
            HEADER + 23,
            HEADER + 24,
            HEADER + 25,
            HEADER + 26,
            HEADER + 27,
        ] {
            let mut corrupt = buf;
            corrupt[i] = 255;
            assert!(decode(&corrupt).is_none());
        }
        assert!(decode(&buf[..MAX_PACKET - 1]).is_none());
        assert!(disabled(" OFF\n") && disabled("0") && !disabled("1"));
    }
}
