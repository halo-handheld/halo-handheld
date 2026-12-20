//! Logical content identity, independent of local filenames and platform addresses.
use super::{protocol::Refusal, Bots, Rules};
use pack_format::campaign::{
    BATTLE_CREEK_MISSION_ID, BLOOD_GULCH_MISSION_ID, HANG_EM_HIGH_MISSION_ID, MpMode, PlayerProfile,
};

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Map {
    BattleCreek = BATTLE_CREEK_MISSION_ID,
    BloodGulch = BLOOD_GULCH_MISSION_ID,
    HangEmHigh = HANG_EM_HIGH_MISSION_ID,
}

impl Map {
    pub const ALL: [Self; 3] = [Self::BattleCreek, Self::BloodGulch, Self::HangEmHigh];

    pub fn from_id(id: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|&map| map as u8 == id)
    }

    pub const fn mask(self) -> u16 { 1 << self as u8 }

    pub const fn next(self) -> Self {
        match self {
            Self::BattleCreek => Self::BloodGulch,
            Self::BloodGulch => Self::HangEmHigh,
            Self::HangEmHigh => Self::BattleCreek,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::BattleCreek => Self::HangEmHigh,
            Self::BloodGulch => Self::BattleCreek,
            Self::HangEmHigh => Self::BloodGulch,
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
    pub const fn new(creek: T, gulch: T, hangemhigh: T) -> Self { Self([creek, gulch, hangemhigh]) }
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
        (rules.mode != MpMode::TeamSlayer || self.team_slayer)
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
    pub fn available(self) -> u16 {
        Map::ALL.into_iter().filter(|&m| self.maps[m] != 0).fold(0, |mask, m| mask | m.mask())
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
