//! Extensible Data-Driven Halo CE Campaign Mission Registry (`#![no_std]`, zero `alloc`).
//!
//! Adding any new Halo CE mission (`a50`..`d40`) requires zero changes to `halo-psp` or `halo-menu`:
//! cook its packs into `ms0:/PSP/GAME/HALO/packs/<code>/` via `halo-cook` and Mission Select
//! automatically discovers and launches it using this table.

use crate::ViewConfig;

pub const CAMPAIGN_MISSION_COUNT: usize = 10;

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
