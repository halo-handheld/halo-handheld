//! Extensible Data-Driven Halo CE Campaign Mission Registry (`#![no_std]`, zero `alloc`).
//!
//! Adding any new Halo CE mission (`a50`..`d40`) requires zero changes to `halo-psp` or `halo-menu`:
//! cook its packs into `ms0:/PSP/GAME/HALO/packs/<code>/` via `halo-cook` and Mission Select
//! automatically discovers and launches it using this table.

use crate::ViewConfig;

pub const BLOOD_GULCH_MISSION_ID: u8 = 10;
pub const BATTLE_CREEK_MISSION_ID: u8 = 11;
pub const HANG_EM_HIGH_MISSION_ID: u8 = 12;
pub const CAMPAIGN_MISSION_COUNT: usize = 13;

#[derive(Clone, Copy, Debug)]
pub struct MissionDef {
    pub id: u8,
    pub code: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub objectives: [&'static str; 4],
    pub bsp_count: u8,
    pub is_outdoor: bool,
    pub has_vehicles: bool,
    pub default_view: ViewConfig,
    pub next_mission_id: Option<u8>,
}

pub const CAMPAIGN_MISSIONS: [MissionDef; CAMPAIGN_MISSION_COUNT] = [
    MissionDef {
        id: 0,
        code: "a10",
        title: "THE PILLAR OF AUTUMN",
        subtitle: "CHAPTER I - UNSEALING THE HUSHED CASKET",
        objectives: [
            "REPORT TO THE BRIDGE",
            "REPEL COVENANT BOARDING PARTIES",
            "FIGHT THROUGH AIRLOCK CORRIDORS",
            "REACH THE ESCAPE LIFEBOAT",
        ],
        bsp_count: 7,
        is_outdoor: false,
        has_vehicles: false,
        default_view: ViewConfig::PILLAR_OF_AUTUMN,
        next_mission_id: Some(1),
    },
    MissionDef {
        id: 1,
        code: "a30",
        title: "HALO",
        subtitle: "CHAPTER II - FLANKING THE RING",
        objectives: [
            "DEFEND THE CRASH SITE & BOARD WARTHOG",
            "LOCATE & RESCUE MARINES IN THE VALLEY",
            "CLEAR COVENANT DROPSHIP REINFORCEMENTS",
            "EVACUATE WITH FOEHAMMER",
        ],
        bsp_count: 2,
        is_outdoor: true,
        has_vehicles: true,
        default_view: ViewConfig::HALO_OUTDOOR,
        next_mission_id: Some(2),
    },
    MissionDef {
        id: 2,
        code: "a50",
        title: "THE TRUTH AND RECONCILIATION",
        subtitle: "CHAPTER III - GRAVITY LIFT ASSAULT",
        objectives: [
            "INFILTRATE THE COVENANT CRUISER",
            "SECURE THE GRAVITY LIFT",
            "RESCUE CAPTAIN KEYES",
            "ESCAPE IN COVENANT DROPSHIP",
        ],
        bsp_count: 4,
        is_outdoor: true,
        has_vehicles: false,
        default_view: ViewConfig::HALO_OUTDOOR,
        next_mission_id: Some(3),
    },
    MissionDef {
        id: 3,
        code: "b30",
        title: "THE SILENT CARTOGRAPHER",
        subtitle: "CHAPTER IV - BEACH ASSAULT",
        objectives: [
            "STORM THE ISLAND BEACH",
            "UNLOCK THE SECURITY OVERRIDE",
            "LOCATE THE MAP ROOM",
            "RETURN TO THE SURFACE",
        ],
        bsp_count: 2,
        is_outdoor: true,
        has_vehicles: true,
        default_view: ViewConfig::SILENT_CARTOGRAPHER_OUTDOOR,
        next_mission_id: Some(4),
    },
    MissionDef {
        id: 4,
        code: "b40",
        title: "ASSAULT ON THE CONTROL ROOM",
        subtitle: "CHAPTER V - SNOWY CANYONS",
        objectives: [
            "ADVANCE THROUGH THE CANYON",
            "CROSS THE TWIN BRIDGES",
            "ASCEND THE PYRAMID",
            "REACH HALO'S CONTROL ROOM",
        ],
        bsp_count: 10,
        is_outdoor: true,
        has_vehicles: true,
        default_view: ViewConfig::HALO_OUTDOOR,
        next_mission_id: Some(5),
    },
    MissionDef {
        id: 5,
        code: "c10",
        title: "343 GUILTY SPARK",
        subtitle: "CHAPTER VI - THE SWAMP",
        objectives: [
            "LOCATE CAPTAIN KEYES' SQUAD",
            "ENTER THE FORERUNNER FACILITY",
            "SURVIVE THE FLOOD OUTBREAK",
            "ESCAPE TO THE SWAMP",
        ],
        bsp_count: 6,
        is_outdoor: true,
        has_vehicles: false,
        default_view: ViewConfig::HALO_OUTDOOR,
        next_mission_id: Some(6),
    },
    MissionDef {
        id: 6,
        code: "c20",
        title: "THE LIBRARY",
        subtitle: "CHAPTER VII - WAIT IT GETS WORSE",
        objectives: [
            "FOLLOW 343 GUILTY SPARK",
            "ASCEND THE INDEX ELEVATORS",
            "FIGHT THROUGH FLOOD HORDES",
            "RETRIEVE THE INDEX",
        ],
        bsp_count: 4,
        is_outdoor: false,
        has_vehicles: false,
        default_view: ViewConfig::PILLAR_OF_AUTUMN,
        next_mission_id: Some(7),
    },
    MissionDef {
        id: 7,
        code: "c40",
        title: "TWO BETRAYALS",
        subtitle: "CHAPTER VIII - PULSE GENERATORS",
        objectives: [
            "DISABLE PULSE GENERATOR 1",
            "DISABLE PULSE GENERATOR 2",
            "DISABLE PULSE GENERATOR 3",
            "PREPARE FOR EXTRACTION",
        ],
        bsp_count: 10,
        is_outdoor: true,
        has_vehicles: true,
        default_view: ViewConfig::HALO_OUTDOOR,
        next_mission_id: Some(8),
    },
    MissionDef {
        id: 8,
        code: "d20",
        title: "KEYES",
        subtitle: "CHAPTER IX - RETURN TO TRUTH",
        objectives: [
            "BOARD THE INFESTED CRUISER",
            "NAVIGATE THE SHUTTLE BAY",
            "RECOVER CAPTAIN KEYES' NEURAL IMPLANTS",
            "HIJACK A BANSHEE",
        ],
        bsp_count: 5,
        is_outdoor: false,
        has_vehicles: true,
        default_view: ViewConfig::PILLAR_OF_AUTUMN,
        next_mission_id: Some(9),
    },
    MissionDef {
        id: 9,
        code: "d40",
        title: "THE MAW",
        subtitle: "CHAPTER X - WARTHOG RUN",
        objectives: [
            "REACH THE BRIDGE",
            "DESTROY THE FUSION REACTORS",
            "RACE THROUGH THE SERVICE TUNNEL",
            "BOARD THE LONGSWORD FIGHTER",
        ],
        bsp_count: 8,
        is_outdoor: false,
        has_vehicles: true,
        default_view: ViewConfig::PILLAR_OF_AUTUMN,
        next_mission_id: None,
    },
    MissionDef {
        id: 10,
        code: "bloodgulch",
        title: "BLOOD GULCH",
        subtitle: "THE QUICK AND THE DEAD",
        objectives: [
            "ELIMINATE BLUE TEAM SPARTAN BOTS",
            "CONTROL THE CANYON & WARTHOGS",
            "DEFEND RED BASE",
            "DOMINATE BLOOD GULCH SLAYER",
        ],
        bsp_count: 1,
        is_outdoor: true,
        has_vehicles: true,
        default_view: ViewConfig::HALO_OUTDOOR,
        next_mission_id: None,
    },
    MissionDef {
        id: 11,
        code: "beavercreek",
        title: "BATTLE CREEK",
        subtitle: "SPLASH SPLASH, BANG BANG",
        objectives: [
            "ELIMINATE BLUE TEAM SPARTAN BOTS",
            "CONTROL THE CREEK & TELEPORTERS",
            "DEFEND RED BASE",
            "DOMINATE BATTLE CREEK SLAYER",
        ],
        bsp_count: 1,
        is_outdoor: true,
        has_vehicles: false,
        default_view: ViewConfig::HALO_OUTDOOR,
        next_mission_id: None,
    },
    MissionDef {
        id: 12,
        code: "hangemhigh",
        title: "HANG 'EM HIGH",
        subtitle: "TOMBSTONES FOR EVERYBODY",
        objectives: [
            "ELIMINATE BLUE TEAM SPARTAN BOTS",
            "CONTROL THE CATWALKS & SNIPER TOWER",
            "DEFEND YOUR BASE",
            "DOMINATE HANG 'EM HIGH SLAYER",
        ],
        bsp_count: 1,
        is_outdoor: true,
        has_vehicles: false,
        default_view: ViewConfig::HALO_OUTDOOR,
        next_mission_id: None,
    },
];

pub const fn mission_by_id(id: u8) -> &'static MissionDef {
    let idx = (id as usize) % CAMPAIGN_MISSION_COUNT;
    &CAMPAIGN_MISSIONS[idx]
}

pub fn mission_by_code(code: &str) -> Option<&'static MissionDef> {
    let mut i = 0;
    while i < CAMPAIGN_MISSION_COUNT {
        if CAMPAIGN_MISSIONS[i].code.eq_ignore_ascii_case(code) {
            return Some(&CAMPAIGN_MISSIONS[i]);
        }
        i += 1;
    }
    None
}

/// Authentic Halo: Combat Evolved campaign difficulty levels (`globals.difficulty`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difficulty {
    Easy = 0,
    Normal = 1,
    Heroic = 2,
    Legendary = 3,
}

impl Difficulty {
    pub const ALL: [Difficulty; 4] = [
        Difficulty::Easy,
        Difficulty::Normal,
        Difficulty::Heroic,
        Difficulty::Legendary,
    ];

    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Difficulty::Easy,
            2 => Difficulty::Heroic,
            3 => Difficulty::Legendary,
            _ => Difficulty::Normal,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Difficulty::Easy => "EASY",
            Difficulty::Normal => "NORMAL",
            Difficulty::Heroic => "HEROIC",
            Difficulty::Legendary => "LEGENDARY",
        }
    }

    /// Authentic Xbox Halo CE difficulty flavor lines (`ui\shell\main_menu\difficulty_select`).
    pub const fn description_line1(self) -> &'static str {
        match self {
            Difficulty::Easy => "Your foes cower and fall before",
            Difficulty::Normal => "Hordes of aliens vie to destroy",
            Difficulty::Heroic => "Your enemies are as numerous as",
            Difficulty::Legendary => "You face opponents who have",
        }
    }

    pub const fn description_line2(self) -> &'static str {
        match self {
            Difficulty::Easy => "your unstoppable onslaught, yet",
            Difficulty::Normal => "you, but nerves of steel and a",
            Difficulty::Heroic => "they are ferocious; their attacks",
            Difficulty::Legendary => "never known defeat, who laugh in",
        }
    }

    pub const fn description_line3(self) -> &'static str {
        match self {
            Difficulty::Easy => "victory leaves you wanting more.",
            Difficulty::Normal => "quick trigger give you a chance.",
            Difficulty::Heroic => "are devastating. Watch your back.",
            Difficulty::Legendary => "alien tongues at your survival.",
        }
    }

    /// Enemy damage multiplier relative to Normal (`globals.difficulty` rev2 parity).
    pub const fn enemy_damage_scale(self) -> f32 {
        match self {
            Difficulty::Easy => 0.70,
            Difficulty::Normal => 1.00,
            Difficulty::Heroic => 1.45,
            Difficulty::Legendary => 2.15,
        }
    }

    /// Enemy vitality (body + shield) scale relative to Normal (`globals.difficulty`).
    pub const fn enemy_vitality_scale(self) -> f32 {
        match self {
            Difficulty::Easy => 0.75,
            Difficulty::Normal => 1.00,
            Difficulty::Heroic => 1.35,
            Difficulty::Legendary => 1.85,
        }
    }
}

/// Multiplayer match mode (Halo CE PC parity).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MpMode {
    TeamSlayer = 0,
    SlayerFfa = 1,
}

impl MpMode {
    pub const fn name(self) -> &'static str {
        match self {
            Self::TeamSlayer => "TEAM SLAYER",
            Self::SlayerFfa => "SLAYER (FFA)",
        }
    }
    pub const fn toggle(self) -> Self {
        match self {
            Self::TeamSlayer => Self::SlayerFfa,
            Self::SlayerFfa => Self::TeamSlayer,
        }
    }

    /// Authentic Bungie Halo CE multiplayer gametype HUD icon (`ui\shell\bitmaps\game_type_grafix`).
    pub const fn hud_icon(self) -> crate::hud_pack::HudSpriteId {
        match self {
            Self::TeamSlayer | Self::SlayerFfa => crate::hud_pack::HudSpriteId::MpIconSlayer,
        }
    }
}

/// Vivid Halo CE team/armor icon tint (`0xAABBGGRR`) derived from `MP_COLOR_RGB` for the top-right MP badge.
pub const fn mp_badge_tint_abgr(color_idx: usize) -> u32 {
    let rgb = MP_COLOR_RGB[color_idx % MP_COLOR_COUNT];
    let r = (rgb[0] * 255.0) as u32;
    let g = (rgb[1] * 255.0) as u32;
    let b = (rgb[2] * 255.0) as u32;
    0xF800_0000 | (b << 16) | (g << 8) | r
}

/// 8 classic Halo CE PC Spartan armor team colors (`0..8`).
pub const MP_COLOR_COUNT: usize = 8;
pub const MP_COLOR_NAMES: [&str; MP_COLOR_COUNT] = [
    "RED", "BLUE", "GREEN", "GOLD", "PURPLE", "CYAN", "ORANGE", "WHITE",
];
/// RGB float tint multipliers `(r, g, b)` applied to Spartan olive armor CLUT palettes.
pub const MP_COLOR_RGB: [[f32; 3]; MP_COLOR_COUNT] = [
    [1.00, 0.14, 0.12], // 0: Red
    [0.14, 0.38, 1.00], // 1: Blue
    [0.18, 0.82, 0.24], // 2: Green
    [0.98, 0.78, 0.14], // 3: Gold
    [0.64, 0.20, 0.94], // 4: Purple
    [0.12, 0.86, 0.92], // 5: Cyan
    [1.00, 0.48, 0.08], // 6: Orange
    [0.92, 0.94, 0.98], // 7: White
];
/// PSP `0xAABBGGRR` UI badge colors for HUD/Scoreboard/Menu swatches.
pub const MP_COLOR_ABGR: [u32; MP_COLOR_COUNT] = [
    0xFF38_38EE, // Red
    0xFFEE_7830, // Blue
    0xFF42_CC42, // Green
    0xFF28_CCF4, // Gold
    0xFFEA_48A4, // Purple
    0xFFEA_DA2C, // Cyan
    0xFF20_84F8, // Orange
    0xFFF0_ECF0, // White
];

/// A scenario start filtered for Slayer and the loaded BSP, in map order.
/// Facing is in radians. Free-for-all uses both scenario teams' starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlayerStart {
    pub position: [f32; 3],
    pub facing: f32,
}

/// Customizable Halo CE PC Multiplayer match setup (shared by `halo-menu`, `halo-sim`, `halo-psp`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MpMatchConfig {
    pub mode: MpMode,
    /// Score limit to win (`15`, `25`, `50`).
    pub score_limit: u16,
    /// Number of AI bots on Team 1 (`0..=8`; in Team Slayer, excludes player if player is on Team 1).
    pub team1_bots: u8,
    /// Number of AI bots on Team 2 (`0..=8`; in FFA, total bots = `team1_bots + team2_bots`, up to 16).
    pub team2_bots: u8,
    /// Player's team (`0` = Team 1, `1` = Team 2).
    pub player_team: u8,
    /// Team 1 armor color index (`0..8`, default `0` = Red).
    pub team1_color: u8,
    /// Team 2 armor color index (`0..8`, default `1` = Blue).
    pub team2_color: u8,
}

impl MpMatchConfig {
    pub const DEFAULT: Self = Self {
        mode: MpMode::TeamSlayer,
        score_limit: 25,
        team1_bots: 3,
        team2_bots: 4,
        player_team: 0,
        team1_color: 0, // Red
        team2_color: 1, // Blue
    };

    pub fn is_mp_mission(mission_id: u8) -> bool {
        mission_id == BLOOD_GULCH_MISSION_ID
            || mission_id == BATTLE_CREEK_MISSION_ID
            || mission_id == HANG_EM_HIGH_MISSION_ID
    }
}

pub const MP_BOT_NAMES: [&str; 17] = [
    "MASTER CHIEF",
    "SARGE",
    "GRIF",
    "SIMMONS",
    "DONUT",
    "LOPEZ",
    "CHURCH",
    "TUCKER",
    "CABOOSE",
    "TEX",
    "DOC",
    "WASH",
    "CAROLINA",
    "MAINE",
    "YORK",
    "WYOMING",
    "NEVADA",
];

/// Maximum ASCII characters in a multiplayer player profile name (fits 480x272 lobby & HUD).
pub const PROFILE_NAME_MAX: usize = 12;
/// Magic header for `ms0:/PSP/GAME/HALO/PROFILE.BIN`.
pub const PROFILE_FILE_MAGIC: [u8; 4] = *b"HPRF";
pub const PROFILE_FILE_VERSION: u8 = 1;
pub const PROFILE_FILE_SIZE: usize = 24;

/// Preset Spartan callsigns cycled with Triangle in the Player Profile editor.
pub const PROFILE_NAME_PRESETS: [&str; 8] = [
    "SPARTAN",
    "MASTER CHIEF",
    "PLAYER 1",
    "PLAYER 2",
    "NOBLE SIX",
    "SARGE",
    "CHURCH",
    "CABOOSE",
];

/// Preset Spartan emblem names for Phase 6 profile customization.
pub const PROFILE_EMBLEM_NAMES: [&str; 8] = [
    "RING",
    "VISOR",
    "SHIELD",
    "STAR",
    "CROSS",
    "CHEVRON",
    "SKULL",
    "TARGET",
];

/// Valid characters in a saved player name (`A-Z`, `0-9`, `-`, `_`, space).
pub const PROFILE_CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_ ";

/// Persistent player profile for Multiplayer (Local Practice FFA + Ad Hoc Lobby/Match).
/// Canonical representation: `name[..name_len]` is sanitized uppercase ASCII, zero-padded after `name_len`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerProfile {
    pub name: [u8; PROFILE_NAME_MAX],
    pub name_len: u8,
    pub ffa_color: u8,
}

impl PlayerProfile {
    pub const DEFAULT: Self = Self {
        name: *b"SPARTAN\0\0\0\0\0",
        name_len: 7,
        ffa_color: 0, // Red
    };

    pub const GUEST_DEFAULT: Self = Self {
        name: *b"PLAYER 2\0\0\0\0",
        name_len: 8,
        ffa_color: 1, // Blue
    };

    /// Construct a sanitized profile from raw bytes (e.g. PSP XMB username, file, or network).
    pub fn from_bytes(raw: &[u8], ffa_color: u8) -> Self {
        let mut cleaned = [0u8; PROFILE_NAME_MAX];
        let mut n = 0usize;
        let mut started = false;
        for &b in raw {
            if b == 0 {
                break;
            }
            let ch = match b {
                b'a'..=b'z' => b - b'a' + b'A',
                b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b' ' => b,
                _ => continue,
            };
            if ch == b' ' && !started {
                continue;
            }
            started = true;
            if n < PROFILE_NAME_MAX {
                cleaned[n] = ch;
                n += 1;
            }
        }
        while n > 0 && cleaned[n - 1] == b' ' {
            n -= 1;
            cleaned[n] = 0;
        }
        let color = ffa_color % (MP_COLOR_COUNT as u8);
        if n == 0 {
            return Self { ffa_color: color, ..Self::DEFAULT };
        }
        Self { name: cleaned, name_len: n as u8, ffa_color: color }
    }

    pub fn from_str_with_color(s: &str, ffa_color: u8) -> Self {
        Self::from_bytes(s.as_bytes(), ffa_color)
    }

    pub fn as_str(&self) -> &str {
        let len = (self.name_len as usize).min(PROFILE_NAME_MAX);
        core::str::from_utf8(&self.name[..len]).unwrap_or("SPARTAN")
    }

    /// Fixed 13-byte wire layout: 12 zero-padded ASCII name bytes + 1 byte `(color & 0x0F) | (len << 4)`.
    pub fn to_wire(self) -> [u8; 13] {
        let mut out = [0u8; 13];
        let len = (self.name_len as usize).min(PROFILE_NAME_MAX);
        out[..len].copy_from_slice(&self.name[..len]);
        let color = self.ffa_color % (MP_COLOR_COUNT as u8);
        out[12] = (color & 0x0F) | ((len as u8) << 4);
        out
    }

    /// Strict wire decoder: rejects invalid length, color index, trailing garbage, or non-ASCII characters.
    pub fn from_wire(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 13 {
            return None;
        }
        let meta = bytes[12];
        let color = meta & 0x0F;
        let len = (meta >> 4) as usize;
        if color as usize >= MP_COLOR_COUNT || len == 0 || len > PROFILE_NAME_MAX {
            return None;
        }
        for &b in &bytes[len..PROFILE_NAME_MAX] {
            if b != 0 {
                return None;
            }
        }
        for &b in &bytes[..len] {
            if !matches!(b, b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b' ') {
                return None;
            }
        }
        if bytes[0] == b' ' || bytes[len - 1] == b' ' {
            return None;
        }
        let mut name = [0u8; PROFILE_NAME_MAX];
        name[..len].copy_from_slice(&bytes[..len]);
        Some(Self { name, name_len: len as u8, ffa_color: color })
    }

    /// Encode to a 24-byte checksummed `PROFILE.BIN` file (backward-compatible with reserved bytes).
    pub fn encode_file(self) -> [u8; PROFILE_FILE_SIZE] {
        self.encode_file_with_emblem(0)
    }

    /// Encode profile + optional emblem ID (`0..8`) into the reserved byte 18 of `PROFILE.BIN`.
    pub fn encode_file_with_emblem(self, emblem: u8) -> [u8; PROFILE_FILE_SIZE] {
        let mut out = [0u8; PROFILE_FILE_SIZE];
        out[0..4].copy_from_slice(&PROFILE_FILE_MAGIC);
        out[4] = PROFILE_FILE_VERSION;
        let wire = self.to_wire();
        out[5..18].copy_from_slice(&wire);
        out[18] = emblem % (PROFILE_EMBLEM_NAMES.len() as u8);
        // byte 19 reserved (0)
        let crc = fnv1a_32(&out[0..20]);
        out[20..24].copy_from_slice(&crc.to_le_bytes());
        out
    }

    /// Decode and validate a 24-byte `PROFILE.BIN` file.
    pub fn decode_file(bytes: &[u8]) -> Option<Self> {
        Self::decode_file_with_emblem(bytes).map(|(p, _)| p)
    }

    /// Decode a 24-byte `PROFILE.BIN` file, returning `(profile, emblem)`.
    /// Existing files saved before emblems have reserved byte `18 == 0`.
    pub fn decode_file_with_emblem(bytes: &[u8]) -> Option<(Self, u8)> {
        if bytes.len() < PROFILE_FILE_SIZE {
            return None;
        }
        if bytes[0..4] != PROFILE_FILE_MAGIC || bytes[4] != PROFILE_FILE_VERSION {
            return None;
        }
        let expected = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if fnv1a_32(&bytes[0..20]) != expected {
            return None;
        }
        let profile = Self::from_wire(&bytes[5..18])?;
        let emblem = bytes[18] % (PROFILE_EMBLEM_NAMES.len() as u8);
        Some((profile, emblem))
    }
}

impl Default for PlayerProfile {
    fn default() -> Self {
        Self::DEFAULT
    }
}

fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in bytes {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    #[test]
    fn player_profile_sanitizes_and_round_trips_wire_and_file() {
        let p = PlayerProfile::from_bytes(b"  alex_117! \0garbage", 5);
        assert_eq!(p.as_str(), "ALEX_117");
        assert_eq!(p.ffa_color, 5);
        let wire = p.to_wire();
        assert_eq!(PlayerProfile::from_wire(&wire), Some(p));
        let file = p.encode_file();
        assert_eq!(PlayerProfile::decode_file(&file), Some(p));

        let mut bad = file;
        bad[6] ^= 1;
        assert_eq!(PlayerProfile::decode_file(&bad), None);

        let empty = PlayerProfile::from_bytes(b"   !!!", 9);
        assert_eq!(empty.as_str(), "SPARTAN");
        assert_eq!(empty.ffa_color, 1);
    }
}
