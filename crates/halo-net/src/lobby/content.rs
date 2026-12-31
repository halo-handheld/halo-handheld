//! Logical content identity, independent of local filenames and platform addresses.
use super::{protocol::Refusal, Bots, Rules};
use pack_format::campaign::{
    BATTLE_CREEK_MISSION_ID, BLOOD_GULCH_MISSION_ID, CHILL_OUT_MISSION_ID,
    DAMNATION_MISSION_ID, FIREFIGHT_HALO_MISSION_ID, FIREFIGHT_SPARK_MISSION_ID,
    HANG_EM_HIGH_MISSION_ID, SIDEWINDER_MISSION_ID, WIZARD_MISSION_ID, PlayerProfile,
};

/// Public release phase for version stamping and ordered update checks.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReleasePhase {
    Alpha = 0,
    Beta = 1,
    Release = 2,
}

impl ReleasePhase {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Alpha),
            1 => Some(Self::Beta),
            2 => Some(Self::Release),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Alpha => "ALPHA",
            Self::Beta => "BETA",
            Self::Release => "RELEASE",
        }
    }
}

/// Ordered 4-byte wire game version (`phase`, `major`, `minor`, `patch`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GameVersion {
    pub phase: ReleasePhase,
    pub major: u8,
    pub minor: u8,
    pub patch: u8,
}

/// Current stamped game version. Bump via `tools/bump_version.py` on each release cut.
pub const GAME_VERSION: GameVersion = GameVersion {
    phase: ReleasePhase::Beta,
    major: 1,
    minor: 1,
    patch: 0,
};

/// Minimum game version compatible with the current `SIMULATION_REVISION`.
/// Non-breaking cuts bump only `GAME_VERSION`; breaking net/sim cuts bump
/// `GAME_VERSION`, `MIN_COMPAT_VERSION`, and `SIMULATION_REVISION` together.
pub const MIN_COMPAT_VERSION: GameVersion = GameVersion {
    phase: ReleasePhase::Beta,
    major: 1,
    minor: 1,
    patch: 0,
};

impl GameVersion {
    pub const fn to_wire(self) -> [u8; 4] {
        [self.phase as u8, self.major, self.minor, self.patch]
    }

    pub const fn from_wire(bytes: [u8; 4]) -> Option<Self> {
        let Some(phase) = ReleasePhase::from_u8(bytes[0]) else {
            return None;
        };
        Some(Self {
            phase,
            major: bytes[1],
            minor: bytes[2],
            patch: bytes[3],
        })
    }

    /// Format into an ASCII buffer, e.g. `"ALPHA 1.0.0"`, `"BETA 1.2.3"`, or `"1.0.0"`.
    pub fn format_str<'a>(self, buf: &'a mut [u8; 20]) -> &'a str {
        let mut n = 0usize;
        let push = |dst: &mut [u8; 20], idx: &mut usize, s: &[u8]| {
            for &b in s {
                if *idx < dst.len() {
                    dst[*idx] = b;
                    *idx += 1;
                }
            }
        };
        let push_u8 = |dst: &mut [u8; 20], idx: &mut usize, mut v: u8| {
            let mut tmp = [0u8; 3];
            let mut k = 0usize;
            if v == 0 {
                tmp[0] = b'0';
                k = 1;
            } else {
                while v > 0 && k < 3 {
                    tmp[k] = b'0' + (v % 10);
                    v /= 10;
                    k += 1;
                }
            }
            while k > 0 {
                k -= 1;
                if *idx < dst.len() {
                    dst[*idx] = tmp[k];
                    *idx += 1;
                }
            }
        };
        match self.phase {
            ReleasePhase::Alpha => push(buf, &mut n, b"ALPHA "),
            ReleasePhase::Beta => push(buf, &mut n, b"BETA "),
            ReleasePhase::Release => {}
        }
        push_u8(buf, &mut n, self.major);
        push(buf, &mut n, b".");
        push_u8(buf, &mut n, self.minor);
        push(buf, &mut n, b".");
        push_u8(buf, &mut n, self.patch);
        core::str::from_utf8(&buf[..n]).unwrap_or("ALPHA 1.0.0")
    }

    /// Parse a release tag or version string (`"alpha-v1.1.0"`, `"beta-v1.0.0"`,
    /// `"v1.2.3"`, `"ALPHA:1.1.0"`, `"BETA 1.0.0"`, `"1.2.3"`) into a canonical `GameVersion`.
    pub fn parse_tag(raw: &str) -> Option<Self> {
        let s = raw.trim();
        let (phase, rest) = if let Some(r) = strip_prefix_ci(s, "alpha-v")
            .or_else(|| strip_prefix_ci(s, "alpha:"))
            .or_else(|| strip_prefix_ci(s, "alpha "))
        {
            (ReleasePhase::Alpha, r)
        } else if let Some(r) = strip_prefix_ci(s, "beta-v")
            .or_else(|| strip_prefix_ci(s, "beta:"))
            .or_else(|| strip_prefix_ci(s, "beta "))
        {
            (ReleasePhase::Beta, r)
        } else if let Some(r) = strip_prefix_ci(s, "release-v")
            .or_else(|| strip_prefix_ci(s, "release:"))
            .or_else(|| strip_prefix_ci(s, "release "))
            .or_else(|| strip_prefix_ci(s, "v"))
        {
            (ReleasePhase::Release, r)
        } else {
            (ReleasePhase::Release, s)
        };
        let mut parts = rest.trim().split('.');
        let major = parse_u8_strict(parts.next()?)?;
        let minor = parse_u8_strict(parts.next()?)?;
        let patch = parse_u8_strict(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self { phase, major, minor, patch })
    }
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() < prefix.len() {
        return None;
    }
    let (head, tail) = s.split_at(prefix.len());
    head.eq_ignore_ascii_case(prefix).then_some(tail)
}

fn parse_u8_strict(s: &str) -> Option<u8> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u8>().ok()
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Map {
    BattleCreek = BATTLE_CREEK_MISSION_ID,
    BloodGulch = BLOOD_GULCH_MISSION_ID,
    HangEmHigh = HANG_EM_HIGH_MISSION_ID,
    ChillOut = CHILL_OUT_MISSION_ID,
    Wizard = WIZARD_MISSION_ID,
    Damnation = DAMNATION_MISSION_ID,
    Sidewinder = SIDEWINDER_MISSION_ID,
    FirefightHalo = FIREFIGHT_HALO_MISSION_ID,
    FirefightSpark = FIREFIGHT_SPARK_MISSION_ID,
}

impl Map {
    pub const ALL: [Self; 9] = [
        Self::BattleCreek,
        Self::BloodGulch,
        Self::HangEmHigh,
        Self::ChillOut,
        Self::Wizard,
        Self::Damnation,
        Self::Sidewinder,
        Self::FirefightHalo,
        Self::FirefightSpark,
    ];

    /// Standard PvP multiplayer maps (used for PvP map rotation / voting / Ad Hoc map cycle).
    pub const PVP_ALL: [Self; 7] = [
        Self::BattleCreek,
        Self::BloodGulch,
        Self::HangEmHigh,
        Self::ChillOut,
        Self::Wizard,
        Self::Damnation,
        Self::Sidewinder,
    ];

    pub const fn is_firefight(self) -> bool {
        matches!(self, Self::FirefightHalo | Self::FirefightSpark)
    }

    pub fn from_id(id: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|&map| map as u8 == id)
    }

    pub const fn mask(self) -> u32 { 1u32 << self as u8 }

    pub const fn next(self) -> Self {
        match self {
            Self::BattleCreek => Self::BloodGulch,
            Self::BloodGulch => Self::HangEmHigh,
            Self::HangEmHigh => Self::ChillOut,
            Self::ChillOut => Self::Wizard,
            Self::Wizard => Self::Damnation,
            Self::Damnation => Self::Sidewinder,
            Self::Sidewinder => Self::BattleCreek,
            Self::FirefightHalo => Self::FirefightHalo,
            Self::FirefightSpark => Self::FirefightSpark,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::BattleCreek => Self::Sidewinder,
            Self::BloodGulch => Self::BattleCreek,
            Self::HangEmHigh => Self::BloodGulch,
            Self::ChillOut => Self::HangEmHigh,
            Self::Wizard => Self::ChillOut,
            Self::Damnation => Self::Wizard,
            Self::Sidewinder => Self::Damnation,
            Self::FirefightHalo => Self::FirefightHalo,
            Self::FirefightSpark => Self::FirefightSpark,
        }
    }

    pub fn other(self) -> Self {
        self.next()
    }
}

/// One entry for every map. The codec explicitly orders these on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Maps<T>([T; Map::ALL.len()]);

impl<T> Maps<T> {
    pub const fn new(
        creek: T,
        gulch: T,
        hangemhigh: T,
        chillout: T,
        wizard: T,
        damnation: T,
        sidewinder: T,
        ff_halo: T,
        ff_spark: T,
    ) -> Self {
        Self([creek, gulch, hangemhigh, chillout, wizard, damnation, sidewinder, ff_halo, ff_spark])
    }
    pub fn from_fn(mut f: impl FnMut(Map) -> T) -> Self { Self(Map::ALL.map(&mut f)) }
    pub fn map<U>(self, f: impl FnMut(T) -> U) -> Maps<U> { Maps(self.0.map(f)) }
}

impl<T> core::ops::Index<Map> for Maps<T> {
    type Output = T;
    fn index(&self, map: Map) -> &T {
        &self.0[match map {
            Map::BattleCreek => 0,
            Map::BloodGulch => 1,
            Map::HangEmHigh => 2,
            Map::ChillOut => 3,
            Map::Wizard => 4,
            Map::Damnation => 5,
            Map::Sidewinder => 6,
            Map::FirefightHalo => 7,
            Map::FirefightSpark => 8,
        }]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub team_slayer: bool,
    pub bots: bool,
}

impl Capabilities {
    pub const DUEL: Self = Self { team_slayer: false, bots: false };
    pub const ARENA: Self = Self { team_slayer: true, bots: false };
    pub const ALL: Self = Self { team_slayer: true, bots: true };

    pub fn supports(self, rules: Rules) -> bool {
        (!rules.mode.is_team() || self.team_slayer)
            && (rules.bots == Bots::Off || self.bots)
    }
}

/// Zero digest means unavailable. The simulation revision and protocol version
/// evolve independently. Only compare content for the selected map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub simulation: u32,
    pub maps: Maps<u32>,
    pub capabilities: Capabilities,
    pub profile: PlayerProfile,
}

impl Manifest {
    pub fn available(self) -> u32 {
        Map::ALL.into_iter().filter(|&m| self.maps[m] != 0).fold(0u32, |mask, m| mask | m.mask())
    }

    pub fn shared(self, remote: Self) -> Self {
        Self {
            simulation: if self.simulation == remote.simulation { self.simulation } else { 0 },
            maps: Maps::from_fn(|m| if self.maps[m] == remote.maps[m] { self.maps[m] } else { 0 }),
            capabilities: Capabilities {
                team_slayer: self.capabilities.team_slayer && remote.capabilities.team_slayer,
                bots: self.capabilities.bots && remote.capabilities.bots,
            },
            profile: PlayerProfile::DEFAULT,
        }
    }

    pub fn supports(self, rules: Rules) -> Result<(), Refusal> {
        if self.simulation == 0 { return Err(Refusal::Simulation); }
        if self.maps[rules.map] == 0 { return Err(Refusal::Map); }
        if !rules.valid() || !self.capabilities.supports(rules) {
            return Err(Refusal::UnsupportedRules);
        }
        Ok(())
    }

    pub fn check(self, remote: Self, rules: Rules) -> Result<(), Refusal> {
        self.shared(remote).supports(rules)
    }
}
