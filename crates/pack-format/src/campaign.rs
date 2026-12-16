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
        title: "BLOOD GULCH (BOTS)",
        subtitle: "MULTIPLAYER SLAYER - RED VS BLUE BOTS",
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
        title: "BATTLE CREEK (BOTS)",
        subtitle: "MULTIPLAYER SLAYER - RED VS BLUE BOTS",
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
        title: "HANG 'EM HIGH (BOTS)",
        subtitle: "MULTIPLAYER SLAYER - MULTI-TIER ARENA",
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
