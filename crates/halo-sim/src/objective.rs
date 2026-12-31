//! Authoritative Wave 3 Objective Modes: Capture the Flag (CTF) & King of the Hill (KotH).
//! Uses 100% retail Xbox Halo CE `scnr.netgame_flags` flag bases (`type=0`) and hill zones
//! (`type=8`) across all 6 multiplayer maps (`Blood Gulch`, `Battle Creek`, `Hang 'Em High`,
//! `Chill Out`, `Wizard`, `Damnation`), with authentic Halo CE Jeff Steitzer announcer audio.

use crate::collision::{self, CollisionWorld};
use crate::{sqrtf_approx, World, MAX_BIPEDS};
use halo_net::play::objective::{
    ObjectiveState, WireFlag, FLAG_AT_BASE, FLAG_CARRIED, FLAG_DROPPED, HILL_CONTESTED,
    HILL_NEUTRAL,
};
use halo_net::play::MAX_PLAYERS;
use pack_format::campaign::{
    MpMode, BATTLE_CREEK_MISSION_ID, BLOOD_GULCH_MISSION_ID, CHILL_OUT_MISSION_ID,
    DAMNATION_MISSION_ID, HANG_EM_HIGH_MISSION_ID, SIDEWINDER_MISSION_ID, WIZARD_MISSION_ID,
};
use pack_format::SoundId;

/// 30 seconds (`900` ticks @ 30 Hz) before a dropped CTF flag auto-returns to base.
pub const CTF_DROP_RESET_TICKS: u16 = 900;
/// 60 seconds (`1800` ticks @ 30 Hz) before the active King of the Hill zone rotates.
pub const KOTH_HILL_MOVE_TICKS: u16 = 1800;
/// 40 seconds (`1200` ticks @ 30 Hz) before an untouched dropped Oddball skull resets (`game_engine_oddball.c`).
pub const ODDBALL_DROP_RESET_TICKS: u16 = 1200;

/// Objective HUD banner event IDs (`0` = none).
pub const OBJ_BANNER_NONE: u8 = 0;
pub const OBJ_BANNER_RED_TAKEN: u8 = 1;
pub const OBJ_BANNER_BLUE_TAKEN: u8 = 2;
pub const OBJ_BANNER_RED_DROPPED: u8 = 3;
pub const OBJ_BANNER_BLUE_DROPPED: u8 = 4;
pub const OBJ_BANNER_RED_RETURNED: u8 = 5;
pub const OBJ_BANNER_BLUE_RETURNED: u8 = 6;
pub const OBJ_BANNER_RED_SCORED: u8 = 7;
pub const OBJ_BANNER_BLUE_SCORED: u8 = 8;
pub const OBJ_BANNER_HILL_CONTROLLED: u8 = 9;
pub const OBJ_BANNER_HILL_CONTESTED: u8 = 10;
pub const OBJ_BANNER_HILL_MOVED: u8 = 11;
pub const OBJ_BANNER_YOU_HAVE_BLUE_FLAG: u8 = 12;
pub const OBJ_BANNER_YOU_HAVE_RED_FLAG: u8 = 13;
pub const OBJ_BANNER_FLAG_MUST_BE_AT_BASE: u8 = 14;
pub const OBJ_BANNER_PLAY_BALL: u8 = 15;
pub const OBJ_BANNER_YOU_HAVE_BALL: u8 = 16;
pub const OBJ_BANNER_BALL_TAKEN: u8 = 17;
pub const OBJ_BANNER_BALL_DROPPED: u8 = 18;
pub const OBJ_BANNER_BALL_RESET: u8 = 19;
pub const OBJ_BANNER_RED_HAS_BALL: u8 = 20;
pub const OBJ_BANNER_BLUE_HAS_BALL: u8 = 21;

pub const fn objective_banner_text(id: u8) -> &'static str {
    match id {
        OBJ_BANNER_RED_TAKEN => "RED TEAM HAS THE FLAG!",
        OBJ_BANNER_BLUE_TAKEN => "BLUE TEAM HAS THE FLAG!",
        OBJ_BANNER_RED_DROPPED => "RED FLAG DROPPED",
        OBJ_BANNER_BLUE_DROPPED => "BLUE FLAG DROPPED",
        OBJ_BANNER_RED_RETURNED => "RED FLAG RETURNED",
        OBJ_BANNER_BLUE_RETURNED => "BLUE FLAG RETURNED",
        OBJ_BANNER_RED_SCORED => "RED TEAM SCORED!",
        OBJ_BANNER_BLUE_SCORED => "BLUE TEAM SCORED!",
        OBJ_BANNER_HILL_CONTROLLED => "HILL CONTROLLED",
        OBJ_BANNER_HILL_CONTESTED => "HILL CONTESTED!",
        OBJ_BANNER_HILL_MOVED => "HILL MOVED!",
        OBJ_BANNER_YOU_HAVE_BLUE_FLAG => "YOU HAVE THE BLUE FLAG!",
        OBJ_BANNER_YOU_HAVE_RED_FLAG => "YOU HAVE THE RED FLAG!",
        OBJ_BANNER_FLAG_MUST_BE_AT_BASE => "YOUR FLAG MUST BE AT BASE TO SCORE!",
        OBJ_BANNER_PLAY_BALL => "PLAY BALL!",
        OBJ_BANNER_YOU_HAVE_BALL => "YOU HAVE THE ODDBALL!",
        OBJ_BANNER_BALL_TAKEN => "ODDBALL TAKEN!",
        OBJ_BANNER_BALL_DROPPED => "ODDBALL DROPPED",
        OBJ_BANNER_BALL_RESET => "ODDBALL RESET!",
        OBJ_BANNER_RED_HAS_BALL => "RED TEAM HAS THE BALL!",
        OBJ_BANNER_BLUE_HAS_BALL => "BLUE TEAM HAS THE BALL!",
        _ => "",
    }
}

/// Exact retail Xbox `scnr.netgame_flags` (`type=0`) CTF Red (`[0]`) & Blue (`[1]`) flag bases.
pub const fn ctf_flag_bases(mission_id: u8) -> [[f32; 3]; 2] {
    match mission_id {
        BLOOD_GULCH_MISSION_ID => [[95.69, -159.45, -0.10], [40.24, -79.12, -0.10]],
        BATTLE_CREEK_MISSION_ID => [[29.06, 13.73, -0.10], [-0.86, 13.76, -0.01]],
        HANG_EM_HIGH_MISSION_ID => [[13.05, 9.03, -3.36], [32.66, -16.50, -1.70]],
        CHILL_OUT_MISSION_ID => [[7.49, -4.49, 2.50], [-7.51, 9.75, 0.10]],
        WIZARD_MISSION_ID => [[-9.25, 9.33, -2.60], [9.18, -9.18, -2.60]],
        DAMNATION_MISSION_ID => [[9.69, -13.34, 6.80], [-12.18, 14.98, -0.20]],
        SIDEWINDER_MISSION_ID => [[-32.04, -42.07, -3.70], [30.35, -46.11, -3.70]],
        _ => [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
    }
}

/// Exact retail Xbox `scnr.netgame_flags` (`type=2`) Oddball skull spawn locations across all 7 MP maps.
pub const fn oddball_spawns(mission_id: u8) -> &'static [[f32; 3]] {
    const BG: [[f32; 3]; 6] = [
        [47.04, -111.40, 1.57],
        [73.37, -103.29, 4.09],
        [92.86, -118.51, 3.32],
        [62.60, -167.85, 4.06],
        [45.31, -151.12, 4.17],
        [40.16, -86.58, 0.18],
    ];
    const BC: [[f32; 3]; 6] = [
        [19.76, 13.75, -0.22],
        [7.51, 13.89, -0.22],
        [15.32, 5.17, 3.55],
        [14.10, 21.03, 2.86],
        [-1.07, 13.79, 0.84],
        [29.06, 13.80, 0.84],
    ];
    const HH: [[f32; 3]; 5] = [
        [20.99, -0.95, -4.46],
        [12.92, -2.51, -7.95],
        [28.02, -2.48, -7.95],
        [24.65, 11.65, -7.01],
        [20.63, -19.32, -7.01],
    ];
    const CO: [[f32; 3]; 6] = [
        [7.58, -0.49, 2.38],
        [3.10, -0.50, 2.38],
        [-7.56, 5.09, 0.50],
        [-4.38, 8.28, 0.50],
        [5.03, 12.18, 1.95],
        [8.21, 9.31, 1.00],
    ];
    const WZ: [[f32; 3]; 5] = [
        [1.03, -0.09, -2.30],
        [-5.26, 5.29, -4.50],
        [-5.22, -5.26, -4.50],
        [5.25, -5.21, -4.50],
        [5.17, 5.18, -4.50],
    ];
    const DM: [[f32; 3]; 6] = [
        [-9.87, 1.44, -0.20],
        [3.86, 2.71, 3.40],
        [-5.71, 12.58, 3.40],
        [-10.48, -5.91, 3.01],
        [-1.99, -7.31, 3.40],
        [6.09, -0.07, 3.40],
    ];
    const SW: [[f32; 3]; 6] = [
        [-0.60, -5.89, 0.16],
        [4.89, -42.82, -3.84],
        [-6.53, -42.81, -3.84],
        [38.81, 30.44, 0.16],
        [-40.66, 32.21, 0.16],
        [1.86, 54.62, -2.80],
    ];
    match mission_id {
        BLOOD_GULCH_MISSION_ID => &BG,
        BATTLE_CREEK_MISSION_ID => &BC,
        HANG_EM_HIGH_MISSION_ID => &HH,
        CHILL_OUT_MISSION_ID => &CO,
        WIZARD_MISSION_ID => &WZ,
        DAMNATION_MISSION_ID => &DM,
        SIDEWINDER_MISSION_ID => &SW,
        _ => &BG,
    }
}

/// Exact retail Xbox Halo CE `scnr.netgame_flags` (`type=8`) King of the Hill convex-hull zone.
/// Every hill in `koth_hills()` is verified on cooked `bsp0.hpak` to have solid floor support
/// and 100% navmesh/ramp/ladder/teleporter reachability from spawns, with `nav_target` guaranteed
/// to sit on solid walkable floor (avoiding base skylight / drop-shaft / pillar holes).
#[derive(Clone, Copy, Debug)]
pub struct KothHill {
    /// Bounding-box center (used for HUD waypoint arrow & UI helpers).
    pub center: [f32; 3],
    /// Verified BFS-reachable solid walkable floor coordinate inside the hill (for AI navigation).
    pub nav_target: [f32; 3],
    pub min_z: f32,
    pub max_z: f32,
    /// Bounding radius (wu) from `center` to farthest hull corner.
    pub radius: f32,
    /// Exact retail 2D convex-hull perimeter vertices (CCW order, retail world Z per corner).
    pub pts: &'static [[f32; 3]],
}

impl KothHill {
    /// Exact 2D CCW convex-hull interior test (`margin > 0` expands slightly; `margin < 0` insets).
    #[inline]
    pub fn contains_point_2d(&self, x: f32, y: f32, margin: f32) -> bool {
        let n = self.pts.len();
        if n < 3 {
            let dx = x - self.center[0];
            let dy = y - self.center[1];
            let r = (self.radius + margin).max(0.2);
            return dx * dx + dy * dy <= r * r;
        }
        for i in 0..n {
            let a = self.pts[i];
            let b = self.pts[(i + 1) % n];
            let ex = b[0] - a[0];
            let ey = b[1] - a[1];
            let cross = ex * (y - a[1]) - ey * (x - a[0]);
            if margin != 0.0 {
                let elen = sqrtf_approx(ex * ex + ey * ey).max(1e-4);
                if cross < -margin * elen {
                    return false;
                }
            } else if cross < -1e-4 {
                return false;
            }
        }
        true
    }

    /// Exact Halo CE `player_inside_hill` (`game_engine_king.c:922-957`): tests biped torso center
    /// (`pos.z + 0.35`) against `[min_z - 0.15, max_z + 1.05]` and the exact 2D convex hull.
    #[inline]
    pub fn contains_point(&self, pos: [f32; 3]) -> bool {
        let z_mid = pos[2] + 0.35;
        if z_mid < self.min_z - 0.15 || z_mid > self.max_z + 1.05 {
            return false;
        }
        self.contains_point_2d(pos[0], pos[1], 0.08)
    }
}

/// Exact retail Xbox `scnr.netgame_flags` (`type=8`) reachable King of the Hill polygons across all 6 MP maps.
pub const fn koth_hills(mission_id: u8) -> &'static [KothHill] {
    const BG: [KothHill; 6] = [
        // [0] Retail Hill[0]: Center Canyon
        KothHill {
            center: [67.10, -119.78, 0.43],
            nav_target: [68.35, -119.79, 0.09],
            min_z: -0.01,
            max_z: 0.87,
            radius: 2.77,
            pts: &[
                [64.81, -120.95, 0.17], [67.29, -122.41, 0.21], [68.91, -121.85, -0.01], [69.52, -120.59, 0.04],
                [69.51, -118.65, 0.13], [68.52, -117.41, 0.26], [66.71, -117.15, 0.87], [64.68, -119.12, 0.12],
            ],
        },
        // [1] Retail Hill[5]: Red Base Roof (nav_target sits on solid roof deck beside skylight drop-hole!)
        KothHill {
            center: [95.55, -159.11, 1.70],
            nav_target: [95.43, -157.45, 1.70],
            min_z: 1.70,
            max_z: 1.70,
            radius: 2.76,
            pts: &[
                [93.27, -158.72, 1.70], [93.44, -160.70, 1.70], [94.10, -161.46, 1.70], [96.94, -161.47, 1.70],
                [97.83, -160.42, 1.70], [97.57, -158.15, 1.70], [96.55, -156.76, 1.70], [94.27, -156.88, 1.70],
            ],
        },
        // [2] Retail Hill[6]: Blue Base Roof (nav_target sits on solid roof deck beside skylight drop-hole!)
        KothHill {
            center: [40.10, -79.42, 1.71],
            nav_target: [40.13, -77.66, 1.70],
            min_z: 1.71,
            max_z: 1.71,
            radius: 2.67,
            pts: &[
                [37.80, -80.11, 1.71], [39.05, -81.75, 1.71], [41.07, -81.75, 1.71], [42.40, -80.10, 1.71],
                [42.40, -78.05, 1.71], [40.91, -77.11, 1.71], [39.34, -77.08, 1.71], [37.85, -78.12, 1.71],
            ],
        },
        // [3] Retail Hill[1]: Blue Ridge Cave
        KothHill {
            center: [70.26, -88.07, 5.58],
            nav_target: [70.24, -88.03, 5.68],
            min_z: 5.36,
            max_z: 5.79,
            radius: 2.15,
            pts: &[
                [68.48, -89.26, 5.48], [69.55, -89.87, 5.36], [70.48, -89.50, 5.48], [71.87, -87.80, 5.72],
                [72.05, -87.31, 5.79], [71.20, -86.27, 5.75], [70.31, -86.29, 5.76], [68.57, -88.30, 5.63],
            ],
        },
        // [4] Retail Hill[4]: Red Ridge
        KothHill {
            center: [62.03, -179.44, 4.51],
            nav_target: [62.63, -179.39, 4.43],
            min_z: 4.22,
            max_z: 4.81,
            radius: 2.18,
            pts: &[
                [60.20, -179.08, 4.73], [60.78, -180.52, 4.81], [62.37, -181.43, 4.69], [63.86, -180.64, 4.53],
                [63.87, -178.99, 4.22], [62.52, -177.45, 4.25], [60.91, -177.60, 4.51],
            ],
        },
        // [5] Retail Hill[12]: East Cave Overlook
        KothHill {
            center: [99.75, -111.62, 4.25],
            nav_target: [99.72, -111.29, 4.34],
            min_z: 4.14,
            max_z: 4.36,
            radius: 2.38,
            pts: &[
                [97.54, -111.16, 4.24], [98.07, -113.29, 4.19], [98.77, -113.79, 4.15], [100.23, -113.83, 4.14],
                [101.78, -112.81, 4.27], [101.97, -111.37, 4.26], [100.55, -109.63, 4.36], [99.17, -109.41, 4.33],
            ],
        },
    ];
    const BC: [KothHill; 6] = [
        // [0] Retail Hill[0]: Center Creek Bridge
        KothHill {
            center: [14.00, 14.31, -0.56],
            nav_target: [14.14, 14.58, -0.91],
            min_z: -0.91,
            max_z: -0.22,
            radius: 3.13,
            pts: &[
                [11.58, 14.12, -0.22], [11.77, 12.90, -0.22], [12.85, 12.47, -0.69], [14.49, 12.33, -0.91],
                [15.65, 12.65, -0.22], [16.14, 13.81, -0.22], [16.43, 16.29, -0.22], [12.16, 14.98, -0.22],
            ],
        },
        // [1] Retail Hill[2]: Red Front Courtyard
        KothHill {
            center: [19.67, 13.79, -0.22],
            nav_target: [19.11, 14.67, -0.22],
            min_z: -0.22,
            max_z: -0.22,
            radius: 2.20,
            pts: &[
                [18.60, 13.11, -0.22], [19.69, 12.23, -0.22], [20.57, 11.81, -0.22], [20.73, 13.72, -0.22],
                [20.65, 15.76, -0.22], [19.67, 15.20, -0.22], [18.61, 14.30, -0.22],
            ],
        },
        // [2] Retail Hill[3]: Blue Front Courtyard
        KothHill {
            center: [7.58, 13.77, -0.22],
            nav_target: [7.62, 14.06, -0.22],
            min_z: -0.22,
            max_z: -0.22,
            radius: 2.30,
            pts: &[
                [6.72, 13.84, -0.22], [6.84, 11.59, -0.22], [7.92, 12.61, -0.22],
                [8.44, 13.85, -0.22], [7.86, 15.10, -0.22], [6.91, 15.95, -0.22],
            ],
        },
        // [3] Retail Hill[5]: South Rock Arch
        KothHill {
            center: [18.39, 9.10, -0.21],
            nav_target: [19.31, 9.43, -0.22],
            min_z: -0.22,
            max_z: -0.20,
            radius: 2.66,
            pts: &[
                [16.74, 8.78, -0.22], [16.90, 7.11, -0.22], [17.60, 6.57, -0.22], [18.57, 6.67, -0.22],
                [20.02, 8.80, -0.22], [20.04, 11.01, -0.22], [18.51, 11.64, -0.22], [17.29, 10.38, -0.20],
            ],
        },
        // [4] Retail Hill[1]: Rear Red Canyon
        KothHill {
            center: [33.04, 13.88, -0.22],
            nav_target: [32.42, 13.58, -0.22],
            min_z: -0.22,
            max_z: -0.22,
            radius: 3.21,
            pts: &[
                [31.80, 10.92, -0.22], [33.80, 11.84, -0.22], [34.29, 14.09, -0.22],
                [33.76, 16.11, -0.22], [31.91, 16.84, -0.22],
            ],
        },
        // [5] Retail Hill[6]: Rear Blue Canyon
        KothHill {
            center: [-4.94, 13.69, -0.22],
            nav_target: [-4.92, 13.66, -0.22],
            min_z: -0.22,
            max_z: -0.22,
            radius: 2.67,
            pts: &[
                [-6.42, 13.89, -0.22], [-5.61, 11.97, -0.22], [-3.46, 11.47, -0.22],
                [-3.61, 15.92, -0.22], [-5.58, 15.65, -0.22],
            ],
        },
    ];
    const HH: [KothHill; 6] = [
        // [0] Retail Hill[13]: Main Ground Tombstone Courtyard (100% foot-walkable — replaces unreachable arch Hill[0]!)
        KothHill {
            center: [32.09, 11.37, -7.95],
            nav_target: [31.47, 11.81, -7.95],
            min_z: -7.95,
            max_z: -7.95,
            radius: 5.23,
            pts: &[
                [28.73, 10.93, -7.95], [29.20, 7.68, -7.95], [33.67, 7.36, -7.95],
                [35.31, 7.47, -7.95], [35.45, 15.37, -7.95], [28.93, 15.28, -7.95],
            ],
        },
        // [1] Retail Hill[6]: Red Lower Courtyard
        KothHill {
            center: [8.56, 12.14, -6.43],
            nav_target: [9.10, 12.07, -6.44],
            min_z: -6.43,
            max_z: -6.43,
            radius: 3.76,
            pts: &[
                [6.65, 9.16, -6.43], [10.24, 8.89, -6.43], [10.47, 15.38, -6.43], [6.68, 15.22, -6.43],
            ],
        },
        // [2] Retail Hill[1]: Blue Trench Terrace
        KothHill {
            center: [30.00, -20.16, -3.91],
            nav_target: [29.60, -21.43, -3.91],
            min_z: -3.91,
            max_z: -3.91,
            radius: 3.27,
            pts: &[
                [27.59, -18.00, -3.91], [27.61, -22.37, -3.91], [32.29, -22.29, -3.91], [32.40, -17.95, -3.91],
            ],
        },
        // [3] Retail Hill[12]: West Lower Courtyard
        KothHill {
            center: [8.46, -2.85, -6.43],
            nav_target: [7.76, -2.05, -6.44],
            min_z: -6.44,
            max_z: -6.43,
            radius: 2.86,
            pts: &[
                [6.56, -0.72, -6.43], [6.66, -4.83, -6.43], [10.31, -4.98, -6.44], [10.36, -0.83, -6.43],
            ],
        },
        // [4] Retail Hill[2]: East Catwalk
        KothHill {
            center: [33.03, -3.29, -3.91],
            nav_target: [33.51, -3.21, -3.91],
            min_z: -3.92,
            max_z: -3.91,
            radius: 4.28,
            pts: &[
                [31.73, -7.37, -3.91], [34.29, -7.36, -3.91], [34.33, 0.72, -3.92], [31.73, 0.78, -3.91],
            ],
        },
        // [5] Retail Hill[5]: Red Base Balcony
        KothHill {
            center: [15.01, 9.55, -3.36],
            nav_target: [14.75, 9.58, -3.36],
            min_z: -3.36,
            max_z: -3.36,
            radius: 1.67,
            pts: &[
                [13.61, 8.64, -3.36], [16.41, 8.71, -3.36], [16.41, 10.46, -3.36], [13.64, 10.41, -3.36],
            ],
        },
    ];
    const CO: [KothHill; 4] = [
        // [0] Retail Hill[3]: Shotgun Hall
        KothHill {
            center: [-5.92, 6.81, 0.00],
            nav_target: [-5.76, 5.82, 0.00],
            min_z: 0.00,
            max_z: 0.00,
            radius: 3.98,
            pts: &[
                [-8.84, 9.52, 0.00], [-8.84, 6.08, 0.00], [-8.65, 4.12, 0.00],
                [-6.57, 4.11, 0.00], [-3.36, 7.47, 0.00], [-3.00, 9.50, 0.00],
            ],
        },
        // [1] Retail Hill[1]: North Rocket Deck
        KothHill {
            center: [0.37, 10.16, 0.75],
            nav_target: [0.53, 10.08, 0.75],
            min_z: 0.75,
            max_z: 0.75,
            radius: 3.68,
            pts: &[
                [-2.11, 12.88, 0.75], [-2.07, 7.40, 0.75], [2.84, 7.75, 0.75], [2.21, 12.91, 0.75],
            ],
        },
        // [2] Retail Hill[5]: Top Sniper Perch
        KothHill {
            center: [10.61, 2.64, 3.54],
            nav_target: [10.83, 2.22, 3.53],
            min_z: 3.54,
            max_z: 3.54,
            radius: 1.76,
            pts: &[
                [9.54, 1.29, 3.54], [11.68, 1.24, 3.54], [11.57, 4.05, 3.54], [9.64, 4.00, 3.54],
            ],
        },
        // [3] Retail Hill[0]: Pink Room Balcony (connected via Top Sniper ramp & Teleporter 0!)
        KothHill {
            center: [7.34, -1.41, 2.38],
            nav_target: [8.19, -2.72, 2.38],
            min_z: 2.38,
            max_z: 2.38,
            radius: 2.07,
            pts: &[
                [6.30, -2.85, 2.38], [7.46, -3.47, 2.38], [8.38, -2.75, 2.38],
                [8.35, -0.17, 2.38], [7.51, 0.65, 2.38], [6.40, -0.20, 2.38],
            ],
        },
    ];
    const WZ: [KothHill; 8] = [
        // [0..3] Retail Hill[5,7,6,8]: 4 Ramp-Connected Upper Mid Walkways (100% foot-walkable — replaces jump-only center Hill[0]!)
        KothHill {
            center: [5.75, -4.66, -2.75],
            nav_target: [4.71, -4.44, -2.75],
            min_z: -2.75,
            max_z: -2.75,
            radius: 1.65,
            pts: &[
                [4.59, -5.83, -2.75], [6.88, -5.77, -2.75], [6.91, -3.49, -2.75], [4.60, -3.54, -2.75],
            ],
        },
        KothHill {
            center: [-5.71, 4.62, -2.75],
            nav_target: [-4.71, 4.44, -2.75],
            min_z: -2.75,
            max_z: -2.75,
            radius: 1.66,
            pts: &[
                [-6.91, 3.49, -2.75], [-4.58, 3.46, -2.75], [-4.52, 5.78, -2.75], [-6.90, 5.76, -2.75],
            ],
        },
        KothHill {
            center: [-4.62, -5.73, -2.75],
            nav_target: [-4.45, -4.71, -2.75],
            min_z: -2.75,
            max_z: -2.75,
            radius: 1.64,
            pts: &[
                [-5.78, -4.61, -2.75], [-5.74, -6.87, -2.75], [-3.46, -6.88, -2.75], [-3.50, -4.58, -2.75],
            ],
        },
        KothHill {
            center: [4.65, 5.74, -2.75],
            nav_target: [4.44, 4.71, -2.75],
            min_z: -2.75,
            max_z: -2.75,
            radius: 1.68,
            pts: &[
                [3.47, 4.58, -2.75], [5.84, 4.55, -2.75], [5.77, 6.93, -2.75], [3.49, 6.90, -2.75],
            ],
        },
        // [4..7] Retail Hill[1,4,2,3]: 4 Upper Corner Decks (nav_target sits on walkable deck beside corner pillar!)
        KothHill {
            center: [8.67, -8.68, -2.75],
            nav_target: [9.71, -8.77, -2.75],
            min_z: -2.75,
            max_z: -2.75,
            radius: 3.53,
            pts: &[
                [5.38, -9.96, -2.75], [7.33, -11.93, -2.75], [11.95, -7.41, -2.75], [9.96, -5.42, -2.75],
            ],
        },
        KothHill {
            center: [-8.68, 8.65, -2.75],
            nav_target: [-9.71, 8.77, -2.75],
            min_z: -2.75,
            max_z: -2.75,
            radius: 3.59,
            pts: &[
                [-12.02, 7.41, -2.75], [-9.99, 5.38, -2.75], [-5.35, 9.97, -2.75], [-7.35, 11.93, -2.75],
            ],
        },
        KothHill {
            center: [8.68, 8.67, -2.75],
            nav_target: [8.77, 9.71, -2.75],
            min_z: -2.75,
            max_z: -2.75,
            radius: 3.52,
            pts: &[
                [5.42, 9.98, -2.75], [9.95, 5.40, -2.75], [11.93, 7.37, -2.75], [7.39, 11.94, -2.75],
            ],
        },
        KothHill {
            center: [-8.67, -8.67, -2.75],
            nav_target: [-8.77, -9.71, -2.75],
            min_z: -2.75,
            max_z: -2.75,
            radius: 3.58,
            pts: &[
                [-11.99, -7.32, -2.75], [-7.38, -11.97, -2.75], [-5.36, -9.98, -2.75], [-9.97, -5.37, -2.75],
            ],
        },
    ];
    const DM: [KothHill; 6] = [
        // [0] Retail Hill[0]: Hydro Basin West (12/12 walkable on foot with zero ladders!)
        KothHill {
            center: [-9.84, 1.51, -0.20],
            nav_target: [-9.85, 3.77, -0.20],
            min_z: -0.20,
            max_z: -0.20,
            radius: 4.04,
            pts: &[
                [-11.62, -2.11, -0.20], [-9.81, -2.38, -0.20], [-8.08, -1.51, -0.20],
                [-8.07, 4.52, -0.20], [-9.81, 5.41, -0.20], [-11.60, 5.12, -0.20],
            ],
        },
        // [1] Retail Hill[8]: South Lower Hall
        KothHill {
            center: [-9.42, -9.01, -0.20],
            nav_target: [-9.08, -9.02, -0.20],
            min_z: -0.20,
            max_z: -0.20,
            radius: 2.90,
            pts: &[
                [-12.31, -8.73, -0.20], [-11.78, -10.14, -0.20], [-8.29, -10.77, -0.20], [-7.01, -10.15, -0.20],
                [-6.53, -8.75, -0.20], [-7.36, -7.55, -0.20], [-9.96, -7.25, -0.20], [-11.65, -7.63, -0.20],
            ],
        },
        // [2] Retail Hill[3]: Blue Lower Room
        KothHill {
            center: [-0.30, 11.78, 1.20],
            nav_target: [-0.71, 11.05, 1.20],
            min_z: 1.20,
            max_z: 1.20,
            radius: 1.87,
            pts: &[
                [-1.87, 12.16, 1.20], [-1.38, 10.35, 1.20], [0.47, 10.12, 1.20],
                [1.28, 11.61, 1.20], [0.79, 13.30, 1.20], [-0.87, 13.44, 1.20],
            ],
        },
        // [3] Retail Hill[11]: Upper Red Bridge (nav_target sits on solid bridge deck beside drop shaft!)
        KothHill {
            center: [6.21, 1.62, 3.40],
            nav_target: [6.13, 3.00, 3.40],
            min_z: 3.40,
            max_z: 3.40,
            radius: 4.27,
            pts: &[
                [3.70, -1.48, 3.40], [4.38, -2.25, 3.40], [6.25, -2.64, 3.40], [7.97, -2.27, 3.40],
                [8.71, -1.49, 3.40], [8.62, 4.46, 3.40], [6.02, 5.88, 3.40], [3.77, 4.55, 3.40],
            ],
        },
        // [4] Retail Hill[7]: Upper Blue Bridge (nav_target sits on solid bridge deck beside drop shaft!)
        KothHill {
            center: [-5.92, 10.31, 3.40],
            nav_target: [-5.92, 8.75, 3.40],
            min_z: 3.40,
            max_z: 3.40,
            radius: 4.15,
            pts: &[
                [-8.17, 13.77, 3.40], [-7.98, 7.80, 3.40], [-6.59, 6.84, 3.40],
                [-5.36, 6.82, 3.40], [-3.69, 7.87, 3.40], [-3.66, 13.80, 3.40],
            ],
        },
        // [5] Retail Hill[6]: Lower Center Basin (drop-in trench with climbable ladders out!)
        KothHill {
            center: [1.48, 1.40, -0.04],
            nav_target: [0.93, 1.25, -0.03],
            min_z: -0.08,
            max_z: 0.00,
            radius: 3.65,
            pts: &[
                [0.75, -1.50, -0.01], [1.11, -2.23, -0.06], [1.74, -2.21, -0.08], [2.18, -1.50, -0.02],
                [2.21, 4.57, -0.01], [1.73, 5.03, 0.00], [1.21, 5.02, 0.00], [0.84, 4.49, -0.02],
            ],
        },
    ];
    const SW: [KothHill; 6] = [
        // [0] Retail Hill[0]: Center Upper Snow Bridge
        KothHill {
            center: [-0.83, -5.97, 0.16],
            nav_target: [-0.85, -6.61, 0.16],
            min_z: 0.16,
            max_z: 0.16,
            radius: 2.86,
            pts: &[
                [-3.20, -7.47, 0.16], [1.53, -7.50, 0.16], [1.57, -4.45, 0.16], [-3.22, -4.45, 0.16],
            ],
        },
        // [1] Retail Hill[5]: North Snow Canyon Arch
        KothHill {
            center: [2.16, 57.18, -2.37],
            nav_target: [2.17, 56.74, -2.06],
            min_z: -2.40,
            max_z: -2.00,
            radius: 2.15,
            pts: &[
                [0.38, 56.85, -2.37], [1.40, 56.07, -2.37], [3.05, 56.19, -2.37], [4.00, 57.60, -2.37],
                [2.70, 58.26, -2.37], [0.83, 57.80, -2.37],
            ],
        },
        // [2] Retail Hill[4]: West Ridge Overlook
        KothHill {
            center: [-40.12, 33.28, 0.16],
            nav_target: [-40.32, 32.68, 0.16],
            min_z: 0.16,
            max_z: 0.16,
            radius: 2.60,
            pts: &[
                [-42.25, 32.81, 0.16], [-41.27, 30.94, 0.16], [-39.35, 31.03, 0.16], [-37.99, 32.83, 0.16],
                [-38.52, 34.67, 0.16], [-39.91, 35.57, 0.16], [-41.46, 35.07, 0.16],
            ],
        },
        // [3] Retail Hill[6]: East Ridge Overlook
        KothHill {
            center: [39.08, 29.81, 0.16],
            nav_target: [39.95, 29.08, 0.16],
            min_z: 0.16,
            max_z: 0.16,
            radius: 2.35,
            pts: &[
                [38.18, 29.64, 0.16], [39.02, 28.01, 0.16], [40.09, 28.44, 0.16],
                [39.84, 30.32, 0.16], [38.87, 32.11, 0.16], [37.99, 30.66, 0.16],
            ],
        },
        // [4] Retail Hill[8]: South Tunnel East
        KothHill {
            center: [5.09, -33.12, -3.84],
            nav_target: [4.16, -33.03, -3.89],
            min_z: -3.90,
            max_z: -3.80,
            radius: 4.85,
            pts: &[
                [2.44, -37.56, -3.84], [5.89, -37.44, -3.84], [7.01, -36.37, -3.84],
                [7.00, -30.09, -3.84], [5.61, -28.68, -3.84], [2.59, -28.58, -3.84],
            ],
        },
        // [5] Retail Hill[9]: South Tunnel West
        KothHill {
            center: [-6.85, -33.25, -3.84],
            nav_target: [-7.20, -33.35, -3.89],
            min_z: -3.90,
            max_z: -3.80,
            radius: 4.60,
            pts: &[
                [-8.72, -36.66, -3.84], [-7.81, -37.32, -3.84], [-4.00, -37.21, -3.84],
                [-4.03, -29.25, -3.84], [-7.83, -29.07, -3.84], [-8.69, -29.98, -3.84],
            ],
        },
    ];
    match mission_id {
        BLOOD_GULCH_MISSION_ID => &BG,
        BATTLE_CREEK_MISSION_ID => &BC,
        HANG_EM_HIGH_MISSION_ID => &HH,
        CHILL_OUT_MISSION_ID => &CO,
        WIZARD_MISSION_ID => &WZ,
        DAMNATION_MISSION_ID => &DM,
        SIDEWINDER_MISSION_ID => &SW,
        _ => &BG,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimFlag {
    /// `FLAG_AT_BASE` (0), `FLAG_CARRIED` (1), or `FLAG_DROPPED` (2).
    pub state: u8,
    /// Biped index carrying this flag (`u8::MAX` when not carried).
    pub carrier: u8,
    /// Remaining ticks until auto-return when `FLAG_DROPPED`.
    pub reset_ticks: u16,
    /// Live world position of this flag (base, carrier, or dropped ground spot).
    pub pos: [f32; 3],
    /// Home base position (exact retail `scnr.netgame_flags` `type=0`).
    pub base_pos: [f32; 3],
    /// Brief pickup grace cooldown (ticks) after manual drop so carrier doesn't re-grab unintentionally.
    pub drop_grace_ticks: u8,
    pub last_dropper: u8,
    /// Exact Halo CE `_ctf_weapon_handled_bit` (`game_engine_ctf.c:791-806`): true while away from base
    /// so juggling / re-grabbing a dropped flag does NOT re-spam "RED/BLUE TEAM HAS THE FLAG!" announcer/banner.
    pub handled: bool,
    /// When tight wall geometry forces a manual drop close to `last_dropper`, require stepping clear
    /// (`>= 1.35 wu`) before auto-pickup re-arms so the player can always move away cleanly.
    pub dropper_must_reenter: bool,
}

impl SimFlag {
    pub const EMPTY: Self = Self {
        state: FLAG_AT_BASE,
        carrier: u8::MAX,
        reset_ticks: 0,
        pos: [0.0; 3],
        base_pos: [0.0; 3],
        drop_grace_ticks: 0,
        last_dropper: u8::MAX,
        handled: false,
        dropper_must_reenter: false,
    };

    pub fn at_base(base: [f32; 3]) -> Self {
        Self {
            state: FLAG_AT_BASE,
            carrier: u8::MAX,
            reset_ticks: 0,
            pos: base,
            base_pos: base,
            drop_grace_ticks: 0,
            last_dropper: u8::MAX,
            handled: false,
            dropper_must_reenter: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MpObjectiveState {
    /// CTF Red (`[0]`) and Blue (`[1]`) flags.
    pub flags: [SimFlag; 2],
    /// CTF team capture counts (`[red, blue]`).
    pub ctf_scores: [u16; 2],
    /// KotH active hill index into `koth_hills(mission_id)`.
    pub hill_index: u8,
    /// KotH ticks remaining until the hill moves (`KOTH_HILL_MOVE_TICKS` -> 0).
    pub hill_move_ticks: u16,
    /// KotH live status: `HILL_NEUTRAL` (-1), `HILL_CONTESTED` (-2), or controlling biped index `0..MAX_BIPEDS`.
    pub hill_owner: i8,
    /// KotH sub-second accumulator (0..30 ticks) per biped.
    pub hill_sub_ticks: [u8; MAX_BIPEDS],
    /// KotH accumulated control seconds per biped.
    pub hill_seconds: [u16; MAX_BIPEDS],
    /// Oddball skull live state (`FLAG_AT_BASE`, `FLAG_CARRIED`, `FLAG_DROPPED`).
    pub ball: SimFlag,
    /// Current retail Oddball spawn index into `oddball_spawns(mission_id)`.
    pub ball_spawn_idx: u8,
    /// Oddball sub-second hold accumulator (0..30 ticks) per biped.
    pub ball_sub_ticks: [u8; MAX_BIPEDS],
    /// Oddball accumulated hold seconds per biped.
    pub ball_seconds: [u16; MAX_BIPEDS],
    /// Team Oddball accumulated hold seconds `[red, blue]`.
    pub ball_team_scores: [u16; 2],
    /// Brief HUD objective banner ID (`OBJ_BANNER_*`) + countdown ticks.
    pub banner: u8,
    pub banner_ticks: u16,
    /// Cooldown (4s / 120 ticks) for Halo CE `flag_failure` buzzer when touching home stand while own flag is away.
    pub flag_failure_cd: u8,
}

impl MpObjectiveState {
    pub const EMPTY: Self = Self {
        flags: [SimFlag::EMPTY; 2],
        ctf_scores: [0; 2],
        hill_index: 0,
        hill_move_ticks: KOTH_HILL_MOVE_TICKS,
        hill_owner: HILL_NEUTRAL,
        hill_sub_ticks: [0; MAX_BIPEDS],
        hill_seconds: [0; MAX_BIPEDS],
        ball: SimFlag::EMPTY,
        ball_spawn_idx: 0,
        ball_sub_ticks: [0; MAX_BIPEDS],
        ball_seconds: [0; MAX_BIPEDS],
        ball_team_scores: [0; 2],
        banner: OBJ_BANNER_NONE,
        banner_ticks: 0,
        flag_failure_cd: 0,
    };

    pub fn reset_for_map(&mut self, mission_id: u8) {
        let bases = ctf_flag_bases(mission_id);
        let bspawns = oddball_spawns(mission_id);
        *self = Self::EMPTY;
        self.flags[0] = SimFlag::at_base(bases[0]);
        self.flags[1] = SimFlag::at_base(bases[1]);
        self.ball = SimFlag::at_base(bspawns[0]);
        self.ball_spawn_idx = 0;
    }

    pub fn set_banner(&mut self, id: u8) {
        self.banner = id;
        self.banner_ticks = 90;
    }

    /// Returns `Some(flag_team)` (`0` = Red flag, `1` = Blue flag) if `biped_idx` is carrying a CTF flag.
    pub fn is_carrying_flag(&self, biped_idx: usize) -> Option<u8> {
        for ft in 0..2 {
            if self.flags[ft].state == FLAG_CARRIED && self.flags[ft].carrier as usize == biped_idx {
                return Some(ft as u8);
            }
        }
        None
    }

    /// Returns `true` if `biped_idx` is carrying the Oddball skull.
    pub fn is_carrying_ball(&self, biped_idx: usize) -> bool {
        self.ball.state == FLAG_CARRIED && self.ball.carrier as usize == biped_idx
    }

    /// Returns `true` if `biped_idx` is carrying ANY held melee objective item (CTF flag OR Oddball skull).
    pub fn is_carrying_objective_weapon(&self, biped_idx: usize) -> bool {
        self.is_carrying_flag(biped_idx).is_some() || self.is_carrying_ball(biped_idx)
    }

    /// Active King of the Hill polygon for `mission_id`.
    pub fn active_hill(&self, mission_id: u8) -> &'static KothHill {
        let hills = koth_hills(mission_id);
        let idx = (self.hill_index as usize) % hills.len().max(1);
        &hills[idx]
    }

    /// Encode current objective state into compact `halo-net` wire representation (`<= 20 B`).
    pub fn to_wire(&self, mode: MpMode, player_count: usize) -> ObjectiveState {
        match mode {
            MpMode::CaptureTheFlag => {
                let mut wf = [WireFlag::default(); 2];
                for ft in 0..2 {
                    let f = self.flags[ft];
                    wf[ft] = WireFlag {
                        state: f.state,
                        carrier_or_reset: match f.state {
                            FLAG_CARRIED => f.carrier.min((MAX_PLAYERS - 1) as u8),
                            FLAG_DROPPED => ((f.reset_ticks + 29) / 30).min(60) as u8,
                            _ => 0,
                        },
                        pos: f.pos,
                    };
                }
                ObjectiveState::Ctf {
                    scores: [
                        self.ctf_scores[0].min(255) as u8,
                        self.ctf_scores[1].min(255) as u8,
                    ],
                    flags: wf,
                }
            }
            MpMode::KingOfTheHill | MpMode::CrazyKing => {
                let mut scores = [0u8; MAX_PLAYERS];
                let n = player_count.min(MAX_PLAYERS);
                for i in 0..n {
                    scores[i] = self.hill_seconds[i].min(255) as u8;
                }
                let owner = if self.hill_owner >= 0 && (self.hill_owner as usize) < MAX_PLAYERS {
                    self.hill_owner
                } else if self.hill_owner == HILL_CONTESTED {
                    HILL_CONTESTED
                } else {
                    HILL_NEUTRAL
                };
                ObjectiveState::Koth {
                    hill_index: self.hill_index,
                    move_secs: if mode.hill_moves() {
                        ((self.hill_move_ticks + 29) / 30).min(120) as u8
                    } else {
                        0
                    },
                    owner,
                    scores,
                }
            }
            MpMode::Oddball | MpMode::TeamOddball => {
                let mut scores = [0u8; MAX_PLAYERS];
                let n = player_count.min(MAX_PLAYERS);
                for i in 0..n {
                    scores[i] = self.ball_seconds[i].min(255) as u8;
                }
                let b = self.ball;
                let ball = WireFlag {
                    state: b.state,
                    carrier_or_reset: match b.state {
                        FLAG_CARRIED => b.carrier.min((MAX_PLAYERS - 1) as u8),
                        FLAG_DROPPED => ((b.reset_ticks + 29) / 30).min(60) as u8,
                        _ => 0,
                    },
                    pos: b.pos,
                };
                ObjectiveState::Oddball { ball, scores }
            }
            _ => ObjectiveState::None,
        }
    }
}

impl World {
    pub fn init_mp_objective(&mut self) {
        self.mp_objective.reset_for_map(self.script_vm.mission_id);
        if !self.mp_config.mode.hill_moves() {
            self.mp_objective.hill_move_ticks = 0;
        }
        if self.mp_config.mode.is_objective() {
            self.mp_scores = [0; 2];
        }
    }

    /// Manually or automatically drop any CTF flag OR Oddball skull currently carried by `biped_idx`.
    /// On a manual alive drop, tosses the item forward clear of the carrier (`~1.65 wu`, wall-clamped & floor-snapped,
    /// matching Halo CE `unit_drop_item`) so the carrier can move away or fight without auto-repicking it up.
    pub fn drop_carried_flag(&mut self, biped_idx: usize, col: Option<CollisionWorld<'_>>) -> bool {
        if biped_idx >= MAX_BIPEDS {
            return false;
        }
        let is_ball = self.mp_config.mode.is_oddball() && self.mp_objective.is_carrying_ball(biped_idx);
        let flag_team = if !is_ball && self.mp_config.mode == MpMode::CaptureTheFlag {
            self.mp_objective.is_carrying_flag(biped_idx)
        } else {
            None
        };
        if !is_ball && flag_team.is_none() {
            return false;
        }
        self.bipeds[biped_idx].melee_hit_delay = 0;
        let fti = flag_team.unwrap_or(0) as usize;
        let alive_now = self.bipeds[biped_idx].active && self.bipeds[biped_idx].health > 0.0;
        let base_p = self.bipeds[biped_idx].pos;
        let yaw = self.bipeds[biped_idx].yaw;
        let vel = self.bipeds[biped_idx].vel;
        let (sy, cy) = crate::sim_sin_cos(yaw);

        // Compute wall-safe, floor-grounded drop spot spaced outside the `1.15 wu` pickup radius on alive drops!
        let mut p = base_p;
        if alive_now {
            let fwd_spd = (vel[0] * cy + vel[1] * sy).clamp(0.0, 4.0);
            let want_dist = 1.65 + (fwd_spd * 0.06).min(0.22);
            // Try forward first, then angled flanks & rear if carrier is staring nose-first into a wall or drop-off.
            let angle_offs: [f32; 6] = [
                0.0,
                0.7853982,  // +45 deg
                -0.7853982, // -45 deg
                1.5707964,  // +90 deg
                -1.5707964, // -90 deg
                core::f32::consts::PI,
            ];
            let mut best_p = base_p;
            let mut best_sep = -1.0f32;
            let torso = [base_p[0], base_p[1], base_p[2] + 0.65];
            for &a_off in &angle_offs {
                let (ds, dc) = crate::sim_sin_cos(yaw + a_off);
                let mut dist = want_dist;
                if let Some(c) = col {
                    if !c.tris.is_empty() {
                        if let Some(hit) = collision::raycast_world(torso, [dc, ds, 0.0], want_dist + 0.35, c) {
                            dist = (hit.t - 0.35).max(0.0);
                        }
                    }
                }
                let mut cand = [base_p[0] + dc * dist, base_p[1] + ds * dist, base_p[2]];
                let mut valid_floor = true;
                if let Some(c) = col {
                    if !c.tris.is_empty() {
                        if let Some(hit) =
                            collision::raycast_world([cand[0], cand[1], base_p[2] + 0.85], [0.0, 0.0, -1.0], 24.0, c)
                        {
                            if hit.normal[2] >= 0.45 && hit.point[2] >= base_p[2] - 2.2 {
                                cand[2] = hit.point[2] + 0.04;
                            } else {
                                valid_floor = false;
                            }
                        } else {
                            valid_floor = false;
                        }
                    }
                }
                if valid_floor && dist > best_sep {
                    best_sep = dist;
                    best_p = cand;
                    if dist >= 1.45 {
                        break;
                    }
                }
            }
            p = best_p;
        }
        if let Some(c) = col {
            if !c.tris.is_empty() {
                if let Some(hit) = collision::raycast_world([p[0], p[1], p[2] + 0.85], [0.0, 0.0, -1.0], 24.0, c) {
                    if hit.normal[2] >= 0.45 {
                        p[2] = hit.point[2] + 0.04;
                    }
                }
            }
        }
        // If carrier died falling out of bounds / kill-void, immediately reset flag/skull to spawn.
        if p[2] < -12.0 {
            if is_ball {
                let spawns = oddball_spawns(self.script_vm.mission_id);
                let next_idx = (self.mp_objective.ball_spawn_idx as usize + 1) % spawns.len().max(1);
                self.mp_objective.ball_spawn_idx = next_idx as u8;
                self.mp_objective.ball = SimFlag::at_base(spawns[next_idx]);
                if biped_idx == self.player_index {
                    let cur_w = self.bipeds[biped_idx].weapons[(self.bipeds[biped_idx].active_weapon as usize).min(1)].kind;
                    self.fp_weapon.on_ball_drop(cur_w);
                }
                self.mp_objective.set_banner(OBJ_BANNER_BALL_RESET);
                self.queue_announcer(SoundId::AnnPlayBall);
                return true;
            }
            let base = self.mp_objective.flags[fti].base_pos;
            self.mp_objective.flags[fti] = SimFlag::at_base(base);
            if biped_idx == self.player_index {
                let cur_w = self.bipeds[biped_idx].weapons[(self.bipeds[biped_idx].active_weapon as usize).min(1)].kind;
                self.fp_weapon.on_flag_drop(cur_w);
            }
            self.mp_objective.set_banner(if fti == 0 {
                OBJ_BANNER_RED_RETURNED
            } else {
                OBJ_BANNER_BLUE_RETURNED
            });
            self.queue_announcer(if fti == 0 {
                SoundId::AnnFlagReturnedRed
            } else {
                SoundId::AnnFlagReturnedBlue
            });
            return true;
        }
        if biped_idx == self.player_index {
            let cur_w = self.bipeds[biped_idx].weapons[(self.bipeds[biped_idx].active_weapon as usize).min(1)].kind;
            if is_ball {
                self.fp_weapon.on_ball_drop(cur_w);
            } else {
                self.fp_weapon.on_flag_drop(cur_w);
            }
        }
        let drop_sep = sqrtf_approx((p[0] - base_p[0]) * (p[0] - base_p[0]) + (p[1] - base_p[1]) * (p[1] - base_p[1]));
        let f = if is_ball {
            &mut self.mp_objective.ball
        } else {
            &mut self.mp_objective.flags[fti]
        };
        f.state = FLAG_DROPPED;
        f.carrier = u8::MAX;
        f.reset_ticks = if is_ball { ODDBALL_DROP_RESET_TICKS } else { CTF_DROP_RESET_TICKS };
        f.pos = p;
        f.handled = true;
        // Manual alive drop: lands ~1.65 wu ahead (outside `1.15 wu` pickup radius!) so standing still
        // or moving away NEVER re-picks it up, while running forward allows classic Halo CE juggling after ~0.6s.
        if alive_now {
            if drop_sep < 1.30 {
                f.drop_grace_ticks = 60;
                f.dropper_must_reenter = true;
            } else {
                f.drop_grace_ticks = 18;
                f.dropper_must_reenter = false;
            }
        } else {
            f.drop_grace_ticks = 0;
            f.dropper_must_reenter = false;
        }
        f.last_dropper = biped_idx as u8;
        if is_ball {
            self.mp_objective.set_banner(OBJ_BANNER_BALL_DROPPED);
        } else {
            self.mp_objective.set_banner(if fti == 0 {
                OBJ_BANNER_RED_DROPPED
            } else {
                OBJ_BANNER_BLUE_DROPPED
            });
        }
        if biped_idx == self.player_index {
            self.audio_queue.push_2d(SoundId::FlagReady, 0.50);
        } else {
            self.audio_queue.push_3d(SoundId::FlagReady, p, 0.45);
        }
        true
    }

    /// Apply server-authoritative `ObjectiveState` on a network client and trigger local Halo CE announcer audio on transitions.
    pub fn apply_wire_objective(&mut self, first: bool, wire: ObjectiveState) {
        let mode = self.mp_config.mode;
        let limit = self.mp_config.score_limit;
        match wire {
            ObjectiveState::Ctf { scores, flags } if mode == MpMode::CaptureTheFlag => {
                let prev_scores = self.mp_objective.ctf_scores;
                let prev_states = [self.mp_objective.flags[0].state, self.mp_objective.flags[1].state];
                let local_carried_before = self.mp_objective.is_carrying_flag(self.player_index).is_some();
                let bases = ctf_flag_bases(self.script_vm.mission_id);
                self.mp_objective.ctf_scores = [scores[0] as u16, scores[1] as u16];
                self.mp_scores = self.mp_objective.ctf_scores;
                for ft in 0..2 {
                    let wf = flags[ft];
                    let f = &mut self.mp_objective.flags[ft];
                    f.base_pos = bases[ft];
                    f.state = wf.state;
                    f.pos = wf.pos;
                    match wf.state {
                        FLAG_CARRIED => {
                            f.carrier = wf.carrier_or_reset;
                            f.reset_ticks = 0;
                            f.handled = true;
                        }
                        FLAG_DROPPED => {
                            f.carrier = u8::MAX;
                            f.reset_ticks = (wf.carrier_or_reset as u16) * 30;
                            f.handled = true;
                        }
                        _ => {
                            f.carrier = u8::MAX;
                            f.reset_ticks = 0;
                            f.pos = bases[ft];
                            f.handled = false;
                            f.dropper_must_reenter = false;
                        }
                    }
                }
                if !first {
                    if self.mp_objective.ctf_scores[0] > prev_scores[0] {
                        self.mp_objective.set_banner(OBJ_BANNER_RED_SCORED);
                        self.queue_announcer(SoundId::AnnRedScore);
                    } else if self.mp_objective.ctf_scores[1] > prev_scores[1] {
                        self.mp_objective.set_banner(OBJ_BANNER_BLUE_SCORED);
                        self.queue_announcer(SoundId::AnnBlueScore);
                    } else {
                        for ft in 0..2 {
                            let cur = flags[ft].state;
                            if cur == prev_states[ft] {
                                continue;
                            }
                            match cur {
                                FLAG_CARRIED => {
                                    let local_took = !local_carried_before
                                        && flags[ft].carrier_or_reset as usize == self.player_index;
                                    // Exact Halo CE `_ctf_weapon_handled_bit`: only announce "Red/Blue team has the flag"
                                    // when first stolen from base (`FLAG_AT_BASE`), NOT on every juggle/drop re-grab!
                                    if prev_states[ft] == FLAG_AT_BASE {
                                        if ft == 0 {
                                            // Red flag (0) stolen by Blue team
                                            self.mp_objective.set_banner(if local_took {
                                                OBJ_BANNER_YOU_HAVE_RED_FLAG
                                            } else {
                                                OBJ_BANNER_BLUE_TAKEN
                                            });
                                            self.queue_announcer(SoundId::AnnFlagTakenBlue);
                                        } else {
                                            // Blue flag (1) stolen by Red team
                                            self.mp_objective.set_banner(if local_took {
                                                OBJ_BANNER_YOU_HAVE_BLUE_FLAG
                                            } else {
                                                OBJ_BANNER_RED_TAKEN
                                            });
                                            self.queue_announcer(SoundId::AnnFlagTakenRed);
                                        }
                                    }
                                    if local_took {
                                        self.fp_weapon.on_flag_pickup();
                                        self.audio_queue.push_2d(SoundId::FlagReady, 0.88);
                                    }
                                }
                                FLAG_DROPPED => {
                                    self.mp_objective.set_banner(if ft == 0 {
                                        OBJ_BANNER_RED_DROPPED
                                    } else {
                                        OBJ_BANNER_BLUE_DROPPED
                                    });
                                    self.audio_queue.push_2d(SoundId::FlagReady, 0.50);
                                }
                                FLAG_AT_BASE if prev_states[ft] != FLAG_AT_BASE => {
                                    if ft == 0 {
                                        self.mp_objective.set_banner(OBJ_BANNER_RED_RETURNED);
                                        self.queue_announcer(SoundId::AnnFlagReturnedRed);
                                    } else {
                                        self.mp_objective.set_banner(OBJ_BANNER_BLUE_RETURNED);
                                        self.queue_announcer(SoundId::AnnFlagReturnedBlue);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                if self.mp_winner < 0 {
                    if local_carried_before && self.mp_objective.is_carrying_flag(self.player_index).is_none() {
                        let pi = self.player_index;
                        let cur_w = self.bipeds[pi].weapons[(self.bipeds[pi].active_weapon as usize).min(1)].kind;
                        if self.bipeds[pi].health > 0.0 {
                            self.fp_weapon.on_flag_drop(cur_w);
                        } else {
                            self.fp_weapon.carrying_flag = false;
                        }
                    }
                    if !self.is_warmup && self.mp_objective.ctf_scores[0] >= limit {
                        self.mp_winner = 0;
                    } else if !self.is_warmup && self.mp_objective.ctf_scores[1] >= limit {
                        self.mp_winner = 1;
                    } else if !first {
                        // Retail Halo CE (`ctf_flag_failure_sound` in `game_engine_ctf.c:635`):
                        // mirror offline "YOUR FLAG MUST BE AT BASE TO SCORE!" banner + 4s buzzer on online clients!
                        let pi = self.player_index;
                        if pi < MAX_BIPEDS && self.bipeds[pi].active && self.bipeds[pi].health > 0.0 {
                            let my_team = (self.bipeds[pi].team as usize).min(1);
                            let enemy_ft = 1 - my_team;
                            if self.mp_objective.flags[enemy_ft].state == FLAG_CARRIED
                                && self.mp_objective.flags[enemy_ft].carrier as usize == pi
                                && self.mp_objective.flags[my_team].state != FLAG_AT_BASE
                                && self.mp_objective.flag_failure_cd == 0
                            {
                                let home = self.mp_objective.flags[my_team].base_pos;
                                let p = self.bipeds[pi].pos;
                                let (dx, dy) = (p[0] - home[0], p[1] - home[1]);
                                if dx * dx + dy * dy < 1.85 * 1.85 && (p[2] - home[2]).abs() < 1.80 {
                                    self.mp_objective.flag_failure_cd = 120;
                                    self.mp_objective.set_banner(OBJ_BANNER_FLAG_MUST_BE_AT_BASE);
                                    self.audio_queue.push_2d(SoundId::AnnFlagDropped, 0.88);
                                }
                            }
                        }
                    }
                }
            }
            ObjectiveState::Koth { hill_index, move_secs, owner, scores }
                if mode.is_koth() =>
            {
                let prev_hill = self.mp_objective.hill_index;
                let prev_owner = self.mp_objective.hill_owner;
                self.mp_objective.hill_index = hill_index;
                self.mp_objective.hill_move_ticks = if mode.hill_moves() {
                    (move_secs as u16) * 30
                } else {
                    0
                };
                self.mp_objective.hill_owner = owner;
                for i in 0..MAX_PLAYERS {
                    self.mp_objective.hill_seconds[i] = scores[i] as u16;
                }
                if !first {
                    if mode.hill_moves() && hill_index != prev_hill {
                        self.mp_objective.set_banner(OBJ_BANNER_HILL_MOVED);
                        self.audio_queue.push_2d(SoundId::AnnHillMoved, 0.90);
                    } else if owner != prev_owner {
                        if owner == HILL_CONTESTED {
                            self.mp_objective.set_banner(OBJ_BANNER_HILL_CONTESTED);
                            self.queue_announcer(SoundId::AnnHillContested);
                        } else if owner >= 0 && owner as usize == self.player_index {
                            self.mp_objective.set_banner(OBJ_BANNER_HILL_CONTROLLED);
                            self.queue_announcer(SoundId::AnnHillControlled);
                        }
                    }
                }
                if self.mp_winner < 0 && !self.is_warmup {
                    for i in 0..MAX_PLAYERS {
                        if self.mp_objective.hill_seconds[i] >= limit {
                            self.mp_winner = i as i8;
                            break;
                        }
                    }
                }
            }
            ObjectiveState::Oddball { ball, scores } if mode.is_oddball() => {
                let prev_state = self.mp_objective.ball.state;
                let prev_carrier = self.mp_objective.ball.carrier;
                let local_carried_before = self.mp_objective.is_carrying_ball(self.player_index);
                for i in 0..MAX_PLAYERS {
                    self.mp_objective.ball_seconds[i] = scores[i] as u16;
                }
                if mode.is_team() {
                    let mut team_tot = [0u16; 2];
                    for i in 0..MAX_PLAYERS {
                        let t = (self.bipeds[i].team as usize).min(1);
                        team_tot[t] = team_tot[t].saturating_add(self.mp_objective.ball_seconds[i]);
                    }
                    self.mp_objective.ball_team_scores = team_tot;
                    self.mp_scores = team_tot;
                }
                let b = &mut self.mp_objective.ball;
                b.state = ball.state;
                b.pos = ball.pos;
                match ball.state {
                    FLAG_CARRIED => {
                        b.carrier = ball.carrier_or_reset;
                        b.reset_ticks = 0;
                        b.handled = true;
                    }
                    FLAG_DROPPED => {
                        b.carrier = u8::MAX;
                        b.reset_ticks = (ball.carrier_or_reset as u16) * 30;
                        b.handled = true;
                    }
                    _ => {
                        b.carrier = u8::MAX;
                        b.reset_ticks = 0;
                        b.handled = false;
                        b.dropper_must_reenter = false;
                    }
                }
                if !first && (ball.state != prev_state || (ball.state == FLAG_CARRIED && b.carrier != prev_carrier)) {
                    match ball.state {
                        FLAG_CARRIED => {
                            let ci = ball.carrier_or_reset as usize;
                            let local_took = !local_carried_before && ci == self.player_index;
                            if local_took {
                                self.fp_weapon.on_ball_pickup();
                                self.audio_queue.push_2d(SoundId::FlagReady, 0.88);
                                self.mp_objective.set_banner(OBJ_BANNER_YOU_HAVE_BALL);
                            } else if mode.is_team() && ci < MAX_BIPEDS {
                                self.mp_objective.set_banner(if self.bipeds[ci].team == 0 {
                                    OBJ_BANNER_RED_HAS_BALL
                                } else {
                                    OBJ_BANNER_BLUE_HAS_BALL
                                });
                            } else {
                                self.mp_objective.set_banner(OBJ_BANNER_BALL_TAKEN);
                            }
                            if prev_state == FLAG_AT_BASE {
                                self.queue_announcer(SoundId::AnnPlayBall);
                            }
                        }
                        FLAG_DROPPED => {
                            self.mp_objective.set_banner(OBJ_BANNER_BALL_DROPPED);
                            self.audio_queue.push_2d(SoundId::FlagReady, 0.50);
                        }
                        FLAG_AT_BASE if prev_state != FLAG_AT_BASE => {
                            self.mp_objective.set_banner(OBJ_BANNER_BALL_RESET);
                            self.queue_announcer(SoundId::AnnPlayBall);
                        }
                        _ => {}
                    }
                }
                if local_carried_before && !self.mp_objective.is_carrying_ball(self.player_index) {
                    let pi = self.player_index;
                    let cur_w = self.bipeds[pi].weapons[(self.bipeds[pi].active_weapon as usize).min(1)].kind;
                    if self.bipeds[pi].health > 0.0 {
                        self.fp_weapon.on_ball_drop(cur_w);
                    } else {
                        self.fp_weapon.carrying_ball = false;
                    }
                }
                if self.mp_winner < 0 && !self.is_warmup {
                    if mode.is_team() {
                        if self.mp_objective.ball_team_scores[0] >= limit {
                            self.mp_winner = 0;
                        } else if self.mp_objective.ball_team_scores[1] >= limit {
                            self.mp_winner = 1;
                        }
                    } else {
                        for i in 0..MAX_PLAYERS {
                            if self.mp_objective.ball_seconds[i] >= limit {
                                self.mp_winner = i as i8;
                                break;
                            }
                        }
                    }
                }
            }
            ObjectiveState::Firefight(ff) if mode.is_firefight() => {
                self.apply_wire_firefight(&ff, first);
                if ff.game_over && self.mp_winner < 0 {
                    self.mp_winner = self.best_firefight_scorer_seat(
                        halo_net::play::firefight::FF_MAX_PLAYERS,
                        0x0F,
                    ) as i8;
                }
            }
            _ => {}
        }
    }

    /// Authoritative 30 Hz step for Capture the Flag, King of the Hill, Crazy King, and Oddball.
    /// Runs identically in Local Practice (up to `MAX_BIPEDS`) and Online `Duel` (`2..=8` seats).
    pub fn step_mp_objective(
        &mut self,
        participant_count: usize,
        active_mask: u64,
        col: Option<CollisionWorld<'_>>,
    ) {
        self.mp_objective.banner_ticks = self.mp_objective.banner_ticks.saturating_sub(1);
        if self.mp_objective.banner_ticks == 0 {
            self.mp_objective.banner = OBJ_BANNER_NONE;
        }
        if self.mp_winner >= 0 {
            return;
        }
        let n = participant_count.min(MAX_BIPEDS);
        match self.mp_config.mode {
            MpMode::CaptureTheFlag => self.step_ctf(n, active_mask, col),
            MpMode::KingOfTheHill | MpMode::CrazyKing => self.step_koth(n, active_mask),
            MpMode::Oddball | MpMode::TeamOddball => self.step_oddball(n, active_mask, col),
            _ => {}
        }
    }

    fn step_ctf(&mut self, n: usize, active_mask: u64, col: Option<CollisionWorld<'_>>) {
        self.mp_objective.flag_failure_cd = self.mp_objective.flag_failure_cd.saturating_sub(1);
        // 1. Update carried flags & drop if carrier died, left, or entered Driver/Gunner vehicle seat.
        for ft in 0..2 {
            let f = self.mp_objective.flags[ft];
            if f.drop_grace_ticks > 0 {
                self.mp_objective.flags[ft].drop_grace_ticks -= 1;
            }
            if f.state == FLAG_DROPPED && f.dropper_must_reenter {
                let di = f.last_dropper as usize;
                let clear = di >= n
                    || !self.bipeds[di].active
                    || self.bipeds[di].health <= 0.0
                    || {
                        let (dx, dy) = (self.bipeds[di].pos[0] - f.pos[0], self.bipeds[di].pos[1] - f.pos[1]);
                        dx * dx + dy * dy >= 1.35 * 1.35
                    };
                if clear {
                    self.mp_objective.flags[ft].dropper_must_reenter = false;
                }
            }
            if f.state == FLAG_CARRIED {
                let ci = f.carrier as usize;
                let alive = ci < n
                    && (active_mask & (1u64 << ci)) != 0
                    && self.bipeds[ci].active
                    && self.bipeds[ci].health > 0.0;
                let driving_or_gunning = !self.seat_allows_handheld_weapons(ci);
                if !alive || driving_or_gunning {
                    self.drop_carried_flag(ci, col);
                } else {
                    self.mp_objective.flags[ft].pos = self.bipeds[ci].pos;
                }
            } else if f.state == FLAG_DROPPED {
                if f.reset_ticks <= 1 {
                    let base = f.base_pos;
                    self.mp_objective.flags[ft] = SimFlag::at_base(base);
                    self.mp_objective.set_banner(if ft == 0 {
                        OBJ_BANNER_RED_RETURNED
                    } else {
                        OBJ_BANNER_BLUE_RETURNED
                    });
                    self.queue_announcer(if ft == 0 {
                        SoundId::AnnFlagReturnedRed
                    } else {
                        SoundId::AnnFlagReturnedBlue
                    });
                } else {
                    self.mp_objective.flags[ft].reset_ticks -= 1;
                }
            }
        }

        // 2. Check flag pickups, friendly touch-returns, and base captures!
        for bi in 0..n {
            if (active_mask & (1u64 << bi)) == 0 {
                continue;
            }
            let b = &self.bipeds[bi];
            if !b.active || b.health <= 0.0 {
                continue;
            }
            let team = (b.team as usize).min(1);
            let enemy_ft = 1 - team;
            let pos = b.pos;
            let in_driver_gunner = !self.seat_allows_handheld_weapons(bi);

            // 2a. Touch own DROPPED flag on foot -> instant return to base (standard Halo CE CTF)!
            if self.mp_objective.flags[team].state == FLAG_DROPPED && self.biped_vehicle(bi).is_none() {
                let fp = self.mp_objective.flags[team].pos;
                let (dx, dy) = (pos[0] - fp[0], pos[1] - fp[1]);
                let dxy = sqrtf_approx(dx * dx + dy * dy);
                if dxy < 1.55 && (pos[2] - fp[2]).abs() < 1.65 {
                    let base = self.mp_objective.flags[team].base_pos;
                    self.mp_objective.flags[team] = SimFlag::at_base(base);
                    self.mp_objective.set_banner(if team == 0 {
                        OBJ_BANNER_RED_RETURNED
                    } else {
                        OBJ_BANNER_BLUE_RETURNED
                    });
                    self.queue_announcer(if team == 0 {
                        SoundId::AnnFlagReturnedRed
                    } else {
                        SoundId::AnnFlagReturnedBlue
                    });
                }
            }

            // 2b. Touch enemy AT_BASE or DROPPED flag (not driving/gunning, not in drop grace/reenter block) -> pick up!
            let ef = self.mp_objective.flags[enemy_ft];
            let dropper_blocked = ef.last_dropper as usize == bi
                && (ef.drop_grace_ticks > 0 || ef.dropper_must_reenter);
            if !in_driver_gunner
                && (ef.state == FLAG_AT_BASE || ef.state == FLAG_DROPPED)
                && !dropper_blocked
            {
                let (dx, dy) = (pos[0] - ef.pos[0], pos[1] - ef.pos[1]);
                let dxy = sqrtf_approx(dx * dx + dy * dy);
                if dxy < 1.15 && (pos[2] - ef.pos[2]).abs() < 1.50 {
                    let first_steal = !ef.handled;
                    let f = &mut self.mp_objective.flags[enemy_ft];
                    f.state = FLAG_CARRIED;
                    f.carrier = bi as u8;
                    f.reset_ticks = 0;
                    f.pos = pos;
                    f.drop_grace_ticks = 0;
                    f.dropper_must_reenter = false;
                    f.handled = true;
                    if bi == self.player_index {
                        self.fp_weapon.on_flag_pickup();
                        self.audio_queue.push_2d(SoundId::FlagReady, 0.88);
                    } else {
                        self.audio_queue.push_3d(SoundId::FlagReady, pos, 0.72);
                    }
                    // Authentic Halo CE (`game_engine_ctf.c:791-806`): announce steal ONLY on initial pickup
                    // from base (`!handled`), NOT on every manual drop / juggle re-grab!
                    if first_steal {
                        if bi == self.player_index {
                            self.mp_objective.set_banner(if enemy_ft == 1 {
                                OBJ_BANNER_YOU_HAVE_BLUE_FLAG
                            } else {
                                OBJ_BANNER_YOU_HAVE_RED_FLAG
                            });
                        } else {
                            self.mp_objective.set_banner(if team == 0 {
                                OBJ_BANNER_RED_TAKEN
                            } else {
                                OBJ_BANNER_BLUE_TAKEN
                            });
                        }
                        self.queue_announcer(if team == 0 {
                            SoundId::AnnFlagTakenRed
                        } else {
                            SoundId::AnnFlagTakenBlue
                        });
                    }
                }
            }

            // 2c. Carrying enemy flag at OWN base: score if own flag is AT_BASE, else play Halo CE `flag_failure`!
            if self.mp_objective.flags[enemy_ft].state == FLAG_CARRIED
                && self.mp_objective.flags[enemy_ft].carrier as usize == bi
            {
                let home = self.mp_objective.flags[team].base_pos;
                let (dx, dy) = (pos[0] - home[0], pos[1] - home[1]);
                let dxy = sqrtf_approx(dx * dx + dy * dy);
                if dxy < 1.85 && (pos[2] - home[2]).abs() < 1.80 {
                    if self.mp_objective.flags[team].state == FLAG_AT_BASE {
                        let enemy_base = self.mp_objective.flags[enemy_ft].base_pos;
                        self.mp_objective.flags[enemy_ft] = SimFlag::at_base(enemy_base);
                        self.bipeds[bi].melee_hit_delay = 0;
                        if bi == self.player_index {
                            let cur_w = self.bipeds[bi].weapons[(self.bipeds[bi].active_weapon as usize).min(1)].kind;
                            self.fp_weapon.on_flag_drop(cur_w);
                        }
                        self.mp_objective.ctf_scores[team] =
                            self.mp_objective.ctf_scores[team].saturating_add(1);
                        self.mp_scores = self.mp_objective.ctf_scores;
                        self.mp_objective.set_banner(if team == 0 {
                            OBJ_BANNER_RED_SCORED
                        } else {
                            OBJ_BANNER_BLUE_SCORED
                        });
                        self.queue_announcer(if team == 0 {
                            SoundId::AnnRedScore
                        } else {
                            SoundId::AnnBlueScore
                        });
                        if !self.is_warmup && self.mp_objective.ctf_scores[team] >= self.mp_config.score_limit {
                            self.mp_winner = team as i8;
                            self.mp_round_end_ticks = crate::MP_ROUND_END_HOLD_TICKS;
                            self.queue_announcer(SoundId::AnnGameOver);
                            return;
                        }
                    } else if bi == self.player_index && self.mp_objective.flag_failure_cd == 0 {
                        // Retail Halo CE (`ctf_flag_failure_sound` in `game_engine_ctf.c:635`): 4s cooldown buzzer
                        self.mp_objective.flag_failure_cd = 120;
                        self.mp_objective.set_banner(OBJ_BANNER_FLAG_MUST_BE_AT_BASE);
                        self.audio_queue.push_2d(SoundId::AnnFlagDropped, 0.88);
                    }
                }
            }
        }
    }

    fn step_koth(&mut self, n: usize, active_mask: u64) {
        if self.mp_config.mode.hill_moves() {
            let hills = koth_hills(self.script_vm.mission_id);
            let hlen = hills.len().max(1);
            if self.mp_objective.hill_move_ticks <= 1 {
                self.mp_objective.hill_index = ((self.mp_objective.hill_index as usize + 1) % hlen) as u8;
                self.mp_objective.hill_move_ticks = KOTH_HILL_MOVE_TICKS;
                self.mp_objective.hill_owner = HILL_NEUTRAL;
                if hlen > 1 {
                    self.mp_objective.set_banner(OBJ_BANNER_HILL_MOVED);
                    self.audio_queue.push_2d(SoundId::AnnHillMoved, 0.92);
                }
            } else {
                self.mp_objective.hill_move_ticks -= 1;
            }
        } else {
            self.mp_objective.hill_move_ticks = 0;
        }
        let hill = self.mp_objective.active_hill(self.script_vm.mission_id);
        let mut inside_cnt = 0usize;
        let mut sole_holder: usize = 0;
        for bi in 0..n {
            if (active_mask & (1u64 << bi)) == 0 {
                continue;
            }
            let b = &self.bipeds[bi];
            if !b.active || b.health <= 0.0 {
                continue;
            }
            if hill.contains_point(b.pos) {
                inside_cnt += 1;
                sole_holder = bi;
            }
        }
        let prev_owner = self.mp_objective.hill_owner;
        if inside_cnt == 0 {
            self.mp_objective.hill_owner = HILL_NEUTRAL;
        } else if inside_cnt > 1 {
            self.mp_objective.hill_owner = HILL_CONTESTED;
            if prev_owner != HILL_CONTESTED {
                self.mp_objective.set_banner(OBJ_BANNER_HILL_CONTESTED);
                self.queue_announcer(SoundId::AnnHillContested);
            }
        } else {
            let new_owner = sole_holder as i8;
            self.mp_objective.hill_owner = new_owner;
            if prev_owner != new_owner && sole_holder == self.player_index {
                self.mp_objective.set_banner(OBJ_BANNER_HILL_CONTROLLED);
                self.queue_announcer(SoundId::AnnHillControlled);
            }
            self.mp_objective.hill_sub_ticks[sole_holder] =
                self.mp_objective.hill_sub_ticks[sole_holder].saturating_add(1);
            if self.mp_objective.hill_sub_ticks[sole_holder] >= 30 {
                self.mp_objective.hill_sub_ticks[sole_holder] = 0;
                self.mp_objective.hill_seconds[sole_holder] =
                    self.mp_objective.hill_seconds[sole_holder].saturating_add(1);
                if !self.is_warmup && self.mp_objective.hill_seconds[sole_holder] >= self.mp_config.score_limit {
                    self.mp_winner = sole_holder as i8;
                    self.mp_round_end_ticks = crate::MP_ROUND_END_HOLD_TICKS;
                    self.queue_announcer(SoundId::AnnGameOver);
                }
            }
        }
    }

    /// Authoritative 30 Hz Oddball / Team Oddball simulation (`ChupathingyCE/source/game/game_engine_oddball.c`).
    fn step_oddball(&mut self, n: usize, active_mask: u64, col: Option<CollisionWorld<'_>>) {
        let is_team = self.mp_config.mode.is_team();
        let b = self.mp_objective.ball;
        if b.drop_grace_ticks > 0 {
            self.mp_objective.ball.drop_grace_ticks -= 1;
        }
        if b.state == FLAG_DROPPED && b.dropper_must_reenter {
            let di = b.last_dropper as usize;
            let clear = di >= n
                || !self.bipeds[di].active
                || self.bipeds[di].health <= 0.0
                || {
                    let (dx, dy) = (self.bipeds[di].pos[0] - b.pos[0], self.bipeds[di].pos[1] - b.pos[1]);
                    dx * dx + dy * dy >= 1.35 * 1.35
                };
            if clear {
                self.mp_objective.ball.dropper_must_reenter = false;
            }
        }

        // 1. Update carried skull (1 pt/sec hold scoring) or countdown 40s untouched drop reset.
        if b.state == FLAG_CARRIED {
            let ci = b.carrier as usize;
            let alive = ci < n
                && (active_mask & (1u64 << ci)) != 0
                && self.bipeds[ci].active
                && self.bipeds[ci].health > 0.0;
            let driving_or_gunning = !self.seat_allows_handheld_weapons(ci);
            if !alive || driving_or_gunning {
                self.drop_carried_flag(ci, col);
            } else {
                self.mp_objective.ball.pos = self.bipeds[ci].pos;
                self.mp_objective.ball_sub_ticks[ci] = self.mp_objective.ball_sub_ticks[ci].saturating_add(1);
                if self.mp_objective.ball_sub_ticks[ci] >= 30 {
                    self.mp_objective.ball_sub_ticks[ci] = 0;
                    self.mp_objective.ball_seconds[ci] = self.mp_objective.ball_seconds[ci].saturating_add(1);
                    if is_team {
                        let cteam = (self.bipeds[ci].team as usize).min(1);
                        self.mp_objective.ball_team_scores[cteam] =
                            self.mp_objective.ball_team_scores[cteam].saturating_add(1);
                        self.mp_scores = self.mp_objective.ball_team_scores;
                        if !self.is_warmup && self.mp_objective.ball_team_scores[cteam] >= self.mp_config.score_limit {
                            self.mp_winner = cteam as i8;
                            self.mp_round_end_ticks = crate::MP_ROUND_END_HOLD_TICKS;
                            self.queue_announcer(SoundId::AnnGameOver);
                            return;
                        }
                    } else if !self.is_warmup && self.mp_objective.ball_seconds[ci] >= self.mp_config.score_limit {
                        self.mp_winner = ci as i8;
                        self.mp_round_end_ticks = crate::MP_ROUND_END_HOLD_TICKS;
                        self.queue_announcer(SoundId::AnnGameOver);
                        return;
                    }
                }
            }
        } else if b.state == FLAG_DROPPED {
            if b.reset_ticks <= 1 {
                let spawns = oddball_spawns(self.script_vm.mission_id);
                let next_idx = (self.mp_objective.ball_spawn_idx as usize + 1) % spawns.len().max(1);
                self.mp_objective.ball_spawn_idx = next_idx as u8;
                self.mp_objective.ball = SimFlag::at_base(spawns[next_idx]);
                self.mp_objective.set_banner(OBJ_BANNER_BALL_RESET);
                self.queue_announcer(SoundId::AnnPlayBall);
            } else {
                self.mp_objective.ball.reset_ticks -= 1;
            }
        }

        // 2. Pickup check when skull is loose (`FLAG_AT_BASE` or `FLAG_DROPPED`).
        let cur = self.mp_objective.ball;
        if cur.state == FLAG_AT_BASE || cur.state == FLAG_DROPPED {
            for bi in 0..n {
                if (active_mask & (1u64 << bi)) == 0 {
                    continue;
                }
                let bip = &self.bipeds[bi];
                if !bip.active || bip.health <= 0.0 || !self.seat_allows_handheld_weapons(bi) {
                    continue;
                }
                let dropper_blocked = cur.last_dropper as usize == bi
                    && (cur.drop_grace_ticks > 0 || cur.dropper_must_reenter);
                if dropper_blocked {
                    continue;
                }
                let (dx, dy) = (bip.pos[0] - cur.pos[0], bip.pos[1] - cur.pos[1]);
                let dxy = sqrtf_approx(dx * dx + dy * dy);
                if dxy < 1.15 && (bip.pos[2] - cur.pos[2]).abs() < 1.50 {
                    let first_touch = !cur.handled;
                    let team = bip.team;
                    let pos = bip.pos;
                    let ball = &mut self.mp_objective.ball;
                    ball.state = FLAG_CARRIED;
                    ball.carrier = bi as u8;
                    ball.reset_ticks = 0;
                    ball.pos = pos;
                    ball.drop_grace_ticks = 0;
                    ball.dropper_must_reenter = false;
                    ball.handled = true;
                    if bi == self.player_index {
                        self.fp_weapon.on_ball_pickup();
                        self.audio_queue.push_2d(SoundId::FlagReady, 0.88);
                        self.mp_objective.set_banner(OBJ_BANNER_YOU_HAVE_BALL);
                    } else {
                        self.audio_queue.push_3d(SoundId::FlagReady, pos, 0.72);
                        if is_team {
                            self.mp_objective.set_banner(if team == 0 {
                                OBJ_BANNER_RED_HAS_BALL
                            } else {
                                OBJ_BANNER_BLUE_HAS_BALL
                            });
                        } else {
                            self.mp_objective.set_banner(OBJ_BANNER_BALL_TAKEN);
                        }
                    }
                    if first_touch {
                        self.queue_announcer(SoundId::AnnPlayBall);
                    }
                    break;
                }
            }
        }
    }

    /// Full objective tactical plan shared by Local Practice (`ai.rs`) and Online `--bot-backfill` (`multiplayer.rs`).
    #[inline(never)]
    pub fn mp_objective_bot_plan(&self, biped_idx: usize) -> BotObjectivePlan {
        if biped_idx >= MAX_BIPEDS {
            return BotObjectivePlan::NONE;
        }
        let me = &self.bipeds[biped_idx];
        let my_pos = me.pos;
        match self.mp_config.mode {
            MpMode::CaptureTheFlag => {
                let team = (me.team as usize).min(1);
                let enemy_ft = 1 - team;
                let my_flag = self.mp_objective.flags[team];
                let enemy_flag = self.mp_objective.flags[enemy_ft];
                let is_defender = (biped_idx & 1) == 0;

                // 1. I am carrying the enemy flag -> sprint home to score!
                if self.mp_objective.is_carrying_flag(biped_idx) == Some(enemy_ft as u8) {
                    let priority_enemy = if my_flag.state == FLAG_CARRIED
                        && (my_flag.carrier as usize) < MAX_BIPEDS
                    {
                        Some(my_flag.carrier as usize)
                    } else {
                        None
                    };
                    // If our own flag is dropped right nearby (< 10 wu), swing over to touch-return it!
                    let goal = if my_flag.state == FLAG_DROPPED {
                        let d2 = dist_sq_obj(my_pos, my_flag.pos);
                        if d2 < 10.0 * 10.0 { my_flag.pos } else { my_flag.base_pos }
                    } else {
                        my_flag.base_pos
                    };
                    return BotObjectivePlan {
                        role: BotObjectiveRole::CtfCarryHome,
                        goal,
                        priority_enemy,
                        commit_to_goal: true,
                    };
                }

                // 2. Friendly flag is DROPPED -> instant touch-return is highest-value defensive play!
                if my_flag.state == FLAG_DROPPED {
                    let d2 = dist_sq_obj(my_pos, my_flag.pos);
                    if is_defender || d2 < 18.0 * 18.0 {
                        return BotObjectivePlan {
                            role: BotObjectiveRole::CtfReturnDropped,
                            goal: my_flag.pos,
                            priority_enemy: None,
                            commit_to_goal: true,
                        };
                    }
                }

                // 3. Friendly flag is CARRIED by an enemy -> defenders & nearby teammates hunt the carrier!
                if my_flag.state == FLAG_CARRIED && (my_flag.carrier as usize) < MAX_BIPEDS {
                    let ci = my_flag.carrier as usize;
                    let cpos = self.bipeds[ci].pos;
                    let ally_has_enemy = enemy_flag.state == FLAG_CARRIED;
                    let d_carrier2 = dist_sq_obj(my_pos, cpos);
                    let d_eflag2 = dist_sq_obj(my_pos, enemy_flag.pos);
                    if is_defender || ally_has_enemy || d_carrier2 <= d_eflag2 {
                        return BotObjectivePlan {
                            role: BotObjectiveRole::CtfInterceptCarrier,
                            goal: cpos,
                            priority_enemy: Some(ci),
                            commit_to_goal: true,
                        };
                    }
                }

                // 4. Friendly teammate is carrying the enemy flag -> active squad support!
                //    Splits teammates into Home Base Sweeper (`CtfDefendHome`), Rearguard Pursuer Interceptor,
                //    and Vanguard Pointman clearing the lane ahead — never tailgating the carrier!
                if enemy_flag.state == FLAG_CARRIED && (enemy_flag.carrier as usize) < MAX_BIPEDS {
                    let ai = enemy_flag.carrier as usize;
                    let apos = self.bipeds[ai].pos;
                    let home = my_flag.base_pos;
                    let hdx = home[0] - apos[0];
                    let hdy = home[1] - apos[1];
                    let hdist = crate::sqrtf_approx(hdx * hdx + hdy * hdy).max(0.01);
                    let hnx = hdx / hdist;
                    let hny = hdy / hdist;

                    // Scan living enemy threats: base campers (`home_threat`), lane blockers ahead
                    // (`vanguard_threat`), pursuers chasing/shooting the carrier (`pursuer_threat`),
                    // and nearest enemy anywhere for doorstep/flank overwatch (`nearest_any_enemy`).
                    let mut home_threat: Option<(usize, f32)> = None;
                    let mut vanguard_threat: Option<(usize, f32)> = None;
                    let mut pursuer_threat: Option<(usize, f32)> = None;
                    let mut nearest_any_enemy: Option<(usize, f32)> = None;
                    for oi in 0..MAX_BIPEDS {
                        let ob = &self.bipeds[oi];
                        if !ob.active || ob.health <= 0.0 || ob.team == me.team {
                            continue;
                        }
                        if ob.active_camo_ticks > 0 && ob.fire_anim_ticks == 0 && ob.hit_flash_ticks == 0 {
                            continue;
                        }
                        let dh = crate::sqrtf_approx(dist_sq_obj(ob.pos, home));
                        if dh <= 22.0 && home_threat.map_or(true, |(_, bd)| dh < bd) {
                            home_threat = Some((oi, dh));
                        }
                        let rx = ob.pos[0] - apos[0];
                        let ry = ob.pos[1] - apos[1];
                        let dc = crate::sqrtf_approx(dist_sq_obj(ob.pos, apos));
                        if nearest_any_enemy.map_or(true, |(_, bd)| dc < bd) {
                            nearest_any_enemy = Some((oi, dc));
                        }
                        let proj_ahead = rx * hnx + ry * hny;
                        let perp = (rx * (-hny) + ry * hnx).abs();
                        // Enemy ahead of the carrier along the path to home base (blocking the capture lane!)
                        if proj_ahead >= 1.5 && proj_ahead <= hdist + 6.0 && (perp <= 10.5 || dc <= 24.0) {
                            let vscore = dc + perp * 0.45;
                            if vanguard_threat.map_or(true, |(_, bs)| vscore < bs) {
                                vanguard_threat = Some((oi, vscore));
                            }
                        }
                        // Enemy chasing behind or right beside the carrier (strongly prioritize enemies targeting `ai`!)
                        let targeting_carrier = self.ai[oi].enabled && self.ai[oi].target_idx == ai as i16;
                        if dc <= 26.0 && (proj_ahead < 4.0 || targeting_carrier) {
                            let pscore = dc - if targeting_carrier { 8.0 } else { 0.0 };
                            if pursuer_threat.map_or(true, |(_, bs)| pscore < bs) {
                                pursuer_threat = Some((oi, pscore));
                            }
                        }
                    }

                    // Count living friendly non-carrier teammates and assign distinct tactical roles:
                    // - `home_guard_idx` (closest to home base when `n_allies >= 2`)
                    // - `closest_pursuer_ally` (distinct from `home_guard_idx`, closest to pursuer)
                    // - `vanguard_lead_idx` (distinct from `home_guard_idx`, farthest ahead toward home base)
                    let skip_human_allies = self.ai[biped_idx].enabled;
                    let mut n_allies = 0u32;
                    let mut closest_home_ally: Option<(usize, f32)> = None;
                    for fi in 0..MAX_BIPEDS {
                        if fi == ai {
                            continue;
                        }
                        let fb = &self.bipeds[fi];
                        if !fb.active || fb.health <= 0.0 || fb.team != me.team {
                            continue;
                        }
                        if skip_human_allies && !self.ai[fi].enabled {
                            continue;
                        }
                        n_allies += 1;
                        let fd_h = dist_sq_obj(fb.pos, home);
                        if closest_home_ally.map_or(true, |(_, bd)| fd_h < bd) {
                            closest_home_ally = Some((fi, fd_h));
                        }
                    }
                    let home_guard_idx = if n_allies >= 2 {
                        closest_home_ally.map(|(fi, _)| fi)
                    } else {
                        None
                    };
                    let mut closest_pursuer_ally: Option<(usize, f32)> = None;
                    let mut vanguard_lead_ally: Option<(usize, f32)> = None;
                    let p_ref = pursuer_threat.map(|(pi, _)| self.bipeds[pi].pos);
                    for fi in 0..MAX_BIPEDS {
                        if fi == ai || home_guard_idx == Some(fi) {
                            continue;
                        }
                        let fb = &self.bipeds[fi];
                        if !fb.active || fb.health <= 0.0 || fb.team != me.team {
                            continue;
                        }
                        if skip_human_allies && !self.ai[fi].enabled {
                            continue;
                        }
                        if let Some(pp) = p_ref {
                            let fd_p = dist_sq_obj(fb.pos, pp);
                            if closest_pursuer_ally.map_or(true, |(_, bd)| fd_p < bd) {
                                closest_pursuer_ally = Some((fi, fd_p));
                            }
                        }
                        let fahead = (fb.pos[0] - apos[0]) * hnx + (fb.pos[1] - apos[1]) * hny;
                        if vanguard_lead_ally.map_or(true, |(_, ba)| fahead > ba) {
                            vanguard_lead_ally = Some((fi, fahead));
                        }
                    }

                    // Role A: Home Base Sweeper / Flag Guard (1 teammate when squad has >= 2 support bots)
                    // Keeps our own flag safe at base and eliminates base campers before the carrier arrives!
                    if home_guard_idx == Some(biped_idx) {
                        if let Some((ht, _)) = home_threat {
                            let htp = self.bipeds[ht].pos;
                            return BotObjectivePlan {
                                role: BotObjectiveRole::CtfDefendHome,
                                goal: htp,
                                priority_enemy: Some(ht),
                                commit_to_goal: dist_sq_obj(my_pos, htp) > 12.0 * 12.0,
                            };
                        }
                        if let Some((vt, _)) = vanguard_threat {
                            let vtp = self.bipeds[vt].pos;
                            if dist_sq_obj(vtp, home) <= dist_sq_obj(vtp, apos) + 16.0 {
                                return BotObjectivePlan {
                                    role: BotObjectiveRole::CtfDefendHome,
                                    goal: vtp,
                                    priority_enemy: Some(vt),
                                    commit_to_goal: dist_sq_obj(my_pos, vtp) > 12.0 * 12.0,
                                };
                            }
                        }
                        let screen_d = (hdist * 0.24).clamp(4.0, 12.0);
                        let guard_pt = [home[0] - hnx * screen_d, home[1] - hny * screen_d, home[2]];
                        return BotObjectivePlan {
                            role: BotObjectiveRole::CtfDefendHome,
                            goal: guard_pt,
                            priority_enemy: vanguard_threat.or(pursuer_threat).map(|(ti, _)| ti),
                            commit_to_goal: dist_sq_obj(my_pos, guard_pt) > 9.0 * 9.0,
                        };
                    }

                    // Role B: Rearguard Interceptor (cut off & fight enemies chasing/shooting the carrier!)
                    let assigned_rearguard = if let Some((pt, _)) = pursuer_threat {
                        let p_closer_than_v = vanguard_threat.map_or(true, |(_, vs)| {
                            dist_sq_obj(self.bipeds[pt].pos, apos) <= vs * vs
                        });
                        (n_allies >= 3 && closest_pursuer_ally.map(|(fi, _)| fi) == Some(biped_idx))
                            || vanguard_threat.is_none()
                            || (n_allies <= 2 && p_closer_than_v)
                    } else {
                        false
                    };
                    if assigned_rearguard {
                        if let Some((pt, _)) = pursuer_threat {
                            let ppos = self.bipeds[pt].pos;
                            // Step aggressively between pursuer & carrier to screen and engage them directly!
                            let intercept = [
                                ppos[0] + (apos[0] - ppos[0]) * 0.25,
                                ppos[1] + (apos[1] - ppos[1]) * 0.25,
                                ppos[2],
                            ];
                            return BotObjectivePlan {
                                role: BotObjectiveRole::CtfEscortCarrier,
                                goal: intercept,
                                priority_enemy: Some(pt),
                                commit_to_goal: dist_sq_obj(my_pos, ppos) > 12.0 * 12.0,
                            };
                        }
                    }

                    // Role C: Vanguard Pointman / Path-Clearer (push AHEAD of the carrier to eliminate blockers!)
                    if let Some((vt, _)) = vanguard_threat {
                        let vpos = self.bipeds[vt].pos;
                        return BotObjectivePlan {
                            role: BotObjectiveRole::CtfEscortCarrier,
                            goal: vpos,
                            priority_enemy: Some(vt),
                            commit_to_goal: dist_sq_obj(my_pos, vpos) > 12.0 * 12.0,
                        };
                    }
                    if let Some((ht, _)) = home_threat {
                        let hpos = self.bipeds[ht].pos;
                        return BotObjectivePlan {
                            role: BotObjectiveRole::CtfEscortCarrier,
                            goal: hpos,
                            priority_enemy: Some(ht),
                            commit_to_goal: dist_sq_obj(my_pos, hpos) > 12.0 * 12.0,
                        };
                    }

                    // Carrier is on home base's doorstep (< 6.5 wu): don't pile onto the flag stand —
                    // screen outward toward the nearest living enemy so the carrier can score cleanly!
                    if hdist < 6.5 {
                        if let Some((ne, _)) = nearest_any_enemy {
                            let npos = self.bipeds[ne].pos;
                            let screen_pt = [
                                apos[0] + (npos[0] - apos[0]) * 0.45,
                                apos[1] + (npos[1] - apos[1]) * 0.45,
                                npos[2],
                            ];
                            return BotObjectivePlan {
                                role: BotObjectiveRole::CtfEscortCarrier,
                                goal: screen_pt,
                                priority_enemy: Some(ne),
                                commit_to_goal: dist_sq_obj(my_pos, screen_pt) > 10.0 * 10.0,
                            };
                        }
                    }

                    // Lane is currently clear -> primary escort scouts AHEAD of the carrier toward home base
                    // (clearing corners ahead without body-blocking doorways); a 2nd escort screens the flank/rear!
                    let tight_indoor = matches!(
                        self.script_vm.mission_id,
                        pack_format::campaign::CHILL_OUT_MISSION_ID
                            | pack_format::campaign::BATTLE_CREEK_MISSION_ID
                            | pack_format::campaign::WIZARD_MISSION_ID
                            | pack_format::campaign::DAMNATION_MISSION_ID
                    );
                    let is_secondary_overwatch = n_allies >= 3 && vanguard_lead_ally.map(|(fi, _)| fi) != Some(biped_idx);
                    if is_secondary_overwatch {
                        if let Some((ne, nd)) = nearest_any_enemy {
                            if nd <= 38.0 {
                                let npos = self.bipeds[ne].pos;
                                let flank_screen = [
                                    apos[0] + (npos[0] - apos[0]) * 0.55,
                                    apos[1] + (npos[1] - apos[1]) * 0.55,
                                    npos[2],
                                ];
                                return BotObjectivePlan {
                                    role: BotObjectiveRole::CtfEscortCarrier,
                                    goal: flank_screen,
                                    priority_enemy: Some(ne),
                                    commit_to_goal: dist_sq_obj(my_pos, flank_screen) > 11.0 * 11.0,
                                };
                            }
                        }
                        let lat_sign = if (biped_idx & 1) == 0 { 1.0f32 } else { -1.0f32 };
                        let flank_pt = if tight_indoor {
                            [apos[0] + hnx * 3.5, apos[1] + hny * 3.5, apos[2]]
                        } else {
                            [
                                apos[0] + hnx * 2.5 - hny * (6.2 * lat_sign),
                                apos[1] + hny * 2.5 + hnx * (6.2 * lat_sign),
                                apos[2],
                            ]
                        };
                        return BotObjectivePlan {
                            role: BotObjectiveRole::CtfEscortCarrier,
                            goal: flank_pt,
                            priority_enemy: nearest_any_enemy.map(|(ne, _)| ne),
                            commit_to_goal: dist_sq_obj(my_pos, flank_pt) > 10.0 * 10.0,
                        };
                    }

                    let lead = (hdist * 0.45).clamp(5.0, 12.5).min((hdist - 1.5).max(1.5));
                    let lat_sign = if (biped_idx & 1) == 0 { 1.0f32 } else { -1.0f32 };
                    let lat = if tight_indoor { 0.0 } else { 2.4 * lat_sign };
                    let vanguard_pt = [
                        apos[0] + hnx * lead - hny * lat,
                        apos[1] + hny * lead + hnx * lat,
                        apos[2] + (home[2] - apos[2]) * (lead / hdist).clamp(0.0, 1.0),
                    ];
                    let my_ahead = (my_pos[0] - apos[0]) * hnx + (my_pos[1] - apos[1]) * hny;
                    return BotObjectivePlan {
                        role: BotObjectiveRole::CtfEscortCarrier,
                        goal: vanguard_pt,
                        priority_enemy: None,
                        commit_to_goal: my_ahead < 3.5 || dist_sq_obj(my_pos, vanguard_pt) > 11.0 * 11.0,
                    };
                }

                // 5. Enemy flag is DROPPED -> rush to grab & continue the run!
                if enemy_flag.state == FLAG_DROPPED {
                    let d2 = dist_sq_obj(my_pos, enemy_flag.pos);
                    if !is_defender || d2 < 20.0 * 20.0 {
                        return BotObjectivePlan {
                            role: BotObjectiveRole::CtfAttackFlag,
                            goal: enemy_flag.pos,
                            priority_enemy: None,
                            commit_to_goal: true,
                        };
                    }
                }

                // 6. Both flags at base -> attackers push enemy flag; defenders screen near home base!
                if !is_defender {
                    BotObjectivePlan {
                        role: BotObjectiveRole::CtfAttackFlag,
                        goal: enemy_flag.pos,
                        priority_enemy: None,
                        commit_to_goal: true,
                    }
                } else {
                    // Find closest enemy threatening our base (`< 18 wu` from our flag)
                    let mut threat: Option<(usize, f32)> = None;
                    for oi in 0..MAX_BIPEDS {
                        let ob = &self.bipeds[oi];
                        if !ob.active || ob.health <= 0.0 || ob.team == me.team {
                            continue;
                        }
                        let bd2 = dist_sq_obj(ob.pos, my_flag.base_pos);
                        if bd2 < 18.0 * 18.0 && threat.map_or(true, |(_, td)| bd2 < td) {
                            threat = Some((oi, bd2));
                        }
                    }
                    let guard_pt = if let Some((ti, _)) = threat {
                        self.bipeds[ti].pos
                    } else {
                        let b = my_flag.base_pos;
                        let e = enemy_flag.base_pos;
                        [b[0] + (e[0] - b[0]) * 0.16, b[1] + (e[1] - b[1]) * 0.16, b[2]]
                    };
                    BotObjectivePlan {
                        role: BotObjectiveRole::CtfDefendHome,
                        goal: guard_pt,
                        priority_enemy: threat.map(|(ti, _)| ti),
                        commit_to_goal: dist_sq_obj(my_pos, my_flag.base_pos) > 14.0 * 14.0,
                    }
                }
            }
            MpMode::KingOfTheHill | MpMode::CrazyKing => {
                let hill = self.mp_objective.active_hill(self.script_vm.mission_id);
                // Priority enemy = closest living enemy currently inside the active hill (break hill control!).
                let mut hill_enemy: Option<(usize, f32)> = None;
                for oi in 0..MAX_BIPEDS {
                    if oi == biped_idx {
                        continue;
                    }
                    let ob = &self.bipeds[oi];
                    if !ob.active || ob.health <= 0.0 {
                        continue;
                    }
                    if self.mp_config.mode.is_team() && ob.team == me.team {
                        continue;
                    }
                    if hill.contains_point(ob.pos) {
                        let d2 = dist_sq_obj(my_pos, ob.pos);
                        if hill_enemy.map_or(true, |(_, bd)| d2 < bd) {
                            hill_enemy = Some((oi, d2));
                        }
                    }
                }
                if hill.contains_point(my_pos) {
                    BotObjectivePlan {
                        role: BotObjectiveRole::KothHoldHill,
                        goal: hill.nav_target,
                        priority_enemy: hill_enemy.map(|(i, _)| i),
                        commit_to_goal: false,
                    }
                } else {
                    BotObjectivePlan {
                        role: BotObjectiveRole::KothPushHill,
                        goal: hill.nav_target,
                        priority_enemy: hill_enemy.map(|(i, _)| i),
                        commit_to_goal: true,
                    }
                }
            }
            MpMode::Oddball | MpMode::TeamOddball => {
                let is_team = self.mp_config.mode.is_team();
                let ball = self.mp_objective.ball;

                // 1. I am carrying the Oddball skull -> survive, evade mid-range threats, bash close attackers!
                if self.mp_objective.is_carrying_ball(biped_idx) {
                    let mut closest_enemy: Option<(usize, f32)> = None;
                    for oi in 0..MAX_BIPEDS {
                        if oi == biped_idx { continue; }
                        let ob = &self.bipeds[oi];
                        if !ob.active || ob.health <= 0.0 { continue; }
                        if is_team && ob.team == me.team { continue; }
                        let d2 = dist_sq_obj(my_pos, ob.pos);
                        if closest_enemy.map_or(true, |(_, bd)| d2 < bd) {
                            closest_enemy = Some((oi, d2));
                        }
                    }
                    // Pick an evasive anchor away from the closest attacker (or home base in Team Oddball)
                    let goal = if is_team {
                        let bases = ctf_flag_bases(self.script_vm.mission_id);
                        bases[(me.team as usize).min(1)]
                    } else if let Some((ei, d2)) = closest_enemy {
                        let ep = self.bipeds[ei].pos;
                        if d2 < 4.5 * 4.5 {
                            ep // close enough to skull-bash!
                        } else {
                            // Kite toward the farthest Oddball spawn point from the attacker
                            let spawns = oddball_spawns(self.script_vm.mission_id);
                            let mut best_sp = spawns[0];
                            let mut best_d2 = -1.0f32;
                            for &sp in spawns {
                                let ed2 = dist_sq_obj(sp, ep);
                                if ed2 > best_d2 {
                                    best_d2 = ed2;
                                    best_sp = sp;
                                }
                            }
                            best_sp
                        }
                    } else {
                        oddball_spawns(self.script_vm.mission_id)[0]
                    };
                    return BotObjectivePlan {
                        role: BotObjectiveRole::OddballHold,
                        goal,
                        priority_enemy: closest_enemy.and_then(|(ei, d2)| (d2 < 6.0 * 6.0).then_some(ei)),
                        commit_to_goal: true,
                    };
                }

                // 2. Skull is carried by someone else -> escort teammate in Team Oddball, else hunt carrier!
                if ball.state == FLAG_CARRIED && (ball.carrier as usize) < MAX_BIPEDS {
                    let ci = ball.carrier as usize;
                    let cb = &self.bipeds[ci];
                    if is_team && cb.team == me.team {
                        // Find closest enemy threatening our ball carrier
                        let mut threat: Option<(usize, f32)> = None;
                        for oi in 0..MAX_BIPEDS {
                            let ob = &self.bipeds[oi];
                            if !ob.active || ob.health <= 0.0 || ob.team == me.team { continue; }
                            let d2 = dist_sq_obj(ob.pos, cb.pos);
                            if d2 < 24.0 * 24.0 && threat.map_or(true, |(_, bd)| d2 < bd) {
                                threat = Some((oi, d2));
                            }
                        }
                        let goal = if let Some((ti, _)) = threat {
                            self.bipeds[ti].pos
                        } else {
                            cb.pos
                        };
                        return BotObjectivePlan {
                            role: BotObjectiveRole::OddballEscort,
                            goal,
                            priority_enemy: threat.map(|(ti, _)| ti),
                            commit_to_goal: dist_sq_obj(my_pos, cb.pos) > 10.0 * 10.0,
                        };
                    }
                    return BotObjectivePlan {
                        role: BotObjectiveRole::OddballIntercept,
                        goal: cb.pos,
                        priority_enemy: Some(ci),
                        commit_to_goal: true,
                    };
                }

                // 3. Skull is loose on the floor -> sprint to grab it!
                BotObjectivePlan {
                    role: BotObjectiveRole::OddballChase,
                    goal: ball.pos,
                    priority_enemy: None,
                    commit_to_goal: true,
                }
            }
            _ => BotObjectivePlan::NONE,
        }
    }

    /// Objective navigation waypoint for AI bots in CTF, King of the Hill & Oddball (`None` in Slayer).
    pub fn mp_objective_bot_goal(&self, biped_idx: usize) -> Option<[f32; 3]> {
        let plan = self.mp_objective_bot_plan(biped_idx);
        if plan.role == BotObjectiveRole::None {
            None
        } else {
            Some(plan.goal)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotObjectiveRole {
    None,
    CtfCarryHome,
    CtfReturnDropped,
    CtfInterceptCarrier,
    CtfEscortCarrier,
    CtfDefendHome,
    CtfAttackFlag,
    KothPushHill,
    KothHoldHill,
    OddballHold,
    OddballChase,
    OddballIntercept,
    OddballEscort,
}

#[derive(Clone, Copy, Debug)]
pub struct BotObjectivePlan {
    pub role: BotObjectiveRole,
    pub goal: [f32; 3],
    pub priority_enemy: Option<usize>,
    pub commit_to_goal: bool,
}

impl BotObjectivePlan {
    pub const NONE: Self = Self {
        role: BotObjectiveRole::None,
        goal: [0.0; 3],
        priority_enemy: None,
        commit_to_goal: false,
    };
}

#[inline]
fn dist_sq_obj(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

#[cfg(test)]
mod oddball_and_sidewinder_tests {
    extern crate std;
    use super::*;
    use crate::controls::ControlValues;
    use pack_format::campaign::{MpMode, SIDEWINDER_MISSION_ID};
    use std::boxed::Box;

    #[test]
    fn oddball_pickup_scoring_drop_reset_and_wire_roundtrip() {
        let mut w = Box::new(World::new([0.0, 0.0, 0.0], 0.0));
        w.script_vm.mission_id = SIDEWINDER_MISSION_ID;
        w.mp_config.mode = MpMode::Oddball;
        w.mp_config.score_limit = 3;
        w.init_mp_objective();

        let sp0 = oddball_spawns(SIDEWINDER_MISSION_ID)[0];
        assert_eq!(w.mp_objective.ball.state, FLAG_AT_BASE);
        assert_eq!(w.mp_objective.ball.pos, sp0);

        // Move player right onto skull -> instant pickup + FP skull state
        w.bipeds[0].pos = sp0;
        w.bipeds[0].active = true;
        w.bipeds[0].health = 100.0;
        w.step_mp_objective(1, 1, Some(CollisionWorld::EMPTY));
        assert!(w.mp_objective.is_carrying_ball(0));
        assert!(w.fp_weapon.carrying_ball);

        // Hold for 60 ticks (2 seconds) -> 2 points
        for _ in 0..60 {
            w.step_mp_objective(1, 1, Some(CollisionWorld::EMPTY));
        }
        assert_eq!(w.mp_objective.ball_seconds[0], 2);
        assert_eq!(w.mp_winner, -1);

        // Wire round-trip preserves carrier, position & scores
        let wire = w.mp_objective.to_wire(MpMode::Oddball, 4);
        let mut mirror = Box::new(World::new([0.0, 0.0, 0.0], 0.0));
        mirror.script_vm.mission_id = SIDEWINDER_MISSION_ID;
        mirror.mp_config.mode = MpMode::Oddball;
        mirror.init_mp_objective();
        mirror.apply_wire_objective(true, wire);
        assert!(mirror.mp_objective.is_carrying_ball(0));
        assert_eq!(mirror.mp_objective.ball_seconds[0], 2);

        // Manual alive drop tosses skull forward clear of pickup radius
        assert!(w.drop_carried_flag(0, None));
        assert!(!w.mp_objective.is_carrying_ball(0));
        assert!(!w.fp_weapon.carrying_ball);
        assert_eq!(w.mp_objective.ball.state, FLAG_DROPPED);
        assert_eq!(w.mp_objective.ball.reset_ticks, ODDBALL_DROP_RESET_TICKS);

        // Leaving dropped skull untouched for 40s (1200 ticks) resets it to next spawn
        w.bipeds[0].pos = [sp0[0] + 15.0, sp0[1], sp0[2]];
        for _ in 0..ODDBALL_DROP_RESET_TICKS {
            w.step_mp_objective(1, 1, Some(CollisionWorld::EMPTY));
        }
        assert_eq!(w.mp_objective.ball.state, FLAG_AT_BASE);
        assert_eq!(w.mp_objective.ball_spawn_idx, 1);
        assert_eq!(w.mp_objective.ball.pos, oddball_spawns(SIDEWINDER_MISSION_ID)[1]);

        // Pick up again and hold 1 more second to reach score_limit=3 and win
        w.bipeds[0].pos = w.mp_objective.ball.pos;
        for _ in 0..31 {
            w.step_mp_objective(1, 1, Some(CollisionWorld::EMPTY));
        }
        assert_eq!(w.mp_objective.ball_seconds[0], 3);
        assert_eq!(w.mp_winner, 0);
    }

    #[test]
    fn team_oddball_sums_team_hold_and_wins() {
        let mut w = Box::new(World::new([0.0, 0.0, 0.0], 0.0));
        w.script_vm.mission_id = SIDEWINDER_MISSION_ID;
        w.mp_config.mode = MpMode::TeamOddball;
        w.mp_config.score_limit = 2;
        w.init_mp_objective();

        let sp0 = oddball_spawns(SIDEWINDER_MISSION_ID)[0];
        w.bipeds[0].active = true;
        w.bipeds[0].team = 1; // Blue team
        w.bipeds[0].health = 100.0;
        w.bipeds[0].pos = sp0;

        for _ in 0..61 {
            w.step_mp_objective(1, 1, Some(CollisionWorld::EMPTY));
        }
        assert_eq!(w.mp_objective.ball_team_scores[1], 2);
        assert_eq!(w.mp_scores[1], 2);
        assert_eq!(w.mp_winner, 1);
    }

    #[test]
    fn sidewinder_spawns_eight_vehicles_and_red_reticle_detects_occupied_enemy_vehicle() {
        let mut w = Box::new(World::new([0.0, 0.0, 0.0], 0.0));
        w.script_vm.mission_id = SIDEWINDER_MISSION_ID;
        w.mp_config.mode = MpMode::TeamSlayer;
        w.mp_config.team1_bots = 2;
        w.mp_config.team2_bots = 2;
        let spawned = w.spawn_sidewinder_bots();
        assert!(spawned >= 4);
        let active_vehs = w.vehicles.iter().filter(|v| v.active).count();
        assert_eq!(active_vehs, 8, "Sidewinder must spawn 8 retail vehicles (2 Hogs, 4 Ghosts, 2 Scorpions)");

        // Place player at origin aiming +X, Warthog 10 wu ahead (inside AR RRR 14.0 wu)
        w.bipeds[0].pos = [0.0, 0.0, 0.0];
        w.bipeds[0].yaw = 0.0;
        w.bipeds[0].pitch = 0.0;
        w.bipeds[0].team = 0;
        // Disable all bots except bot 1, move all vehicles away except vehicle 0
        for i in 1..MAX_BIPEDS {
            w.bipeds[i].active = false;
        }
        for v in &mut w.vehicles {
            v.active = false;
            v.seats = [-1; 3];
        }
        w.vehicles[0].active = true;
        w.vehicles[0].kind = crate::vehicle::VehicleKind::Warthog;
        w.vehicles[0].health = 200.0;
        w.vehicles[0].pos = [7.0, 0.0, 0.0];

        // 1. Unoccupied Warthog -> NO red reticle
        w.bipeds[0].pos = [0.0, 0.0, 0.0];
        w.bipeds[0].vel = [0.0; 3];
        w.tick_controls_world(ControlValues::default(), CollisionWorld::EMPTY);
        assert!(!w.aim_assist_active, "Empty vehicle should not trigger red reticle");

        // 2. Friendly teammate driving Warthog -> NO red reticle
        w.bipeds[0].pos = [0.0, 0.0, 0.0];
        w.bipeds[0].vel = [0.0; 3];
        w.vehicles[0].pos = [7.0, 0.0, 0.0];
        w.bipeds[1].active = true;
        w.bipeds[1].health = 100.0;
        w.bipeds[1].team = 0;
        w.bipeds[1].pos = [7.0, 0.0, 0.5];
        w.vehicles[0].seats[0] = 1;
        w.tick_controls_world(ControlValues::default(), CollisionWorld::EMPTY);
        assert!(!w.aim_assist_active, "Friendly-occupied vehicle should not trigger red reticle");

        // 3. Enemy driving Warthog inside AR RRR (7.0 wu <= 8.0 wu) -> RED RETICLE ON!
        w.bipeds[0].pos = [0.0, 0.0, 0.0];
        w.bipeds[0].vel = [0.0; 3];
        w.vehicles[0].pos = [7.0, 0.0, 0.0];
        w.bipeds[1].team = 1;
        w.tick_controls_world(ControlValues::default(), CollisionWorld::EMPTY);
        assert!(w.aim_assist_active, "Enemy-occupied vehicle within RRR must trigger red reticle");
    }
}
