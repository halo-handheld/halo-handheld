//! HDIR v2 (with HDIR v1 backward compatibility for `halo-directory`).
//! Independent of the room and gameplay protocols. All numbers are big endian.
//! Query and ping are padded to cap UDP reply amplification.
use crate::lobby::{GameVersion, Map, GAME_VERSION, SIMULATION_REVISION};
use core::net::{Ipv4Addr, SocketAddrV4};

pub const LIMIT: usize = 16;
pub const NAME_LEN: usize = 20;
const HEADER: usize = 14;
const INFO: usize = NAME_LEN + 13;
const ROW: usize = INFO + 6;
pub const MAX_PACKET: usize = HEADER + LIMIT * ROW;

/// Legacy `HDIR\x01` (`BETA 1.0.0` / `BETA 1.0.1`) wire dimensions.
pub const V1_NAME_LEN: usize = 16;
pub const V1_INFO: usize = V1_NAME_LEN + 13;
pub const V1_ROW: usize = V1_INFO + 6;
pub const V1_MAX_PACKET: usize = HEADER + LIMIT * V1_ROW;

/// Directory wire protocol version (`HDIR\x01` for `<= BETA 1.0.1`, `HDIR\x02` for `>= BETA 1.1.0`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Proto {
    V1,
    V2,
}

impl Proto {
    const fn magic(self) -> &'static [u8; 5] {
        match self {
            Self::V1 => b"HDIR\x01",
            Self::V2 => b"HDIR\x02",
        }
    }
}
pub const REGIONS: [&str; 8] = [
    "LAN", "US-EAST", "US-WEST", "US-CENT", "EU-WEST", "EU-EAST", "AP-EAST", "SA-EAST",
];
pub const DEFAULT_MASTER_HOST: &str = "master.pocketce.win";
pub const DEFAULT_MASTER_PORT: u16 = 27450;

/// Parsed directory target from `master.txt` (either a raw IPv4 address or a DNS hostname).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Endpoint<'a> {
    Addr(SocketAddrV4),
    Host { host: &'a str, port: u16 },
}

pub fn valid_hostname(host: &str) -> bool {
    let bytes = host.as_bytes();
    if bytes.is_empty() || bytes.len() > 253 {
        return false;
    }
    let mut label_len = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'.' {
            if label_len == 0 || bytes[i - 1] == b'-' {
                return false;
            }
            label_len = 0;
            continue;
        }
        let ok = b.is_ascii_alphanumeric() || b == b'-';
        if !ok || (label_len == 0 && b == b'-') {
            return false;
        }
        label_len += 1;
        if label_len > 63 {
            return false;
        }
    }
    label_len > 0 && bytes[bytes.len() - 1] != b'-'
}

/// Parses `ip:port`, `host:port`, `ip`, or `host` using `default_port` when omitted.
pub fn parse_endpoint(input: &str, default_port: u16) -> Option<Endpoint<'_>> {
    let s = input.trim();
    if s.is_empty() || s.bytes().any(|b| b <= 32 || b >= 127) {
        return None;
    }
    let (host, port) = match s.rsplit_once(':') {
        Some((h, p)) => {
            if h.contains(':') {
                return None;
            }
            let port: u16 = p.parse().ok()?;
            if port == 0 {
                return None;
            }
            (h, port)
        }
        None => {
            if default_port == 0 {
                return None;
            }
            (s, default_port)
        }
    };
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        let addr = SocketAddrV4::new(ip, port);
        return valid(addr).then_some(Endpoint::Addr(addr));
    }
    valid_hostname(host).then_some(Endpoint::Host { host, port })
}

/// Parses a `master_cache.txt` line formatted as `<host>:<port>=<ipv4>`.
pub fn parse_cache_entry(line: &str, host: &str, port: u16) -> Option<SocketAddrV4> {
    let (key, value) = line.trim().split_once('=')?;
    let (cached_host, cached_port) = key.rsplit_once(':')?;
    if !cached_host.eq_ignore_ascii_case(host) || cached_port.parse::<u16>().ok()? != port {
        return None;
    }
    let ip: Ipv4Addr = value.trim().parse().ok()?;
    let addr = SocketAddrV4::new(ip, port);
    valid(addr).then_some(addr)
}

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
    pub name: [u8; NAME_LEN],
    pub region: u8,
    pub map: Map,
    pub players: u8,
    pub capacity: u8,
    pub mode: pack_format::campaign::MpMode,
    pub playing: bool,
    pub open: bool,
    pub variant: pack_format::campaign::MpVariant,
    pub minimum: GameVersion,
    pub simulation: u32,
    /// Private lobby: the server requires a password in `Hello` (`ALPHA 2.1.0`).
    /// Wire: bit 7 of the region byte (`REGIONS.len() < 128`), so rows stay `INFO` bytes.
    pub locked: bool,
}

impl Info {
    pub fn compatible(&self) -> bool {
        GAME_VERSION >= self.minimum && self.simulation == SIMULATION_REVISION
    }
    pub fn title(&self) -> &str {
        core::str::from_utf8(&self.name).unwrap_or("").trim_end()
    }
    fn write(&self, out: &mut [u8]) {
        use pack_format::campaign::MpMode;
        let (mode_team, mode_obj, mode_hi) = match self.mode {
            MpMode::SlayerFfa => (0u8, 0u8, 0u8),
            MpMode::TeamSlayer => (1, 0, 0),
            MpMode::CaptureTheFlag => (1, 1, 0),
            MpMode::KingOfTheHill => (0, 1, 0),
            MpMode::CrazyKing => (0, 1, 1),
            MpMode::Oddball => (0, 0, 1),
            MpMode::TeamOddball => (1, 0, 1),
            MpMode::Firefight => (1, 1, 1),
        };
        out[..NAME_LEN].copy_from_slice(&self.name);
        out[NAME_LEN..NAME_LEN + 5].copy_from_slice(&[
            self.region | ((self.locked as u8) << 7),
            self.map as u8,
            self.players,
            self.capacity,
            mode_team
                | ((self.playing as u8) << 1)
                | ((self.open as u8) << 2)
                | (mode_obj << 3)
                | ((self.variant as u8) << 4)
                | (mode_hi << 7),
        ]);
        out[NAME_LEN + 5..NAME_LEN + 9].copy_from_slice(&self.minimum.to_wire());
        out[NAME_LEN + 9..INFO].copy_from_slice(&self.simulation.to_be_bytes());
    }
    fn read(b: &[u8]) -> Option<Self> {
        use pack_format::campaign::MpMode;
        let flags = *b.get(NAME_LEN + 4)?;
        let variant = pack_format::campaign::MpVariant::from_u8((flags >> 4) & 0x07)?;
        if b.len() != INFO
            || !b[..NAME_LEN].iter().all(|c| (32..=126).contains(c))
            || b[..NAME_LEN].iter().all(|&c| c == 32)
            || (b[NAME_LEN] & 0x7F) as usize >= REGIONS.len()
            || !(2..=crate::lobby::MAX_ARENA_PLAYERS as u8).contains(&b[NAME_LEN + 3])
            || b[NAME_LEN + 2] > b[NAME_LEN + 3]
        {
            return None;
        }
        let team = flags & 1 != 0;
        let objective = flags & 8 != 0;
        let hi_bit = flags & 0x80 != 0;
        let mode = match (team, objective, hi_bit) {
            (false, false, false) => MpMode::SlayerFfa,
            (true, false, false) => MpMode::TeamSlayer,
            (true, true, false) => MpMode::CaptureTheFlag,
            (false, true, false) => MpMode::KingOfTheHill,
            (false, true, true) => MpMode::CrazyKing,
            (false, false, true) => MpMode::Oddball,
            (true, false, true) => MpMode::TeamOddball,
            (true, true, true) => MpMode::Firefight,
        };
        Some(Self {
            name: b[..NAME_LEN].try_into().ok()?,
            region: b[NAME_LEN] & 0x7F,
            map: Map::from_id(b[NAME_LEN + 1])?,
            players: b[NAME_LEN + 2],
            capacity: b[NAME_LEN + 3],
            mode,
            playing: flags & 2 != 0,
            open: flags & 4 != 0,
            variant,
            minimum: GameVersion::from_wire(b[NAME_LEN + 5..NAME_LEN + 9].try_into().ok()?)?,
            simulation: u32::from_be_bytes(b[NAME_LEN + 9..INFO].try_into().ok()?),
            locked: b[NAME_LEN] & 0x80 != 0,
        })
    }

    /// Parse a legacy `HDIR\x01` (`V1_INFO = 29`-byte) server info block, right-padding
    /// the 16-char name with spaces into the 20-byte `Info::name` buffer.
    pub fn read_v1(b: &[u8]) -> Option<Self> {
        use pack_format::campaign::MpMode;
        if b.len() != V1_INFO
            || !b[..V1_NAME_LEN].iter().all(|c| (32..=126).contains(c))
            || b[..V1_NAME_LEN].iter().all(|&c| c == 32)
            || (b[V1_NAME_LEN] & 0x7F) as usize >= REGIONS.len()
            || !(2..=crate::lobby::MAX_ARENA_PLAYERS as u8).contains(&b[V1_NAME_LEN + 3])
            || b[V1_NAME_LEN + 2] > b[V1_NAME_LEN + 3]
        {
            return None;
        }
        let flags = b[V1_NAME_LEN + 4];
        let variant = pack_format::campaign::MpVariant::from_u8((flags >> 4) & 0x07)?;
        let team = flags & 1 != 0;
        let objective = flags & 8 != 0;
        let moving_hill = flags & 0x80 != 0;
        let mode = match (team, objective, moving_hill) {
            (false, false, false) => MpMode::SlayerFfa,
            (true, false, false) => MpMode::TeamSlayer,
            (true, true, false) => MpMode::CaptureTheFlag,
            (false, true, false) => MpMode::KingOfTheHill,
            (false, true, true) => MpMode::CrazyKing,
            _ => return None,
        };
        let map = Map::from_id(b[V1_NAME_LEN + 1])?;
        if !matches!(
            map,
            Map::BattleCreek
                | Map::BloodGulch
                | Map::HangEmHigh
                | Map::ChillOut
                | Map::Wizard
                | Map::Damnation
        ) {
            return None;
        }
        let mut name = [b' '; NAME_LEN];
        name[..V1_NAME_LEN].copy_from_slice(&b[..V1_NAME_LEN]);
        Some(Self {
            name,
            region: b[V1_NAME_LEN] & 0x7F,
            map,
            players: b[V1_NAME_LEN + 2],
            capacity: b[V1_NAME_LEN + 3],
            mode,
            playing: flags & 2 != 0,
            open: flags & 4 != 0,
            variant,
            minimum: GameVersion::from_wire(b[V1_NAME_LEN + 5..V1_NAME_LEN + 9].try_into().ok()?)?,
            simulation: u32::from_be_bytes(b[V1_NAME_LEN + 9..V1_INFO].try_into().ok()?),
            locked: b[V1_NAME_LEN] & 0x80 != 0,
        })
    }

    /// True if a `BETA 1.0.0 / 1.0.1` (`HDIR\x01`) client can decode this server row without
    /// rejecting the `List` packet (classic 6 maps + classic 5 modes + non-blank 16-char prefix).
    pub fn v1_representable(&self) -> bool {
        use pack_format::campaign::MpMode;
        matches!(
            self.map,
            Map::BattleCreek
                | Map::BloodGulch
                | Map::HangEmHigh
                | Map::ChillOut
                | Map::Wizard
                | Map::Damnation
        ) && matches!(
            self.mode,
            MpMode::SlayerFfa
                | MpMode::TeamSlayer
                | MpMode::CaptureTheFlag
                | MpMode::KingOfTheHill
                | MpMode::CrazyKing
        ) && self.name[..V1_NAME_LEN].iter().all(|c| (32..=126).contains(c))
            && self.name[..V1_NAME_LEN].iter().any(|&c| c != b' ')
    }

    /// Write a legacy `HDIR\x01` (`V1_INFO = 29`-byte) info block; returns `false` if this row
    /// uses a `>= BETA 1.1.0` map or mode that `1.0.x` clients would reject.
    pub fn write_v1(&self, out: &mut [u8]) -> bool {
        use pack_format::campaign::MpMode;
        if !self.v1_representable() || out.len() < V1_INFO {
            return false;
        }
        let (mode_team, mode_obj, moving_hill) = match self.mode {
            MpMode::SlayerFfa => (0u8, 0u8, 0u8),
            MpMode::TeamSlayer => (1, 0, 0),
            MpMode::CaptureTheFlag => (1, 1, 0),
            MpMode::KingOfTheHill => (0, 1, 0),
            MpMode::CrazyKing => (0, 1, 1),
            _ => return false,
        };
        out[..V1_NAME_LEN].copy_from_slice(&self.name[..V1_NAME_LEN]);
        out[V1_NAME_LEN..V1_NAME_LEN + 5].copy_from_slice(&[
            self.region | ((self.locked as u8) << 7),
            self.map as u8,
            self.players,
            self.capacity,
            mode_team
                | ((self.playing as u8) << 1)
                | ((self.open as u8) << 2)
                | (mode_obj << 3)
                | ((self.variant as u8) << 4)
                | (moving_hill << 7),
        ]);
        out[V1_NAME_LEN + 5..V1_NAME_LEN + 9].copy_from_slice(&self.minimum.to_wire());
        out[V1_NAME_LEN + 9..V1_INFO].copy_from_slice(&self.simulation.to_be_bytes());
        true
    }
}

pub type Entry = (SocketAddrV4, Info);

/// Latest & minimum release versions reported by `halo-directory` (`HDIR` Tag 9).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReleaseNotice {
    pub latest: GameVersion,
    pub minimum: GameVersion,
}

impl ReleaseNotice {
    pub const SIZE: usize = 8;

    pub const fn to_wire(self) -> [u8; Self::SIZE] {
        let a = self.latest.to_wire();
        let b = self.minimum.to_wire();
        [a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3]]
    }

    pub fn from_wire(b: &[u8]) -> Option<Self> {
        if b.len() != Self::SIZE {
            return None;
        }
        Some(Self {
            latest: GameVersion::from_wire([b[0], b[1], b[2], b[3]])?,
            minimum: GameVersion::from_wire([b[4], b[5], b[6], b[7]])?,
        })
    }

    /// True when a newer version exists than the running binary (`GAME_VERSION`).
    pub fn update_available(self) -> bool {
        self.latest > GAME_VERSION
    }

    /// True when online servers require a newer version than the running binary.
    pub fn update_required(self) -> bool {
        GAME_VERSION < self.minimum
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Message<'a> {
    Register(Info),
    Challenge,
    Ack,
    Query,
    Ping,
    Pong(Info),
    List(&'a [u8]),
    /// Client -> directory: request latest published release & minimum online version.
    VersionQuery,
    /// Directory -> client: latest GitHub release & minimum online version.
    VersionReply(ReleaseNotice),
}
use Message::*;

fn header_proto(out: &mut [u8], proto: Proto, tag: u8, id: u64) {
    out[..5].copy_from_slice(proto.magic());
    out[5] = tag;
    out[6..HEADER].copy_from_slice(&id.to_be_bytes());
}

fn header(out: &mut [u8], tag: u8, id: u64) {
    header_proto(out, Proto::V2, tag, id);
}

/// Encode a `VersionReply` using the legacy `HDIR\x01` magic so older `BETA 1.0.0/1.0.1`
/// clients still receive update notifications from an upgraded `halo-directory`.
pub fn encode_v1_version_reply<'a>(
    out: &'a mut [u8; MAX_PACKET],
    id: u64,
    notice: ReleaseNotice,
) -> &'a [u8] {
    encode_proto(out, Proto::V1, id, VersionReply(notice))
}

/// Detect a legacy `HDIR\x01` `VersionQuery` (`tag 8`, 0 payload) and return its request `id`.
pub fn decode_v1_version_query(bytes: &[u8]) -> Option<u64> {
    if bytes.len() == HEADER && &bytes[..5] == b"HDIR\x01" && bytes[5] == 8 {
        Some(u64::from_be_bytes(bytes[6..HEADER].try_into().ok()?))
    } else {
        None
    }
}

/// Encode a protocol-versioned directory message (`HDIR\x01` or `HDIR\x02`).
pub fn encode_proto<'a>(
    out: &'a mut [u8; MAX_PACKET],
    proto: Proto,
    id: u64,
    message: Message<'_>,
) -> &'a [u8] {
    if proto == Proto::V2 {
        return encode(out, id, message);
    }
    let (tag, n) = match message {
        Register(info) | Pong(info) => {
            let _ = info.write_v1(&mut out[HEADER..]);
            (if matches!(message, Register(_)) { 1 } else { 7 }, V1_INFO)
        }
        Challenge => (2, 0),
        Ack => (3, 0),
        Query => {
            out[HEADER..V1_MAX_PACKET].fill(0);
            (4, V1_MAX_PACKET - HEADER)
        }
        Ping => {
            out[HEADER..HEADER + V1_INFO].fill(0);
            (6, V1_INFO)
        }
        List(bytes) => {
            let len = bytes.len().min(V1_MAX_PACKET - HEADER);
            out[HEADER..HEADER + len].copy_from_slice(&bytes[..len]);
            (5, len)
        }
        VersionQuery => (8, 0),
        VersionReply(notice) => {
            out[HEADER..HEADER + ReleaseNotice::SIZE].copy_from_slice(&notice.to_wire());
            (9, ReleaseNotice::SIZE)
        }
    };
    header_proto(out, Proto::V1, tag, id);
    &out[..HEADER + n]
}

/// Encode a `List` reply in either `HDIR\x01` (35-byte rows, skipping rows unparseable by
/// `BETA 1.0.x` clients) or `HDIR\x02` (39-byte rows).
pub fn encode_list_proto<'a>(
    out: &'a mut [u8; MAX_PACKET],
    proto: Proto,
    id: u64,
    rows: impl Iterator<Item = Entry>,
) -> &'a [u8] {
    if proto == Proto::V2 {
        return encode_list(out, id, rows);
    }
    header_proto(out, Proto::V1, 5, id);
    let mut used = HEADER;
    let mut count = 0usize;
    for (addr, info) in rows {
        if count >= LIMIT {
            break;
        }
        if !info.write_v1(&mut out[used + 6..used + V1_ROW]) {
            continue;
        }
        out[used..used + 4].copy_from_slice(&addr.ip().octets());
        out[used + 4..used + 6].copy_from_slice(&addr.port().to_be_bytes());
        used += V1_ROW;
        count += 1;
    }
    &out[..used]
}

/// Decode entries from a legacy `HDIR\x01` `List` payload.
pub fn entries_v1(b: &[u8]) -> impl Iterator<Item = Entry> + '_ {
    b.chunks_exact(V1_ROW).take(LIMIT).filter_map(|row| {
        let addr = SocketAddrV4::new(
            Ipv4Addr::new(row[0], row[1], row[2], row[3]),
            u16::from_be_bytes([row[4], row[5]]),
        );
        valid(addr).then_some((addr, Info::read_v1(&row[6..])?))
    })
}

/// Dual-stack decoder for `halo-directory`: accepts both `HDIR\x01` (`<= BETA 1.0.1`) and
/// `HDIR\x02` (`>= BETA 1.1.0`) messages on the same UDP socket.
pub fn decode_any(bytes: &[u8]) -> Option<(Proto, u64, Message<'_>)> {
    let magic = bytes.get(..5)?;
    if magic == b"HDIR\x02" {
        let (id, msg) = decode(bytes)?;
        return Some((Proto::V2, id, msg));
    }
    if magic != b"HDIR\x01" || bytes.len() > V1_MAX_PACKET {
        return None;
    }
    let b = bytes.get(HEADER..)?;
    let id = u64::from_be_bytes(bytes[6..HEADER].try_into().ok()?);
    let msg = match bytes[5] {
        1 => Register(Info::read_v1(b)?),
        2 if b.is_empty() => Challenge,
        3 if b.is_empty() => Ack,
        4 if bytes.len() == V1_MAX_PACKET => Query,
        5 if b.len() % V1_ROW == 0 && entries_v1(b).count() == b.len() / V1_ROW => List(b),
        6 if b.len() == V1_INFO => Ping,
        7 => Pong(Info::read_v1(b)?),
        8 if b.is_empty() => VersionQuery,
        9 => VersionReply(ReleaseNotice::from_wire(b)?),
        _ => return None,
    };
    Some((Proto::V1, id, msg))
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
        VersionQuery => (8, 0),
        VersionReply(notice) => {
            out[HEADER..HEADER + ReleaseNotice::SIZE].copy_from_slice(&notice.to_wire());
            (9, ReleaseNotice::SIZE)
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
    if bytes.len() > MAX_PACKET || bytes.get(..5)? != b"HDIR\x02" {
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
            8 if b.is_empty() => VersionQuery,
            9 => VersionReply(ReleaseNotice::from_wire(b)?),
            _ => return None,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pack_format::campaign::MpVariant;
    #[test]
    fn protocol_is_bounded_and_rejects_bad_data() {
        let info = Info {
            name: *b"COVENANT FIREFIGHT  ",
            region: 0,
            map: Map::BloodGulch,
            players: 2,
            capacity: 8,
            mode: pack_format::campaign::MpMode::TeamSlayer,
            variant: MpVariant::Classic,
            playing: true,
            open: true,
            minimum: GAME_VERSION,
            simulation: SIMULATION_REVISION,
            locked: false,
        };
        let addr = "127.0.0.1:27400".parse().unwrap();
        let mut buf = [0; MAX_PACKET];
        let notice = ReleaseNotice {
            latest: GameVersion { minor: GAME_VERSION.minor.saturating_add(1), ..GAME_VERSION },
            minimum: GAME_VERSION,
        };
        for msg in [
            Register(info),
            Challenge,
            Ack,
            Query,
            Ping,
            Pong(info),
            VersionQuery,
            VersionReply(notice),
        ] {
            let wire = encode(&mut buf, 123, msg);
            assert_eq!(decode(wire), Some((123, msg)));
            for n in 0..wire.len() {
                assert!(decode(&wire[..n]).is_none());
            }
        }
        // Every MpMode (including stationary Classic King vs moving Crazy King) x MpVariant round-trips cleanly.
        for mode in pack_format::campaign::MpMode::ALL {
            for variant in MpVariant::ALL {
                let m_info = Info { mode, variant, ..info };
                let wire = encode(&mut buf, 777, Register(m_info));
                assert_eq!(decode(wire), Some((777, Register(m_info))));
            }
        }
        // Private lobbies: the lock flag round-trips and never disturbs the region.
        for region in 0..REGIONS.len() as u8 {
            for locked in [false, true] {
                let l = Info { region, locked, ..info };
                let wire = encode(&mut buf, 5, Register(l));
                assert_eq!(wire.len(), HEADER + INFO);
                assert_eq!(decode(wire), Some((5, Register(l))));
            }
        }
        assert!(!info.locked);
        let wire = encode(&mut buf, 5, Register(Info { locked: true, ..info }));
        assert_eq!(wire[HEADER + NAME_LEN], 0x80 | info.region);
        // An out-of-range region stays invalid even with the lock bit set.
        let mut bad = [0u8; MAX_PACKET];
        let wire = encode(&mut bad, 5, Register(info));
        let mut bad_wire = wire.to_vec();
        bad_wire[HEADER + NAME_LEN] = 0x80 | REGIONS.len() as u8;
        assert!(decode(&bad_wire).is_none());
        assert!(notice.update_available());
        assert!(!notice.update_required());
        assert_eq!(
            GameVersion::parse_tag("alpha-v1.1.0"),
            Some(GameVersion { phase: crate::lobby::ReleasePhase::Alpha, major: 1, minor: 1, patch: 0 })
        );
        assert_eq!(
            GameVersion::parse_tag("beta-v2.0.3"),
            Some(GameVersion { phase: crate::lobby::ReleasePhase::Beta, major: 2, minor: 0, patch: 3 })
        );
        assert_eq!(
            GameVersion::parse_tag("v1.0.0"),
            Some(GameVersion { phase: crate::lobby::ReleasePhase::Release, major: 1, minor: 0, patch: 0 })
        );
        assert_eq!(GameVersion::parse_tag("alpha-v1.1"), None);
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

    #[test]
    fn endpoint_and_cache_parsing_accepts_ip_host_and_rejects_bad_input() {
        assert_eq!(
            parse_endpoint("198.51.100.10:27450\n", DEFAULT_MASTER_PORT),
            Some(Endpoint::Addr("198.51.100.10:27450".parse().unwrap()))
        );
        assert_eq!(
            parse_endpoint("master.pocketce.win", DEFAULT_MASTER_PORT),
            Some(Endpoint::Host {
                host: "master.pocketce.win",
                port: 27450,
            })
        );
        assert_eq!(
            parse_endpoint("MASTER.POCKETCE.WIN:28000", DEFAULT_MASTER_PORT),
            Some(Endpoint::Host {
                host: "MASTER.POCKETCE.WIN",
                port: 28000,
            })
        );
        for bad in [
            "",
            "   ",
            "0.0.0.0:27450",
            "224.0.0.1:27450",
            "master.pocketce.win:0",
            "master.pocketce.win:99999",
            "-bad.pocketce.win",
            "bad-.pocketce.win",
            "bad..pocketce.win",
            "bad host.win",
            "a:b:c",
        ] {
            assert_eq!(parse_endpoint(bad, DEFAULT_MASTER_PORT), None, "accepted {bad:?}");
        }
        assert_eq!(
            parse_cache_entry(
                "master.pocketce.win:27450=198.51.100.42\n",
                "master.pocketce.win",
                27450
            ),
            Some("198.51.100.42:27450".parse().unwrap())
        );
        assert_eq!(
            parse_cache_entry(
                "other.example.com:27450=198.51.100.42",
                "master.pocketce.win",
                27450
            ),
            None
        );
        assert_eq!(
            parse_cache_entry(
                "master.pocketce.win:27451=198.51.100.42",
                "master.pocketce.win",
                27450
            ),
            None
        );
        assert_eq!(
            parse_cache_entry(
                "master.pocketce.win:27450=0.0.0.0",
                "master.pocketce.win",
                27450
            ),
            None
        );
    }
}
