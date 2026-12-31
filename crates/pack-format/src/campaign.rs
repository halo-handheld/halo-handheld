//! Extensible Data-Driven Halo CE Campaign Mission Registry (`#![no_std]`, zero `alloc`).
//!
//! Adding any new Halo CE mission (`a50`..`d40`) requires zero changes to `halo-psp` or `halo-menu`:
//! cook its packs into `ms0:/PSP/GAME/HALO/packs/<code>/` via `halo-cook` and Mission Select
//! automatically discovers and launches it using this table.

use crate::ViewConfig;

pub const BLOOD_GULCH_MISSION_ID: u8 = 10;
pub const BATTLE_CREEK_MISSION_ID: u8 = 11;
pub const HANG_EM_HIGH_MISSION_ID: u8 = 12;
pub const CHILL_OUT_MISSION_ID: u8 = 13;
pub const WIZARD_MISSION_ID: u8 = 14;
pub const DAMNATION_MISSION_ID: u8 = 15;
pub const SIDEWINDER_MISSION_ID: u8 = 16;
pub const FIREFIGHT_HALO_MISSION_ID: u8 = 17;
pub const FIREFIGHT_SPARK_MISSION_ID: u8 = 18;
pub const CAMPAIGN_MISSION_COUNT: usize = 19;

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
    MissionDef {
        id: 13,
        code: "chillout",
        title: "CHILL OUT",
        subtitle: "DUDE, YOU REALLY NEED TO...",
        objectives: [
            "ELIMINATE BLUE TEAM SPARTAN BOTS",
            "CONTROL THE TELEPORTERS & POWERUPS",
            "HOLD PINK ROOM & SNIPER BALCONY",
            "DOMINATE CHILL OUT SLAYER",
        ],
        bsp_count: 1,
        is_outdoor: false,
        has_vehicles: false,
        default_view: ViewConfig::COVENANT_INTERIOR,
        next_mission_id: None,
    },
    MissionDef {
        id: 14,
        code: "wizard",
        title: "WIZARD",
        subtitle: "ROUND AND ROUND AND ROUND",
        objectives: [
            "ELIMINATE BLUE TEAM SPARTAN BOTS",
            "CONTROL THE FOUR TELEPORTERS",
            "HOLD THE UPPER CORNERS & OVERSHIELD",
            "DOMINATE WIZARD SLAYER",
        ],
        bsp_count: 1,
        is_outdoor: false,
        has_vehicles: false,
        default_view: ViewConfig::COVENANT_INTERIOR,
        next_mission_id: None,
    },
    MissionDef {
        id: 15,
        code: "damnation",
        title: "DAMNATION",
        subtitle: "COVENANT HYDRO-PROCESSING CENTER",
        objectives: [
            "ELIMINATE BLUE TEAM SPARTAN BOTS",
            "CONTROL THE TOP BASE & TELEPORTER",
            "HOLD THE CENTRAL HYDRO BRIDGE",
            "DOMINATE DAMNATION SLAYER",
        ],
        bsp_count: 1,
        is_outdoor: false,
        has_vehicles: false,
        default_view: ViewConfig::COVENANT_INTERIOR,
        next_mission_id: None,
    },
    MissionDef {
        id: 16,
        code: "sidewinder",
        title: "SIDEWINDER",
        subtitle: "RED VS BLUE IN A SNOWY CANYON",
        objectives: [
            "ELIMINATE BLUE TEAM SPARTAN BOTS",
            "CONTROL THE SNOW CANYON & VEHICLES",
            "DEFEND YOUR BASE & TELEPORTERS",
            "DOMINATE SIDEWINDER SLAYER",
        ],
        bsp_count: 1,
        is_outdoor: true,
        has_vehicles: true,
        default_view: ViewConfig::HALO_OUTDOOR,
        next_mission_id: None,
    },
    MissionDef {
        id: 17,
        code: "ff_halo",
        title: "FIREFIGHT - HALO",
        subtitle: "COVENANT SURVIVAL HOLDOUT",
        objectives: [
            "HOLD THE FORERUNNER STRUCTURE",
            "SURVIVE ESCALATING COVENANT WAVES",
            "ADAPT TO ACTIVE ROUND SKULLS",
            "SURVIVE THE BONUS ROUND",
        ],
        bsp_count: 1,
        is_outdoor: true,
        has_vehicles: false,
        default_view: ViewConfig::HALO_OUTDOOR,
        next_mission_id: None,
    },
    MissionDef {
        id: 18,
        code: "ff_spark",
        title: "FIREFIGHT - 343 GUILTY SPARK",
        subtitle: "FLOOD SWAMP SURVIVAL",
        objectives: [
            "HOLD THE MISTY SWAMP CLEARING",
            "SURVIVE RELENTLESS FLOOD SWARMS",
            "ADAPT TO ACTIVE ROUND SKULLS",
            "SURVIVE THE INFECTION BONUS ROUND",
        ],
        bsp_count: 1,
        is_outdoor: true,
        has_vehicles: false,
        default_view: ViewConfig::SWAMP_OUTDOOR,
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
    CaptureTheFlag = 2,
    KingOfTheHill = 3,
    CrazyKing = 4,
    Oddball = 5,
    TeamOddball = 6,
    Firefight = 7,
}

impl MpMode {
    pub const ALL: [Self; 8] = [
        Self::SlayerFfa,
        Self::TeamSlayer,
        Self::CaptureTheFlag,
        Self::KingOfTheHill,
        Self::CrazyKing,
        Self::Oddball,
        Self::TeamOddball,
        Self::Firefight,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::TeamSlayer => "TEAM SLAYER",
            Self::SlayerFfa => "SLAYER (FFA)",
            Self::CaptureTheFlag => "CAPTURE THE FLAG",
            Self::KingOfTheHill => "KING OF THE HILL",
            Self::CrazyKing => "CRAZY KING",
            Self::Oddball => "ODDBALL",
            Self::TeamOddball => "TEAM ODDBALL",
            Self::Firefight => "FIREFIGHT",
        }
    }

    pub const fn short_name(self) -> &'static str {
        match self {
            Self::TeamSlayer => "TEAM SLAYER",
            Self::SlayerFfa => "SLAYER",
            Self::CaptureTheFlag => "CTF",
            Self::KingOfTheHill => "KING OF HILL",
            Self::CrazyKing => "CRAZY KING",
            Self::Oddball => "ODDBALL",
            Self::TeamOddball => "TEAM ODDBALL",
            Self::Firefight => "FIREFIGHT",
        }
    }

    pub const fn is_team(self) -> bool {
        matches!(self, Self::TeamSlayer | Self::CaptureTheFlag | Self::TeamOddball)
    }

    pub const fn is_firefight(self) -> bool {
        matches!(self, Self::Firefight)
    }

    pub const fn is_objective(self) -> bool {
        matches!(
            self,
            Self::CaptureTheFlag | Self::KingOfTheHill | Self::CrazyKing | Self::Oddball | Self::TeamOddball
        )
    }

    /// True for both Classic King of the Hill (stationary) and Crazy King (rotating hill).
    pub const fn is_koth(self) -> bool {
        matches!(self, Self::KingOfTheHill | Self::CrazyKing)
    }

    /// True for both FFA Oddball and Team Oddball.
    pub const fn is_oddball(self) -> bool {
        matches!(self, Self::Oddball | Self::TeamOddball)
    }

    /// True when the active hill rotates on a 60-second timer (`CrazyKing`); Classic King stays put.
    pub const fn hill_moves(self) -> bool {
        matches!(self, Self::CrazyKing)
    }

    pub const fn score_limits(self) -> [u16; 3] {
        match self {
            Self::SlayerFfa | Self::TeamSlayer => [15, 25, 50],
            Self::CaptureTheFlag => [3, 5, 10],
            Self::KingOfTheHill | Self::CrazyKing | Self::Oddball | Self::TeamOddball => [60, 120, 180],
            Self::Firefight => [0, 0, 0],
        }
    }

    pub const fn default_score_limit(self) -> u16 {
        match self {
            Self::SlayerFfa | Self::TeamSlayer => 25,
            Self::CaptureTheFlag => 3,
            Self::KingOfTheHill | Self::CrazyKing | Self::Oddball | Self::TeamOddball => 120,
            Self::Firefight => 0,
        }
    }

    pub const fn score_unit(self) -> &'static str {
        match self {
            Self::SlayerFfa | Self::TeamSlayer => "KILLS",
            Self::CaptureTheFlag => "CAPTURES",
            Self::KingOfTheHill | Self::CrazyKing | Self::Oddball | Self::TeamOddball => "SECS",
            Self::Firefight => "PTS",
        }
    }

    pub const fn valid_score_limit(self, limit: u16) -> bool {
        let [a, b, c] = self.score_limits();
        limit == a || limit == b || limit == c
    }

    pub const fn next(self) -> Self {
        match self {
            Self::SlayerFfa => Self::TeamSlayer,
            Self::TeamSlayer => Self::CaptureTheFlag,
            Self::CaptureTheFlag => Self::KingOfTheHill,
            Self::KingOfTheHill => Self::CrazyKing,
            Self::CrazyKing => Self::Oddball,
            Self::Oddball => Self::TeamOddball,
            Self::TeamOddball => Self::SlayerFfa,
            Self::Firefight => Self::Firefight,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::SlayerFfa => Self::TeamOddball,
            Self::TeamSlayer => Self::SlayerFfa,
            Self::CaptureTheFlag => Self::TeamSlayer,
            Self::KingOfTheHill => Self::CaptureTheFlag,
            Self::CrazyKing => Self::KingOfTheHill,
            Self::Oddball => Self::CrazyKing,
            Self::TeamOddball => Self::Oddball,
            Self::Firefight => Self::Firefight,
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::TeamSlayer => Self::SlayerFfa,
            Self::SlayerFfa => Self::TeamSlayer,
            Self::CaptureTheFlag => Self::KingOfTheHill,
            Self::KingOfTheHill => Self::CrazyKing,
            Self::CrazyKing => Self::Oddball,
            Self::Oddball => Self::TeamOddball,
            Self::TeamOddball => Self::SlayerFfa,
            Self::Firefight => Self::Firefight,
        }
    }

    /// Authentic Bungie Halo CE multiplayer gametype HUD icon (`ui\shell\bitmaps\game_type_grafix`).
    pub const fn hud_icon(self) -> crate::hud_pack::HudSpriteId {
        match self {
            Self::TeamSlayer | Self::SlayerFfa | Self::Firefight => crate::hud_pack::HudSpriteId::MpIconSlayer,
            Self::CaptureTheFlag => crate::hud_pack::HudSpriteId::MpIconCtf,
            Self::KingOfTheHill | Self::CrazyKing => crate::hud_pack::HudSpriteId::MpIconKoth,
            Self::Oddball | Self::TeamOddball => crate::hud_pack::HudSpriteId::MpIconOddball,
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

/// Preset Slayer gameplay variants (Wave 2B): authentic Halo CE weapon/shield rulesets.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MpVariant {
    Classic = 0,
    ShottySnipers = 1,
    Rockets = 2,
    PistolsOnly = 3,
    Swat = 4,
}

impl MpVariant {
    pub const ALL: [Self; 5] = [
        Self::Classic,
        Self::ShottySnipers,
        Self::Rockets,
        Self::PistolsOnly,
        Self::Swat,
    ];

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Classic),
            1 => Some(Self::ShottySnipers),
            2 => Some(Self::Rockets),
            3 => Some(Self::PistolsOnly),
            4 => Some(Self::Swat),
            _ => None,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Classic => Self::ShottySnipers,
            Self::ShottySnipers => Self::Rockets,
            Self::Rockets => Self::PistolsOnly,
            Self::PistolsOnly => Self::Swat,
            Self::Swat => Self::Classic,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Classic => Self::Swat,
            Self::ShottySnipers => Self::Classic,
            Self::Rockets => Self::ShottySnipers,
            Self::PistolsOnly => Self::Rockets,
            Self::Swat => Self::PistolsOnly,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Classic => "CLASSIC",
            Self::ShottySnipers => "SHOTTY SNIPERS",
            Self::Rockets => "ROCKETS",
            Self::PistolsOnly => "PISTOLS ONLY",
            Self::Swat => "SWAT",
        }
    }

    pub const fn short_name(self) -> &'static str {
        match self {
            Self::Classic => "",
            Self::ShottySnipers => "SHOTTY SNIPERS",
            Self::Rockets => "ROCKETS",
            Self::PistolsOnly => "PISTOLS",
            Self::Swat => "SWAT",
        }
    }

    pub fn parse_cli(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("classic") || s.eq_ignore_ascii_case("default") {
            Some(Self::Classic)
        } else if s.eq_ignore_ascii_case("shotty-snipers") || s.eq_ignore_ascii_case("shottysnipers") || s.eq_ignore_ascii_case("snipers") {
            Some(Self::ShottySnipers)
        } else if s.eq_ignore_ascii_case("rockets") {
            Some(Self::Rockets)
        } else if s.eq_ignore_ascii_case("pistols") || s.eq_ignore_ascii_case("pistols-only") {
            Some(Self::PistolsOnly)
        } else if s.eq_ignore_ascii_case("swat") {
            Some(Self::Swat)
        } else {
            None
        }
    }

    pub const fn no_shields(self) -> bool {
        matches!(self, Self::Swat)
    }

    pub const fn no_radar(self) -> bool {
        matches!(self, Self::Swat)
    }

    pub const fn no_grenades(self) -> bool {
        matches!(self, Self::Swat)
    }

    pub const fn strip_weapon_pickups(self) -> bool {
        !matches!(self, Self::Classic)
    }
}

/// Customizable Halo CE PC Multiplayer match setup (shared by `halo-menu`, `halo-sim`, `halo-psp`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MpMatchConfig {
    pub mode: MpMode,
    pub variant: MpVariant,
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
    /// Local player's selected helmet (`0` = Mark V, `1..=10` = custom Halo 3-inspired).
    pub player_helmet: u8,
    /// Local player's selected visor tint (`0` = Gold default, `1..6` = Silver/Cyan/Crimson/Emerald/Cobalt).
    pub player_visor: u8,
    pub player_armor: Armor,
    /// When `true` in team multiplayer modes (Team Slayer, Capture the Flag), teammates can damage
    /// and betray each other; when `false` (default), friendly fire is disabled.
    pub friendly_fire: bool,
}

impl MpMatchConfig {
    pub const DEFAULT: Self = Self {
        mode: MpMode::TeamSlayer,
        variant: MpVariant::Classic,
        score_limit: 25,
        team1_bots: 3,
        team2_bots: 4,
        player_team: 0,
        team1_color: 0, // Red
        team2_color: 1, // Blue
        player_helmet: 0,
        player_visor: 0,
        player_armor: Armor::STOCK,
        friendly_fire: false,
    };

    pub fn is_mp_mission(mission_id: u8) -> bool {
        mission_id == BLOOD_GULCH_MISSION_ID
            || mission_id == BATTLE_CREEK_MISSION_ID
            || mission_id == HANG_EM_HIGH_MISSION_ID
            || mission_id == CHILL_OUT_MISSION_ID
            || mission_id == WIZARD_MISSION_ID
            || mission_id == DAMNATION_MISSION_ID
            || mission_id == SIDEWINDER_MISSION_ID
    }

    pub const fn is_firefight_mission(mission_id: u8) -> bool {
        mission_id == FIREFIGHT_HALO_MISSION_ID || mission_id == FIREFIGHT_SPARK_MISSION_ID
    }

    pub fn is_networkable_mission(mission_id: u8) -> bool {
        Self::is_mp_mission(mission_id) || Self::is_firefight_mission(mission_id)
    }

    pub fn is_campaign_mission(mission_id: u8) -> bool {
        !Self::is_mp_mission(mission_id) && !Self::is_firefight_mission(mission_id)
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
pub const PROFILE_NAME_MAX: usize = 13;
/// Magic header for `ms0:/PSP/GAME/HALO/PROFILE.BIN`.
pub const PROFILE_FILE_MAGIC: [u8; 4] = *b"HPRF";
pub const PROFILE_FILE_VERSION: u8 = 4;
/// v4 = 13-byte name + meta + emblem + helmet/visor + armor + 4 service-tag bytes + 4-byte FNV checksum.
/// v3 (31 B), v2 (27 B), and v1 (24 B) still decode.
pub const PROFILE_FILE_SIZE: usize = 32;
const PROFILE_FILE_V3_SIZE: usize = 31;
const PROFILE_FILE_V2_SIZE: usize = 27;
/// Maximum characters in a Reach / Halo 3-style Service Tag (e.g. `117`, `S06`, `DOC`).
pub const SERVICE_TAG_MAX: usize = 4;
/// Size of the tagged wire profile: 18-byte profile + 4 zero-padded service-tag bytes.
pub const PROFILE_WIRE_TAGGED_SIZE: usize = 18 + SERVICE_TAG_MAX;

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

/// 11 selectable Spartan helmets (`0 = Stock Halo CE Mark V`, `1..=10 = custom Halo 3-inspired`).
pub const HELMET_COUNT: usize = 11;
pub const PROFILE_HELMET_NAMES: [&str; HELMET_COUNT] = [
    "MARK V",
    "MARK VI",
    "RECON",
    "EVA",
    "ODST",
    "CQB",
    "SECURITY",
    "SCOUT",
    "EOD",
    "HAYABUSA",
    "ROGUE",
];

pub const SHOULDERS: [&str; 9] = [
    "STOCK", "MARK VI", "CQB", "EVA", "EOD", "SCOUT", "HAYABUSA", "RECON", "SECURITY",
];
// Presentation switch only. Preserve saved and networked IDs across builds.
pub const CUSTOM_CHESTS_ENABLED: bool = true;
pub const CHESTS: [&str; 10] = [
    "STOCK", "MARK VI", "CQB", "EVA", "EOD", "SCOUT", "HAYABUSA", "RECON", "KATANA", "BUNGIE",
];

/// Slot IDs follow the wearer. Zero paint follows primary, including team changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Armor {
    pub left: u8,
    pub right: u8,
    pub chest: u8,
    pub secondary: u8,
    pub detail: u8,
}

impl Armor {
    pub const fn visible_chest(self) -> u8 {
        if CUSTOM_CHESTS_ENABLED { self.chest } else { 0 }
    }

    pub const STOCK: Self = Self { left: 0, right: 0, chest: 0, secondary: 0, detail: 0 };

    pub fn valid(self) -> bool {
        (self.left as usize) < SHOULDERS.len() && (self.right as usize) < SHOULDERS.len()
            && (self.chest as usize) < CHESTS.len() && self.secondary as usize <= MP_COLOR_COUNT
            && self.detail as usize <= MP_COLOR_COUNT
    }

    fn packed(self) -> [u8; 3] {
        if !self.valid() { return [0; 3]; }
        [self.left | self.right << 4, self.chest, self.secondary | self.detail << 4]
    }

    fn unpack(bytes: &[u8]) -> Option<Self> {
        let &[arms, chest, colors] = bytes else { return None };
        let a = Self { left: arms & 15, right: arms >> 4, chest,
            secondary: colors & 15, detail: colors >> 4 };
        a.valid().then_some(a)
    }
}

/// 6 selectable Spartan visor tints (`0 = Gold` classic Halo CE default).
pub const VISOR_COLOR_COUNT: usize = 6;
pub const VISOR_COLOR_NAMES: [&str; VISOR_COLOR_COUNT] = [
    "GOLD",
    "SILVER",
    "CYAN",
    "CRIMSON",
    "EMERALD",
    "COBALT",
];
/// Linear RGB base multipliers for visor CLUT/material tinting (`[R, G, B]` in `0..=255`).
pub const VISOR_COLOR_RGB: [[u8; 3]; VISOR_COLOR_COUNT] = [
    [255, 198, 56],  // 0: Gold (Halo CE classic)
    [224, 230, 238], // 1: Silver
    [60, 235, 255],  // 2: Cyan
    [238, 48, 48],   // 3: Crimson
    [64, 224, 96],   // 4: Emerald
    [52, 128, 255],  // 5: Cobalt
];
/// PSP `0xAABBGGRR` UI swatch colors for the Visor Color Picker.
pub const VISOR_COLOR_ABGR: [u32; VISOR_COLOR_COUNT] = [
    0xFF38_C6FF, // Gold
    0xFFEE_E6E0, // Silver
    0xFFFF_EB3C, // Cyan
    0xFF30_30EE, // Crimson
    0xFF60_E040, // Emerald
    0xFFFF_8034, // Cobalt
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

/// Valid ASCII characters in a saved player name (`A-Z`, `0-9`, `-`, `_`, space).
pub const PROFILE_CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_ ";

/// Returns true for canonical non-ASCII BMP characters permitted in player names
/// (Spanish/European accents, Cyrillic, Korean Hangul, Japanese Kana/Kanji, Chinese Hanzi).
pub const fn is_valid_unicode_profile_char(c: char) -> bool {
    let u = c as u32;
    matches!(
        u,
        0x00C0..=0x00D6
            | 0x00D8..=0x00F6
            | 0x00F8..=0x024F
            | 0x0400..=0x04FF
            | 0x1100..=0x11FF
            | 0x3040..=0x30FF
            | 0x3130..=0x318F
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xFF10..=0xFF19
            | 0xFF21..=0xFF3A
            | 0xFF41..=0xFF5A
            | 0xFF65..=0xFF9F
    )
}

/// Uppercase ASCII (`a-z`) and Latin-1 accented lowercase (`à-ö`, `ø-þ`) for crisp Halo UI consistency.
pub const fn uppercase_latin_char(c: char) -> char {
    let u = c as u32;
    if c.is_ascii_lowercase() {
        c.to_ascii_uppercase()
    } else if matches!(u, 0x00E0..=0x00F6 | 0x00F8..=0x00FE) {
        match char::from_u32(u - 0x20) {
            Some(up) => up,
            None => c,
        }
    } else {
        c
    }
}

/// Returns true for characters accepted on input before ASCII/Latin-1 uppercasing.
pub const fn is_valid_profile_char(c: char) -> bool {
    matches!(c, 'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | ' ')
        || is_valid_unicode_profile_char(c)
}

/// Returns true for canonical characters permitted on the wire and in `PROFILE.BIN`.
pub const fn is_canonical_profile_char(c: char) -> bool {
    matches!(c, 'A'..='Z' | '0'..='9' | '-' | '_' | ' ')
        || is_valid_unicode_profile_char(c)
}

/// Persistent player profile for Multiplayer (Local Practice FFA + Ad Hoc Lobby/Match).
/// Canonical representation: `name[..name_len]` is sanitized UTF-8 (ASCII uppercased), zero-padded after `name_len`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerProfile {
    pub name: [u8; PROFILE_NAME_MAX],
    pub name_len: u8,
    pub ffa_color: u8,
    /// Spartan helmet ID (`0 = Stock CE Mark V`, `1..=10 = custom Halo 3-inspired`).
    pub helmet: u8,
    /// Spartan visor tint (`0 = Gold`, `1..=5 = Silver/Cyan/Crimson/Emerald/Cobalt`).
    pub visor_color: u8,
    pub armor: Armor,
    /// Reach / Halo 3-style Service Tag: uppercase ASCII `A-Z0-9`, zero-padded, empty = no tag.
    pub service_tag: [u8; SERVICE_TAG_MAX],
}

/// Sanitize raw bytes into a canonical service tag: uppercase ASCII alphanumerics only
/// (spaces and punctuation dropped, i.e. trimmed), truncated to [`SERVICE_TAG_MAX`], zero-padded.
pub fn sanitize_service_tag(raw: &[u8]) -> [u8; SERVICE_TAG_MAX] {
    let mut out = [0u8; SERVICE_TAG_MAX];
    let mut n = 0;
    for &b in raw {
        if b == 0 { break; }
        let b = b.to_ascii_uppercase();
        if b.is_ascii_uppercase() || b.is_ascii_digit() {
            if n < SERVICE_TAG_MAX { out[n] = b; n += 1; }
        }
    }
    out
}

/// True when `tag` is already canonical (uppercase alnum prefix, then only zero padding).
fn service_tag_canonical(tag: &[u8]) -> bool {
    let len = tag.iter().position(|&b| b == 0).unwrap_or(tag.len());
    tag[..len].iter().all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && tag[len..].iter().all(|&b| b == 0)
}

impl PlayerProfile {
    pub const DEFAULT: Self = Self {
        name: *b"SPARTAN\0\0\0\0\0\0",
        name_len: 7,
        ffa_color: 0, // Red
        helmet: 0,    // Mark V
        visor_color: 0,
        armor: Armor::STOCK,
        service_tag: [0; SERVICE_TAG_MAX],
    };

    pub const GUEST_DEFAULT: Self = Self {
        name: *b"PLAYER 2\0\0\0\0\0",
        name_len: 8,
        ffa_color: 1, // Blue
        helmet: 0,    // Mark V
        visor_color: 0,
        armor: Armor::STOCK,
        service_tag: [0; SERVICE_TAG_MAX],
    };

    /// Return a copy of this profile with a sanitized helmet index (`0..HELMET_COUNT`).
    pub const fn with_helmet(mut self, helmet: u8) -> Self {
        self.helmet = helmet % (HELMET_COUNT as u8);
        self
    }

    /// Return a copy of this profile with a sanitized visor color index (`0..VISOR_COLOR_COUNT`).
    pub const fn with_visor(mut self, visor: u8) -> Self {
        self.visor_color = visor % (VISOR_COLOR_COUNT as u8);
        self
    }

    pub fn with_armor(mut self, armor: Armor) -> Self {
        self.armor = if armor.valid() { armor } else { Armor::STOCK };
        self
    }

    /// Return a copy with a sanitized service tag (uppercase alnum, max 4 chars; empty clears it).
    pub fn with_service_tag(mut self, raw: &[u8]) -> Self {
        self.service_tag = sanitize_service_tag(raw);
        self
    }

    /// Service tag as `&str` (empty when unset).
    pub fn service_tag_str(&self) -> &str {
        let len = self.service_tag.iter().position(|&b| b == 0).unwrap_or(SERVICE_TAG_MAX);
        core::str::from_utf8(&self.service_tag[..len]).unwrap_or("")
    }

    /// Number of service-tag characters (`0..=4`).
    pub fn service_tag_len(&self) -> usize {
        self.service_tag_str().len()
    }

    /// Validate user-entered name before committing (non-empty, fits in 12 UTF-8 bytes).
    pub fn is_valid_input(s: &str) -> bool {
        let trimmed = s.trim_matches(' ');
        !trimmed.is_empty()
            && trimmed.len() <= PROFILE_NAME_MAX
            && trimmed.chars().all(is_valid_profile_char)
    }

    /// Construct a sanitized profile from raw UTF-8 bytes (e.g. PSP XMB username, file, or network).
    pub fn from_bytes(raw: &[u8], ffa_color: u8) -> Self {
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        let slice = &raw[..end];
        let mut cleaned = [0u8; PROFILE_NAME_MAX];
        let mut n = 0usize;
        let mut started = false;

        let mut push_char = |ch: char| {
            let ch = uppercase_latin_char(ch);
            if !is_canonical_profile_char(ch) {
                return;
            }
            if ch == ' ' && !started {
                return;
            }
            started = true;
            let clen = ch.len_utf8();
            if n + clen <= PROFILE_NAME_MAX {
                let mut enc = [0u8; 4];
                let s = ch.encode_utf8(&mut enc);
                cleaned[n..n + clen].copy_from_slice(s.as_bytes());
                n += clen;
            }
        };

        // Walk valid UTF-8 chunks cleanly, skipping any malformed byte sequences.
        let mut rest = slice;
        while !rest.is_empty() {
            match core::str::from_utf8(rest) {
                Ok(valid) => {
                    for ch in valid.chars() {
                        push_char(ch);
                    }
                    break;
                }
                Err(err) => {
                    let good = err.valid_up_to();
                    if good > 0 {
                        if let Ok(valid) = core::str::from_utf8(&rest[..good]) {
                            for ch in valid.chars() {
                                push_char(ch);
                            }
                        }
                    }
                    let skip = err.error_len().unwrap_or(1);
                    rest = &rest[good + skip..];
                }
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
        Self { name: cleaned, name_len: n as u8, ffa_color: color, helmet: 0, visor_color: 0, armor: Armor::STOCK, service_tag: [0; SERVICE_TAG_MAX] }
    }

    pub fn from_str_with_color(s: &str, ffa_color: u8) -> Self {
        Self::from_bytes(s.as_bytes(), ffa_color)
    }

    pub fn as_str(&self) -> &str {
        let len = (self.name_len as usize).min(PROFILE_NAME_MAX);
        core::str::from_utf8(&self.name[..len]).unwrap_or("SPARTAN")
    }

    /// Fixed 18-byte wire layout: 13 zero-padded UTF-8 name bytes + `(color & 0x0F) | (len << 4)`
    /// + `(helmet & 0x0F) | ((visor_color & 0x0F) << 4)` followed by three packed armor bytes.
    pub fn to_wire(self) -> [u8; 18] {
        let mut out = [0u8; 18];
        let len = (self.name_len as usize).min(PROFILE_NAME_MAX);
        out[..len].copy_from_slice(&self.name[..len]);
        let color = self.ffa_color % (MP_COLOR_COUNT as u8);
        out[13] = (color & 0x0F) | ((len as u8) << 4);
        let helmet = self.helmet % (HELMET_COUNT as u8);
        let visor = self.visor_color % (VISOR_COLOR_COUNT as u8);
        out[14] = (helmet & 0x0F) | ((visor & 0x0F) << 4);
        out[15..18].copy_from_slice(&self.armor.packed());
        out
    }

    /// Strict wire decoder: rejects invalid length, color, helmet, visor, trailing garbage, or invalid UTF-8/chars.
    pub fn from_wire(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != 18 {
            return None;
        }
        let packed = bytes[14];
        let helmet = packed & 0x0F;
        let visor = packed >> 4;
        if helmet as usize >= HELMET_COUNT || visor as usize >= VISOR_COLOR_COUNT {
            return None;
        }
        let armor = Armor::unpack(&bytes[15..18])?;
        Self::from_wire_name_block(&bytes[..14], PROFILE_NAME_MAX)
            .map(|p| p.with_helmet(helmet).with_visor(visor).with_armor(armor))
    }

    /// Tagged wire layout (22 bytes): [`Self::to_wire`] (18 B) followed by 4 zero-padded
    /// uppercase `A-Z0-9` service-tag bytes.
    pub fn to_wire_tagged(self) -> [u8; PROFILE_WIRE_TAGGED_SIZE] {
        let mut out = [0u8; PROFILE_WIRE_TAGGED_SIZE];
        out[..18].copy_from_slice(&self.to_wire());
        out[18..].copy_from_slice(&sanitize_service_tag(&self.service_tag));
        out
    }

    /// Strict tagged wire decoder: requires exactly 22 bytes, a valid 18-byte profile, and a
    /// canonical service tag (uppercase alnum then zero padding; lowercase/punctuation/garbage rejected).
    pub fn from_wire_tagged(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != PROFILE_WIRE_TAGGED_SIZE { return None; }
        let tag = &bytes[18..];
        if !service_tag_canonical(tag) { return None; }
        let mut p = Self::from_wire(&bytes[..18])?;
        p.service_tag.copy_from_slice(tag);
        Some(p)
    }

    fn from_wire_name_block(bytes: &[u8], max_name: usize) -> Option<Self> {
        if bytes.len() < max_name + 1 {
            return None;
        }
        let meta = bytes[max_name];
        let color = meta & 0x0F;
        let len = (meta >> 4) as usize;
        if color as usize >= MP_COLOR_COUNT || len == 0 || len > max_name {
            return None;
        }
        for &b in &bytes[len..max_name] {
            if b != 0 {
                return None;
            }
        }
        let s = core::str::from_utf8(&bytes[..len]).ok()?;
        if s.starts_with(' ') || s.ends_with(' ') {
            return None;
        }
        if !s.chars().all(is_canonical_profile_char) {
            return None;
        }
        let mut name = [0u8; PROFILE_NAME_MAX];
        name[..len].copy_from_slice(&bytes[..len]);
        Some(Self { name, name_len: len as u8, ffa_color: color, helmet: 0, visor_color: 0, armor: Armor::STOCK, service_tag: [0; SERVICE_TAG_MAX] })
    }

    /// Encode to a 32-byte checksummed `PROFILE.BIN` file (v4).
    pub fn encode_file(self) -> [u8; PROFILE_FILE_SIZE] {
        self.encode_file_with_emblem(0)
    }

    /// V4 supports 13-byte callsigns and keeps emblem, helmet/visor, armor, and 4-byte service tag before the checksum.
    pub fn encode_file_with_emblem(self, emblem: u8) -> [u8; PROFILE_FILE_SIZE] {
        let mut out = [0u8; PROFILE_FILE_SIZE];
        out[0..4].copy_from_slice(&PROFILE_FILE_MAGIC);
        out[4] = PROFILE_FILE_VERSION;
        let wire = self.to_wire();
        out[5..19].copy_from_slice(&wire[..14]);
        out[19] = emblem % (PROFILE_EMBLEM_NAMES.len() as u8);
        out[20] = wire[14];
        out[21..24].copy_from_slice(&wire[15..18]);
        out[24..28].copy_from_slice(&sanitize_service_tag(&self.service_tag));
        let crc = fnv1a_32(&out[..28]);
        out[28..32].copy_from_slice(&crc.to_le_bytes());
        out
    }

    /// Decode and validate a legacy (v1/v2/v3) or current (v4) `PROFILE.BIN` file.
    pub fn decode_file(bytes: &[u8]) -> Option<Self> {
        Self::decode_file_with_emblem(bytes).map(|(p, _)| p)
    }

    /// Decode a v1, v2, v3, or v4 `PROFILE.BIN` file, returning `(profile, emblem)`.
    pub fn decode_file_with_emblem(bytes: &[u8]) -> Option<(Self, u8)> {
        if bytes.get(..4)? != PROFILE_FILE_MAGIC { return None; }
        let ver = *bytes.get(4)?;
        if ver == PROFILE_FILE_VERSION {
            if bytes.len() != PROFILE_FILE_SIZE { return None; }
            if fnv1a_32(&bytes[..28]).to_le_bytes() != bytes[28..] { return None; }
            let mut profile = Self::from_wire_name_block(&bytes[5..19], PROFILE_NAME_MAX)?;
            profile.armor = Armor::unpack(&bytes[21..24])?;
            if !service_tag_canonical(&bytes[24..28]) { return None; }
            profile.service_tag.copy_from_slice(&bytes[24..28]);
            let packed = bytes[20];
            profile.helmet = (packed & 0x0F) % (HELMET_COUNT as u8);
            profile.visor_color = (packed >> 4) % (VISOR_COLOR_COUNT as u8);
            let emblem = bytes[19] % (PROFILE_EMBLEM_NAMES.len() as u8);
            return Some((profile, emblem));
        }
        let end = match (ver, bytes.len()) {
            (1, 24) => 20,
            (2, PROFILE_FILE_V2_SIZE) => 23,
            (3, PROFILE_FILE_V3_SIZE) => 27,
            _ => return None,
        };
        if fnv1a_32(&bytes[..end]).to_le_bytes() != bytes[end..] { return None; }
        let mut profile = Self::from_wire_name_block(&bytes[5..18], 12)?;
        if end >= 23 { profile.armor = Armor::unpack(&bytes[20..23])?; }
        if end == 27 {
            if !service_tag_canonical(&bytes[23..27]) { return None; }
            profile.service_tag.copy_from_slice(&bytes[23..27]);
        }
        let packed = bytes[19];
        profile.helmet = (packed & 0x0F) % (HELMET_COUNT as u8);
        profile.visor_color = (packed >> 4) % (VISOR_COLOR_COUNT as u8);
        let emblem = bytes[18] % (PROFILE_EMBLEM_NAMES.len() as u8);
        Some((profile, emblem))
    }
}

impl Default for PlayerProfile {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Magic header for `ms0:/PSP/GAME/HALO/STATS.BIN` (persistent local career statistics).
pub const STATS_FILE_MAGIC: [u8; 4] = *b"HCS1";
pub const STATS_FILE_VERSION: u8 = 1;
pub const STATS_FILE_SIZE: usize = 64;
pub const CAREER_WEAPON_COUNT: usize = 8;

/// Short uppercase display names matching `WeaponKind` indices `0..8`.
pub const CAREER_WEAPON_NAMES: [&str; CAREER_WEAPON_COUNT] = [
    "ASSAULT RIFLE",
    "M6D PISTOL",
    "PLASMA RIFLE",
    "PLASMA PISTOL",
    "SNIPER RIFLE",
    "NEEDLER",
    "ROCKETS",
    "M90 SHOTGUN",
];

/// Locally persisted player career statistics shown in Player Profile (`STATS.BIN`, 64 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CareerStats {
    pub kills: u32,
    pub deaths: u32,
    pub wins: u32,
    pub matches: u32,
    pub best_spree: u16,
    pub weapon_kills: [u32; CAREER_WEAPON_COUNT],
}

impl CareerStats {
    pub const ZERO: Self = Self {
        kills: 0,
        deaths: 0,
        wins: 0,
        matches: 0,
        best_spree: 0,
        weapon_kills: [0; CAREER_WEAPON_COUNT],
    };

    /// Accumulate one finished match into lifetime career stats.
    pub fn record_match(
        &mut self,
        kills: u16,
        deaths: u16,
        won: bool,
        best_spree: u16,
        weapon_kills: &[u16; CAREER_WEAPON_COUNT],
    ) {
        self.kills = self.kills.saturating_add(kills as u32);
        self.deaths = self.deaths.saturating_add(deaths as u32);
        if won {
            self.wins = self.wins.saturating_add(1);
        }
        self.matches = self.matches.saturating_add(1);
        if best_spree > self.best_spree {
            self.best_spree = best_spree;
        }
        for i in 0..CAREER_WEAPON_COUNT {
            self.weapon_kills[i] = self.weapon_kills[i].saturating_add(weapon_kills[i] as u32);
        }
    }

    /// Return `(whole, hundredths)` K/D ratio (e.g., `15 kills / 10 deaths -> (1, 50)`).
    /// When `deaths == 0`, returns `(kills, 0)`.
    pub const fn kd_hundredths(&self) -> (u32, u32) {
        if self.deaths == 0 {
            (self.kills, 0)
        } else {
            let scaled = ((self.kills as u64) * 100) / (self.deaths as u64);
            ((scaled / 100) as u32, (scaled % 100) as u32)
        }
    }

    /// Return the player's most-used weapon by lifetime kills, or `"NONE"` if zero weapon kills recorded.
    pub fn favorite_weapon_name(&self) -> &'static str {
        let mut best_i = 0usize;
        let mut best_k = 0u32;
        for (i, &k) in self.weapon_kills.iter().enumerate() {
            if k > best_k {
                best_k = k;
                best_i = i;
            }
        }
        if best_k == 0 {
            "NONE"
        } else {
            CAREER_WEAPON_NAMES[best_i]
        }
    }

    /// Encode to fixed 64-byte checksummed `STATS.BIN`.
    pub fn encode_file(&self) -> [u8; STATS_FILE_SIZE] {
        let mut out = [0u8; STATS_FILE_SIZE];
        out[0..4].copy_from_slice(&STATS_FILE_MAGIC);
        out[4] = STATS_FILE_VERSION;
        out[6..8].copy_from_slice(&self.best_spree.to_le_bytes());
        out[8..12].copy_from_slice(&self.kills.to_le_bytes());
        out[12..16].copy_from_slice(&self.deaths.to_le_bytes());
        out[16..20].copy_from_slice(&self.wins.to_le_bytes());
        out[20..24].copy_from_slice(&self.matches.to_le_bytes());
        for i in 0..CAREER_WEAPON_COUNT {
            let off = 24 + i * 4;
            out[off..off + 4].copy_from_slice(&self.weapon_kills[i].to_le_bytes());
        }
        // Bytes 56..60 reserved (0); bytes 60..64 FNV-1a checksum.
        let crc = fnv1a_32(&out[0..60]);
        out[60..64].copy_from_slice(&crc.to_le_bytes());
        out
    }

    /// Decode and validate a 64-byte `STATS.BIN` buffer.
    pub fn decode_file(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < STATS_FILE_SIZE {
            return None;
        }
        if bytes[0..4] != STATS_FILE_MAGIC || bytes[4] != STATS_FILE_VERSION {
            return None;
        }
        let expected = u32::from_le_bytes([bytes[60], bytes[61], bytes[62], bytes[63]]);
        if fnv1a_32(&bytes[0..60]) != expected {
            return None;
        }
        let u32_le = |off: usize| u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
        let mut weapon_kills = [0u32; CAREER_WEAPON_COUNT];
        for i in 0..CAREER_WEAPON_COUNT {
            weapon_kills[i] = u32_le(24 + i * 4);
        }
        Some(Self {
            kills: u32_le(8),
            deaths: u32_le(12),
            wins: u32_le(16),
            matches: u32_le(20),
            best_spree: u16::from_le_bytes([bytes[6], bytes[7]]),
            weapon_kills,
        })
    }
}

impl Default for CareerStats {
    fn default() -> Self {
        Self::ZERO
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

        // Multilingual UTF-8 names (Spanish accents, Korean, Japanese, Chinese) round-trip cleanly.
        for (input, expected) in [
            ("José Peña", "JOSÉ PEÑA"),
            ("스파르탄", "스파르탄"),
            ("マスター", "マスター"),
            ("士官長117", "士官長117"),
            ("스파르탄117", "스파르탄1"), // cleanly truncated at 13-byte UTF-8 boundary
        ] {
            let prof = PlayerProfile::from_str_with_color(input, 2);
            assert_eq!(prof.as_str(), expected);
            let w = prof.to_wire();
            assert_eq!(PlayerProfile::from_wire(&w), Some(prof));
            let f = prof.encode_file();
            assert_eq!(PlayerProfile::decode_file(&f), Some(prof));
        }

        // Helmet + visor selection round-trip cleanly through wire (18B) & PROFILE.BIN (v4, byte 20).
        for h in 0..(HELMET_COUNT as u8) {
            let v = h % (VISOR_COLOR_COUNT as u8);
            let prof = PlayerProfile::from_bytes(b"NOBLE SIX", 3).with_helmet(h).with_visor(v);
            assert_eq!(prof.helmet, h);
            assert_eq!(prof.visor_color, v);
            let w = prof.to_wire();
            assert_eq!(w.len(), 18);
            assert_eq!(PlayerProfile::from_wire(&w), Some(prof));
            let f = prof.encode_file_with_emblem(4);
            assert_eq!(PlayerProfile::decode_file_with_emblem(&f), Some((prof, 4)));
        }
        // Invalid helmet or visor id on the wire is rejected.
        let mut bad_w = p.to_wire();
        bad_w[14] = HELMET_COUNT as u8;
        assert_eq!(PlayerProfile::from_wire(&bad_w), None);
        bad_w[14] = (VISOR_COLOR_COUNT as u8) << 4;
        assert_eq!(PlayerProfile::from_wire(&bad_w), None);
    }

    #[test]
    fn mixed_armor_persists_and_old_profiles_default_to_stock() {
        let a = Armor { left: 8, right: 3, chest: 9, secondary: 8, detail: 4 };
        let p = PlayerProfile::DEFAULT.with_helmet(10).with_visor(3).with_armor(a);
        let f = p.encode_file_with_emblem(2);
        assert_eq!(PlayerProfile::decode_file_with_emblem(&f), Some((p, 2)));
        assert!(PlayerProfile::decode_file(&f[..24]).is_none());
        // Legacy v1 (24B) file with 12-byte name block decodes cleanly.
        let mut old = [0; 24];
        old[0..4].copy_from_slice(&PROFILE_FILE_MAGIC);
        old[4] = 1;
        old[5..17].copy_from_slice(&f[5..17]);
        old[17] = f[18]; // meta byte at offset 12 inside name block
        old[18] = f[19]; // emblem
        old[19] = 0x32;
        let hash = fnv1a_32(&old[..20]);
        old[20..].copy_from_slice(&hash.to_le_bytes());
        assert_eq!(PlayerProfile::decode_file_with_emblem(&old), Some((PlayerProfile::DEFAULT.with_helmet(2).with_visor(3), 2)));
        for i in 15..18 {
            let mut wire = p.to_wire();
            wire[i] = 255;
            assert!(PlayerProfile::from_wire(&wire).is_none());
        }
    }

    #[test]
    fn service_tag_sanitizes() {
        assert_eq!(sanitize_service_tag(b"117"), *b"117\0");
        assert_eq!(sanitize_service_tag(b"s06"), *b"S06\0");
        assert_eq!(sanitize_service_tag(b"  d-o c! "), *b"DOC\0");
        assert_eq!(sanitize_service_tag(b"abcdefgh"), *b"ABCD");
        assert_eq!(sanitize_service_tag(b"!!  "), [0; 4]);
        assert_eq!(sanitize_service_tag(b""), [0; 4]);
        assert_eq!(sanitize_service_tag(b"AB\0CD"), *b"AB\0\0");
        assert_eq!(sanitize_service_tag("é1".as_bytes()), *b"1\0\0\0");
        let p = PlayerProfile::DEFAULT.with_service_tag(b"doc");
        assert_eq!(p.service_tag_str(), "DOC");
        assert_eq!(p.service_tag_len(), 3);
        assert_eq!(PlayerProfile::DEFAULT.service_tag_str(), "");
        assert_eq!(PlayerProfile::DEFAULT.service_tag_len(), 0);
        assert_eq!(p.with_service_tag(b"").service_tag_len(), 0);
        // Name sanitization is unaffected and from_bytes starts without a tag.
        assert_eq!(PlayerProfile::from_bytes(b"alex", 1).service_tag_len(), 0);
    }

    #[test]
    fn service_tag_profile_bin_round_trip_and_old_files_decode() {
        let a = Armor { left: 2, right: 3, chest: 4, secondary: 1, detail: 2 };
        let p = PlayerProfile::from_bytes(b"NOBLE SIX 117", 3)
            .with_helmet(4).with_visor(2).with_armor(a).with_service_tag(b"s06");
        assert_eq!(p.as_str(), "NOBLE SIX 117");
        let f = p.encode_file_with_emblem(5);
        assert_eq!(f.len(), PROFILE_FILE_SIZE);
        assert_eq!(f[4], 4);
        assert_eq!(&f[24..28], b"S06\0");
        assert_eq!(PlayerProfile::decode_file_with_emblem(&f), Some((p, 5)));
        // Corrupt tag byte -> checksum fails; non-canonical tag with valid checksum rejected.
        let mut bad = f;
        bad[25] ^= 1;
        assert_eq!(PlayerProfile::decode_file(&bad), None);
        let mut lower = f;
        lower[24] = b's';
        let crc = fnv1a_32(&lower[..28]);
        lower[28..].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(PlayerProfile::decode_file(&lower), None);
        // Empty tag round-trips.
        let e = p.with_service_tag(b"");
        assert_eq!(PlayerProfile::decode_file_with_emblem(&e.encode_file_with_emblem(1)), Some((e, 1)));
        // Build a 12-byte-name legacy v3 (31 B) file and confirm it decodes cleanly.
        let p12 = PlayerProfile::from_bytes(b"NOBLE SIX", 3)
            .with_helmet(4).with_visor(2).with_armor(a).with_service_tag(b"s06");
        let f12 = p12.encode_file_with_emblem(5);
        let mut v3 = [0u8; 31];
        v3[0..4].copy_from_slice(&PROFILE_FILE_MAGIC);
        v3[4] = 3;
        v3[5..17].copy_from_slice(&f12[5..17]);
        v3[17] = f12[18]; // meta
        v3[18] = f12[19]; // emblem
        v3[19] = f12[20]; // helmet/visor
        v3[20..23].copy_from_slice(&f12[21..24]); // armor
        v3[23..27].copy_from_slice(&f12[24..28]); // service tag
        let h3 = fnv1a_32(&v3[..27]);
        v3[27..].copy_from_slice(&h3.to_le_bytes());
        assert_eq!(PlayerProfile::decode_file_with_emblem(&v3), Some((p12, 5)));
        // Legacy v2 (27 B) file: decodes, empty tag, armor preserved.
        let mut v2 = [0u8; 27];
        v2[..23].copy_from_slice(&v3[..23]);
        v2[4] = 2;
        let h = fnv1a_32(&v2[..23]);
        v2[23..].copy_from_slice(&h.to_le_bytes());
        let (d2, emb) = PlayerProfile::decode_file_with_emblem(&v2).unwrap();
        assert_eq!(emb, 5);
        assert_eq!(d2, p12.with_service_tag(b""));
        assert_eq!(d2.service_tag_len(), 0);
        // Legacy v1 (24 B) file: decodes with empty tag.
        let mut v1 = [0u8; 24];
        v1[..20].copy_from_slice(&v3[..20]);
        v1[4] = 1;
        let h = fnv1a_32(&v1[..20]);
        v1[20..].copy_from_slice(&h.to_le_bytes());
        let (d1, _) = PlayerProfile::decode_file_with_emblem(&v1).unwrap();
        assert_eq!(d1.service_tag_len(), 0);
        // Wrong sizes for a version are rejected.
        assert_eq!(PlayerProfile::decode_file(&f[..27]), None);
        assert_eq!(PlayerProfile::decode_file(&v2[..24]), None);
    }

    #[test]
    fn service_tag_wire_round_trip_and_invalid_rejected() {
        let p = PlayerProfile::from_bytes(b"ALEX", 2).with_helmet(3).with_service_tag(b"117");
        let w = p.to_wire_tagged();
        assert_eq!(w.len(), 22);
        assert_eq!(&w[..18], &p.to_wire());
        assert_eq!(&w[18..], b"117\0");
        assert_eq!(PlayerProfile::from_wire_tagged(&w), Some(p));
        // Empty tag round-trips; 18-byte wire unchanged and rejects as tagged.
        let e = p.with_service_tag(b"");
        assert_eq!(PlayerProfile::from_wire_tagged(&e.to_wire_tagged()), Some(e));
        assert_eq!(PlayerProfile::from_wire_tagged(&p.to_wire()), None);
        assert_eq!(PlayerProfile::from_wire(&p.to_wire()).unwrap().service_tag_len(), 0);
        // Invalid: lowercase, punctuation, garbage after padding, wrong length, bad base profile.
        for bad_tag in [*b"s06\0", *b"S 6\0", [b'S', 0, b'6', 0], [0xFF; 4], *b"AB-C"] {
            let mut b = w;
            b[18..].copy_from_slice(&bad_tag);
            assert_eq!(PlayerProfile::from_wire_tagged(&b), None, "{bad_tag:?}");
        }
        assert_eq!(PlayerProfile::from_wire_tagged(&w[..21]), None);
        let mut long = [0u8; 23];
        long[..22].copy_from_slice(&w);
        assert_eq!(PlayerProfile::from_wire_tagged(&long), None);
        let mut bad_base = w;
        bad_base[14] = HELMET_COUNT as u8;
        assert_eq!(PlayerProfile::from_wire_tagged(&bad_base), None);
    }

    #[test]
    fn career_stats_round_trip_and_queries() {
        let mut st = CareerStats::ZERO;
        assert_eq!(st.favorite_weapon_name(), "NONE");
        assert_eq!(st.kd_hundredths(), (0, 0));
        let mut wk = [0u16; CAREER_WEAPON_COUNT];
        wk[1] = 12; // M6D Pistol
        wk[7] = 5;  // M90 Shotgun
        st.record_match(17, 10, true, 7, &wk);
        assert_eq!(st.kd_hundredths(), (1, 70));
        assert_eq!(st.favorite_weapon_name(), "M6D PISTOL");
        assert_eq!(st.wins, 1);
        assert_eq!(st.matches, 1);
        assert_eq!(st.best_spree, 7);
        let bytes = st.encode_file();
        assert_eq!(CareerStats::decode_file(&bytes), Some(st));
        let mut corrupted = bytes;
        corrupted[10] ^= 0xFF;
        assert_eq!(CareerStats::decode_file(&corrupted), None);
    }
}
