//! Phase 6 Vehicles (`#![no_std]`, zero `alloc`, zero `f64` in hot loops):
//! - Warthog (4-wheel suspension ground clamp, camera-steered driving, handbrake slide, roadkill,
//!   3 seats: Driver / Gunner LAAG Chaingun / Passenger, AI Marine gunner auto-board & shoot)
//! - Banshee (3D flight, thrust, boost, twin plasma cannons, AI patrol flight)
//! - Pelican & Covenant Spirit Dropships (scripted flight waypoints & troop unload)

use crate::ai::{TEAM_COVENANT, TEAM_HUMAN};
use crate::collision::{raycast_world, resolve_biped_collision_world, sphere_contact_world, CollisionWorld};
use crate::controls::ControlValues;
use crate::{lib_atan2, sim_sin_cos, ProjectileKind, World, DT, GRAVITY, MAX_BIPEDS};
use psp_math::sqrtf_approx;

pub const MAX_VEHICLES: usize = 8;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VehicleKind {
    Warthog = 0,
    Banshee = 1,
    Pelican = 2,
    CovenantDropship = 3,
    Ghost = 4,
    Scorpion = 5,
}

impl VehicleKind {
    /// Durable Halo CE vehicle hull+shield vitality (fits `ArenaVehicle::health` `u8 * 2.0 <= 510` with zero wire changes):
    /// - `Banshee`: `240.0` (1 direct Rocket destroys; resists sustained small-arms fire)
    /// - `Ghost`: `340.0` (2 direct Rockets or 2 Plasma sticks; 1 stick leaves critical smoking HP)
    /// - `Warthog`: `450.0` (2 direct Rockets or 3 Plasma sticks; shrugs off light rifle fire)
    /// - `Scorpion`: `510.0` (4 direct Rockets or 5 Plasma sticks; true main battle tank)
    #[inline]
    pub const fn max_health(self) -> f32 {
        match self {
            VehicleKind::Banshee => 240.0,
            VehicleKind::Ghost => 340.0,
            VehicleKind::Warthog => 450.0,
            VehicleKind::Scorpion => 510.0,
            VehicleKind::Pelican | VehicleKind::CovenantDropship => 600.0,
        }
    }

    /// True for playable combat vehicles that can be damaged, catch fire, and catastrophically explode.
    /// Scripted campaign dropships (`Pelican`, `CovenantDropship`) stay indestructible so missions never softlock.
    #[inline]
    pub const fn is_destructible(self) -> bool {
        matches!(
            self,
            VehicleKind::Warthog | VehicleKind::Ghost | VehicleKind::Banshee | VehicleKind::Scorpion
        )
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeatRole {
    Driver = 0,
    Gunner = 1,
    Passenger = 2,
}

#[derive(Clone, Copy, Debug)]
pub struct Vehicle {
    pub active: bool,
    pub kind: VehicleKind,
    pub team: u8,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub turret_yaw: f32,
    pub turret_pitch: f32,
    pub on_ground: bool,
    pub health: f32,
    /// Biped indices in `[Driver, Gunner, Passenger]` (`-1` = empty).
    pub seats: [i16; 3],
    pub fire_cooldown: u8,
    pub boost_cooldown: u8,
    /// Optional patrol / dropship waypoint target.
    pub has_waypoint: bool,
    pub waypoint: [f32; 3],
    pub hover_center: [f32; 3],
    pub orbit_phase: f32,
    pub unloaded_troops: bool,
    /// Ticks an AI Warthog gunner has sat idle with no driver / no target (Halo CE auto-dismount!).
    pub gunner_idle_ticks: u16,
    /// Normalized engine RPM (`0.0` = off, `0.18` = idle, `1.0` = redline) driving dynamic pitch audio!
    pub engine_rpm: f32,
    /// Cooldown ticks between tire-skid / suspension / impact audio triggers.
    pub skid_sound_cd: u8,
    pub impact_sound_cd: u8,
    /// AI Warthog driver reverse & stuck counters.
    pub ai_reverse_ticks: u8,
    pub ai_stuck_ticks: u8,
    /// Passenger AI weapon fire cooldown.
    pub passenger_fire_cd: u8,
    /// Ticks an AI bot has been driving this Warthog (auto-dismounts after ~9s in MP!).
    pub ai_drive_ticks: u16,
    /// Cooldown ticks after an AI driver exits before another AI may autonomously drive it (20s).
    pub ai_board_cd: u16,
    /// AI gunner burst shot counter (for fair short bursts + breather pause in MP).
    pub ai_burst_shots: u8,
    /// Full 3D orthonormal orientation basis (`forward` = local +X nose, `up` = local +Z roof).
    /// Eliminates gimbal lock during Warthog jumps, barrel rolls, and upside-down flips!
    pub forward: [f32; 3],
    pub up: [f32; 3],
    /// Rigid-body angular velocity in world space (`rad / tick` at 30 Hz, matching OpenCE `physics.c`).
    pub ang_vel: [f32; 3],
    /// OpenCE `vehicle.speed` powered tire target velocity (`wu / tick` at 30 Hz).
    pub drive_speed: f32,
    /// OpenCE `vehicle.turn` 4-wheel counter-steering angle (`rad`, clamped to `±30°`).
    pub steer_angle: f32,
    /// OpenCE `_object_at_rest_bit`: parked Warthogs sleep at 0 CPU cost until driven/bumped/blasted.
    pub at_rest: bool,
    /// OpenCE `upending` flip-back-upright tick counter (`0` = inactive, `1..=30` rolling upright).
    pub upending_ticks: u8,
    /// Roll direction (`+1` or `-1`) chosen from player approach side (OpenCE `players.c:1998`).
    pub upending_dir: i8,
    /// Consecutive ticks spent flipped (`up.z < 0.20`) before ejecting occupants (`bipeds.c:4248`).
    pub flipped_ticks: u8,
    /// Previous-tick tire ground compression `[FL, FR, RL, RR]` for OpenCE `> 0.30` suspension clunk audio.
    pub prev_susp_comp: [f32; 4],
    /// Terrain elevation directly underneath this vehicle (used for hovering Ghost ground contact shadow!).
    pub ground_z: f32,
    /// Blam! `vehicle.hover` (`0.0..=1.0`, ramping `±0.1/tick` toward grounded antigrav ratio for Ghost).
    pub hover: f32,
    /// Blam! `vehicle.on_ground_ticks` (consecutive ticks Ghost hull scrapes terrain for sharp-turn drift).
    pub on_ground_ticks: u8,
    /// Blam! `vehicle.airborne_ticks` (consecutive ticks Ghost is airborne for wheelie ledge-clearance fade).
    pub airborne_ticks: u8,
    /// Blam! `vehicle.turn` (`wu/tick`) for Scorpion differential tread steering (`left = speed - turn`, `right = speed + turn`).
    pub tread_turn: f32,
    /// Original spawn transform for MP vehicle respawns (void fall / destruction / 45s abandoned).
    pub spawn_pos: [f32; 3],
    pub spawn_yaw: f32,
    pub respawn_ticks: u16,
    pub abandoned_ticks: u16,
    /// Monotonic 4-bit (`0..16`) primary rapid-fire weapon shot counter synced over `ArenaVehicle`
    /// so online clients never miss or drop sustained Ghost / Banshee / Warthog LAAG / Scorpion MG SFX.
    pub fire_seq: u8,
}

/// Retail Blood Gulch MP vehicle placements: all 8 vehicles placed strictly on exact retail Xbox
/// `bloodgulch.map` `scnr` open-ground pads (2 Warthogs + 2 Ghosts + 2 Scorpions + 2 Banshees —
/// every vehicle spawns on open grass beside/behind Red & Blue Base, NEVER on top of base roofs!).
pub const BLOOD_GULCH_MP_VEHICLES: [(VehicleKind, [f32; 3], f32); 8] = [
    (VehicleKind::Warthog, [102.31, -144.63, 0.58], 1.90),
    (VehicleKind::Warthog, [29.14, -90.83, 0.29], -0.85),
    (VehicleKind::Ghost, [82.22, -153.99, 0.17], 2.01),
    (VehicleKind::Ghost, [51.11, -89.98, 0.46], -2.11),
    (VehicleKind::Scorpion, [95.46, -174.39, 0.75], 1.61),
    (VehicleKind::Scorpion, [40.38, -63.96, 0.91], -1.61),
    (VehicleKind::Banshee, [104.69, -149.32, 0.35], 1.87),
    (VehicleKind::Banshee, [26.99, -86.83, 0.55], -0.78),
];

/// Retail Sidewinder MP vehicle placements: exact 8 retail Xbox `sidewinder.map` `scnr.vehicles`
/// placements (2 Warthogs + 4 Ghosts + 2 Scorpions on Red & Blue base snow aprons).
pub const SIDEWINDER_MP_VEHICLES: [(VehicleKind, [f32; 3], f32); 8] = [
    (VehicleKind::Warthog, [30.10, -30.77, -3.69], 1.529),
    (VehicleKind::Warthog, [-31.89, -26.67, -3.84], 1.578),
    (VehicleKind::Ghost, [23.35, -30.70, -3.72], 1.440),
    (VehicleKind::Ghost, [36.82, -30.71, -3.80], 1.520),
    (VehicleKind::Ghost, [-38.32, -25.89, -3.58], 1.633),
    (VehicleKind::Ghost, [-25.50, -26.16, -3.84], 1.357),
    (VehicleKind::Scorpion, [-31.96, -20.58, -3.83], 1.628),
    (VehicleKind::Scorpion, [30.46, -24.41, -3.44], 1.582),
];

/// Retail Xbox `bloodgulch.map` `warthog.phys` + OpenCE `physics.c` constants (30 Hz tick units),
/// tuned for planted, weighty off-road driving (heavy suspension bounce + slight rear tail-slide
/// without erratic tumbling or sky launches).
const WARTHOG_MASS: f32 = 5000.0;
const WARTHOG_COM: [f32; 3] = [0.1069, 0.0, 0.3218];
// Balanced local inverse inertia matrix (X=fwd, Y=left, Z=up): allows realistic corner lean and
// explosive barrel rolls without tipping over on normal turns or bumps.
const WARTHOG_INV_IXX: f32 = 0.001200;
const WARTHOG_INV_IYY: f32 = 0.000520;
const WARTHOG_INV_IZZ: f32 = 0.001050;
const WARTHOG_INV_IXZ: f32 = -0.000035;
// Heavy off-road gravity matched to `halo-sim` scale (`-6.1 wu/s^2`): keeps the Warthog heavy and
// planted over Blood Gulch dunes with brief punchy hops instead of floaty moon-gravity flying!
const HALO_GRAVITY_TICK: f32 = 0.0068;
const WARTHOG_GROUND_DEPTH: f32 = 0.240;
const WARTHOG_GROUND_DAMP: f32 = 0.135;
const WARTHOG_GROUND_FRICTION: f32 = 0.20;
const WARTHOG_GROUND_K0: f32 = 0.50;
const WARTHOG_GROUND_K1: f32 = 0.7071;
const WARTHOG_AIR_FRICTION: f32 = 0.0030;
const WARTHOG_MAX_TURN_RAD: f32 = 0.5235988; // 30 deg max 4-wheel counter-steer (tapers smoothly with speed)
const WARTHOG_TURN_RATE_TICK: f32 = 0.100; // crisp, controllable Halo CE steering on PSP analog nub

/// Retail Halo CE Blam! `global_gravity` (`0.0035651792 wu/tick^2` = `3.2087 wu/s^2`, `physics.c:287`).
const BLAM_GRAVITY_TICK: f32 = 0.0035651792;

/// Retail Xbox `bloodgulch.map` `ghost_mp.vehi` / `ghost.phys` + `vehicles.c:update_alien_scout_physics` constants (30 Hz):
const GHOST_MAX_SPEED_TICK: f32 = 0.248; // 7.44 wu/s (snappy CE hover top speed; NO Halo-2 boost surge!)
const GHOST_MAX_ACCEL_TICK: f32 = 0.0095; // 8.55 wu/s^2 (crisp CE launch while keeping authentic sideways drift!)
const GHOST_AIR_FRICTION: f32 = 0.0025; // retail `ghost.phys` air drag per tick
const GHOST_YAW_ACCEL_TICK: f32 = 0.0034906587; // exact `vehicles.c:2199` (0.2 deg/tick^2)
const GHOST_YAW_DESIRED_K: f32 = 0.0069813174; // exact `vehicles.c:2192` (2 * GHOST_YAW_ACCEL_TICK)
const GHOST_WHEELIE_PITCH_TORQUE: f32 = -0.005817764; // exact `vehicles.c:2308` (negative around +left = nose UP!)
const GHOST_WHEELIE_LIFT_ACCEL: f32 = 0.004; // exact `vehicles.c:2315` upward hover lift (wu/tick^2)
const GHOST_SHARP_TURN_RAD: f32 = 0.7853982; // exact `vehicles.c:2172` (45 deg)

/// Retail Xbox `b40.map` `banshee.vehi` / `banshee.phys` + `vehicles.c:update_alien_fighter_physics_new` constants (30 Hz):
const BANSHEE_MAX_FWD_TICK: f32 = 0.220; // 6.60 wu/s (NO Halo-2 boost & NO lateral drone-strafe!)
const BANSHEE_MAX_REV_TICK: f32 = 0.030; // 0.90 wu/s hover-stall reverse
const BANSHEE_ACCEL_TICK: f32 = 0.008; // 7.20 wu/s^2
const BANSHEE_DECEL_TICK: f32 = 0.016; // 14.40 wu/s^2
const BANSHEE_BANK_ANGLE: f32 = 1.5707964; // 90 deg aerodynamic bank scale (`unknown308`)
const BANSHEE_MAX_PITCH_RATE: f32 = 0.200; // 0.200 rad/tick (`unknown314`)
const BANSHEE_PITCH_BIAS: f32 = 0.2617994; // +15 deg natural nose-high flight attitude (`unknown364`)

/// Retail Xbox `bloodgulch.map` `scorpion_mp.vehi` / `scorpion.phys` + `vehicles.c:update_human_tank_physics` constants (30 Hz):
const SCORPION_MAX_FWD_TICK: f32 = 0.140; // 4.20 wu/s
const SCORPION_MAX_REV_TICK: f32 = 0.120; // 3.60 wu/s
const SCORPION_ACCEL_TICK: f32 = 0.002; // 1.80 wu/s^2 (20-ton heavy inertia!)
const SCORPION_DECEL_TICK: f32 = 0.006; // 5.40 wu/s^2
const SCORPION_AIR_FRICTION: f32 = 0.001; // retail `scorpion.phys` air drag per tick
const SCORPION_TREAD_HALF_WIDTH: f32 = 0.85; // wu from hull centerline to left/right treads

struct WarthogMassPoint {
    pos: [f32; 3], // model-origin local space (X=fwd, Y=left, Z=up)
    radius: f32,
    mass: f32,
    fpar: f32,
    fperp: f32,
    /// 0 = front powered tire (+steer/2), 1 = rear powered tire (-steer/2), 2 = rigid hull/bumper/turret
    kind: u8,
    metallic: bool,
}

/// Exact 15 retail `bloodgulch.map` `warthog.phys` mass points (sum of mass = 5000.0).
/// Front tires have planted grip (`fperp = 0.66`) while rear tires stay slightly looser (`0.52`,
/// dropping to `0.18` on `[X]` handbrake) for controllable Halo CE off-road powerslides.
const WARTHOG_MASS_POINTS: [WarthogMassPoint; 15] = [
    // [0..4] 4 Powered Tires (front-heavy 612.2 vs rear 306.1, 4-wheel counter-steering!)
    WarthogMassPoint { pos: [ 0.670,  0.380, 0.200], radius: 0.260, mass: 612.245, fpar: 1.10, fperp: 0.66, kind: 0, metallic: false }, // FL
    WarthogMassPoint { pos: [ 0.670, -0.380, 0.200], radius: 0.260, mass: 612.245, fpar: 1.10, fperp: 0.66, kind: 0, metallic: false }, // FR
    WarthogMassPoint { pos: [-0.630,  0.380, 0.200], radius: 0.260, mass: 306.122, fpar: 0.74, fperp: 0.52, kind: 1, metallic: false }, // RL
    WarthogMassPoint { pos: [-0.630, -0.380, 0.200], radius: 0.260, mass: 306.122, fpar: 0.74, fperp: 0.52, kind: 1, metallic: false }, // RR
    // [4..8] 4 Bumpers (angled off-road approach clearance so hills ride on the 4 tires, while walls/rocks smash solid!)
    WarthogMassPoint { pos: [ 0.848,  0.165, 0.395], radius: 0.260, mass: 204.082, fpar: 1.00, fperp: 1.00, kind: 2, metallic: true  },
    WarthogMassPoint { pos: [ 0.848, -0.165, 0.395], radius: 0.260, mass: 204.082, fpar: 1.00, fperp: 1.00, kind: 2, metallic: true  },
    WarthogMassPoint { pos: [-0.777,  0.186, 0.435], radius: 0.260, mass: 204.082, fpar: 1.00, fperp: 1.00, kind: 2, metallic: true  },
    WarthogMassPoint { pos: [-0.777, -0.186, 0.435], radius: 0.260, mass: 204.082, fpar: 1.00, fperp: 1.00, kind: 2, metallic: true  },
    // [8..10] Hull Bottom Middle (protects belly against pointed rocks & sharp dune crests!)
    WarthogMassPoint { pos: [ 0.001,  0.181, 0.425], radius: 0.260, mass: 612.245, fpar: 1.00, fperp: 1.00, kind: 2, metallic: false },
    WarthogMassPoint { pos: [ 0.001, -0.181, 0.425], radius: 0.260, mass: 612.245, fpar: 1.00, fperp: 1.00, kind: 2, metallic: false },
    // [10..14] Rollcage / Hull Top (metallic sparks on rollover!)
    WarthogMassPoint { pos: [ 0.426,  0.165, 0.520], radius: 0.280, mass: 306.122, fpar: 1.00, fperp: 1.00, kind: 2, metallic: true  },
    WarthogMassPoint { pos: [ 0.426, -0.165, 0.520], radius: 0.280, mass: 306.122, fpar: 1.00, fperp: 1.00, kind: 2, metallic: true  },
    WarthogMassPoint { pos: [-0.411,  0.215, 0.480], radius: 0.280, mass: 204.082, fpar: 1.00, fperp: 1.00, kind: 2, metallic: true  },
    WarthogMassPoint { pos: [-0.411, -0.215, 0.480], radius: 0.280, mass: 204.082, fpar: 1.00, fperp: 1.00, kind: 2, metallic: true  },
    // [14] Top of LAAG Turret (lets flipped Warthogs rock & skid stably on their rollbar + turret!)
    WarthogMassPoint { pos: [-0.227,  0.000, 0.744], radius: 0.295, mass: 102.041, fpar: 1.00, fperp: 1.00, kind: 2, metallic: true  },
];

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn norm3(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let l2 = dot3(v, v);
    if l2 > 1e-10 {
        let inv = 1.0 / sqrtf_approx(l2);
        [v[0] * inv, v[1] * inv, v[2] * inv]
    } else {
        fallback
    }
}

/// Exact OpenCE `rotate_vectors3d_by_angular_velocity` (`physics.c:1428-1474`):
/// Rodrigues axis-angle rotation of `(forward, up)` + Gram-Schmidt re-orthonormalization.
#[inline]
fn rotate_basis_by_ang_vel(
    fwd: [f32; 3],
    up: [f32; 3],
    ang_vel: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let mag2 = dot3(ang_vel, ang_vel);
    if mag2 < 1e-12 {
        return (fwd, up);
    }
    let mag = sqrtf_approx(mag2);
    let inv = 1.0 / mag;
    let axis = [ang_vel[0] * inv, ang_vel[1] * inv, ang_vel[2] * inv];
    let (sn, cs) = sim_sin_cos(mag);
    let one_m_c = 1.0 - cs;

    let rot = |v: [f32; 3]| -> [f32; 3] {
        let axv = cross3(axis, v);
        let ad = dot3(axis, v) * one_m_c;
        [
            v[0] * cs + axv[0] * sn + axis[0] * ad,
            v[1] * cs + axv[1] * sn + axis[1] * ad,
            v[2] * cs + axv[2] * sn + axis[2] * ad,
        ]
    };

    let rf = norm3(rot(fwd), fwd);
    let ru_raw = rot(up);
    let d = -dot3(ru_raw, rf);
    let ru = norm3([ru_raw[0] + d * rf[0], ru_raw[1] + d * rf[1], ru_raw[2] + d * rf[2]], up);
    (rf, ru)
}

#[inline]
fn basis_transform(origin: [f32; 3], fwd: [f32; 3], left: [f32; 3], up: [f32; 3], local: [f32; 3]) -> [f32; 3] {
    [
        origin[0] + fwd[0] * local[0] + left[0] * local[1] + up[0] * local[2],
        origin[1] + fwd[1] * local[0] + left[1] * local[1] + up[1] * local[2],
        origin[2] + fwd[2] * local[0] + left[2] * local[1] + up[2] * local[2],
    ]
}

#[inline]
fn basis_rotate(fwd: [f32; 3], left: [f32; 3], up: [f32; 3], local: [f32; 3]) -> [f32; 3] {
    [
        fwd[0] * local[0] + left[0] * local[1] + up[0] * local[2],
        fwd[1] * local[0] + left[1] * local[1] + up[1] * local[2],
        fwd[2] * local[0] + left[2] * local[1] + up[2] * local[2],
    ]
}

/// Apply retail `warthog.phys` sparse local inverse inertia `M[1]` in world space: `R * M[1] * R^T * torque`.
#[inline]
fn warthog_inv_inertia_mul(fwd: [f32; 3], left: [f32; 3], up: [f32; 3], world_torque: [f32; 3]) -> [f32; 3] {
    let lx = dot3(world_torque, fwd);
    let ly = dot3(world_torque, left);
    let lz = dot3(world_torque, up);
    let ax = WARTHOG_INV_IXX * lx + WARTHOG_INV_IXZ * lz;
    let ay = WARTHOG_INV_IYY * ly;
    let az = WARTHOG_INV_IXZ * lx + WARTHOG_INV_IZZ * lz;
    basis_rotate(fwd, left, up, [ax, ay, az])
}

impl Vehicle {
    pub const EMPTY: Self = Self {
        active: false,
        kind: VehicleKind::Warthog,
        team: TEAM_HUMAN,
        pos: [0.0; 3],
        vel: [0.0; 3],
        yaw: 0.0,
        pitch: 0.0,
        roll: 0.0,
        turret_yaw: 0.0,
        turret_pitch: 0.0,
        on_ground: false,
        health: 300.0,
        seats: [-1; 3],
        fire_cooldown: 0,
        boost_cooldown: 0,
        has_waypoint: false,
        waypoint: [0.0; 3],
        hover_center: [0.0; 3],
        orbit_phase: 0.0,
        unloaded_troops: false,
        gunner_idle_ticks: 0,
        engine_rpm: 0.0,
        skid_sound_cd: 0,
        impact_sound_cd: 0,
        ai_reverse_ticks: 0,
        ai_stuck_ticks: 0,
        passenger_fire_cd: 0,
        ai_drive_ticks: 0,
        ai_board_cd: 0,
        ai_burst_shots: 0,
        forward: [1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        ang_vel: [0.0; 3],
        drive_speed: 0.0,
        steer_angle: 0.0,
        at_rest: false,
        upending_ticks: 0,
        upending_dir: 0,
        flipped_ticks: 0,
        prev_susp_comp: [0.0; 4],
        ground_z: 0.0,
        hover: 1.0,
        on_ground_ticks: 0,
        airborne_ticks: 0,
        tread_turn: 0.0,
        spawn_pos: [0.0; 3],
        spawn_yaw: 0.0,
        respawn_ticks: 0,
        abandoned_ticks: 0,
        fire_seq: 0,
    };

    /// Right-handed local `+Y` (`left = up x forward`) for 3D rigid-body vehicles.
    #[inline]
    pub fn left(&self) -> [f32; 3] {
        cross3(self.up, self.forward)
    }

    /// Transform a model-origin local point into world space using `(forward, left, up)`.
    #[inline]
    pub fn local_to_world(&self, local: [f32; 3]) -> [f32; 3] {
        let l = self.left();
        basis_transform(self.pos, self.forward, l, self.up, local)
    }

    /// Transform a world point into vehicle-local coordinates `(forward, left, up)`.
    #[inline]
    pub fn world_to_local(&self, world_pt: [f32; 3]) -> [f32; 3] {
        let d = [world_pt[0] - self.pos[0], world_pt[1] - self.pos[1], world_pt[2] - self.pos[2]];
        let l = self.left();
        [dot3(d, self.forward), dot3(d, l), dot3(d, self.up)]
    }

    /// World-space center of mass (`pos + R * COM_LOCAL` for Warthog).
    #[inline]
    pub fn com_world(&self) -> [f32; 3] {
        if self.kind == VehicleKind::Warthog {
            self.local_to_world(WARTHOG_COM)
        } else {
            [self.pos[0], self.pos[1], self.pos[2] + 0.35]
        }
    }

    /// OpenCE `vehicle_is_flipped` (`vehicles.c:393`): Warthog is flipped when `up.z < 0.20` (~78° roll/pitch).
    #[inline]
    pub fn is_flipped(&self) -> bool {
        self.kind == VehicleKind::Warthog && self.up[2] < 0.20
    }

    /// Apply explosive linear + rotational flip impulse (frag/plasma grenades, rockets) so blasts
    /// authentically launch, spin, and flip Warthogs just like Halo CE!
    pub fn apply_explosion_impulse(
        &mut self,
        blast_pos: [f32; 3],
        linear_strength: f32,
        lift: f32,
        blast_r: f32,
    ) {
        if !self.active || blast_r <= 1e-4 {
            return;
        }
        let com = self.com_world();
        let dx = com[0] - blast_pos[0];
        let dy = com[1] - blast_pos[1];
        let dz = com[2] - blast_pos[2];
        let d = sqrtf_approx(dx * dx + dy * dy + dz * dz);
        if d >= blast_r {
            return;
        }
        let f = 1.0 - d / blast_r;
        let inv_d = if d > 0.12 { 1.0 / d } else { 0.0 };
        let jx = dx * inv_d * linear_strength * f;
        let jy = dy * inv_d * linear_strength * f;
        let jz = lift * f;
        self.vel[0] += jx;
        self.vel[1] += jy;
        self.vel[2] += jz;
        self.on_ground = false;
        self.at_rest = false;

        if self.kind == VehicleKind::Warthog {
            // Apply off-center blast lever arm from the lower hull edge nearest the explosion -> authentic barrel roll / endo!
            let h_dist = sqrtf_approx(dx * dx + dy * dy);
            let (hx, hy) = if h_dist > 0.08 {
                (-dx / h_dist * 0.58, -dy / h_dist * 0.58)
            } else {
                (0.0, 0.45)
            };
            let r = [hx, hy, -0.34];
            // Convert velocity impulse (wu/s) to tick momentum impulse (mass * wu/tick)
            let j_tick = [jx * DT * WARTHOG_MASS * 0.72, jy * DT * WARTHOG_MASS * 0.72, jz * DT * WARTHOG_MASS * 0.72];
            let torque = cross3(r, j_tick);
            let l = self.left();
            let dw = warthog_inv_inertia_mul(self.forward, l, self.up, torque);
            self.ang_vel[0] = (self.ang_vel[0] + dw[0]).clamp(-0.28, 0.28);
            self.ang_vel[1] = (self.ang_vel[1] + dw[1]).clamp(-0.28, 0.28);
            self.ang_vel[2] = (self.ang_vel[2] + dw[2]).clamp(-0.28, 0.28);
        }
    }

    pub fn model_id(&self) -> u8 {
        match self.kind {
            VehicleKind::Warthog => 6,
            VehicleKind::Banshee => 7,
            VehicleKind::Pelican => 8,
            VehicleKind::CovenantDropship => 9,
            VehicleKind::Ghost => 16,
            VehicleKind::Scorpion => 18,
        }
    }

    pub fn max_seats(&self) -> usize {
        match self.kind {
            VehicleKind::Warthog | VehicleKind::Scorpion => 3,
            VehicleKind::Banshee | VehicleKind::Ghost => 1,
            VehicleKind::Pelican | VehicleKind::CovenantDropship => 1,
        }
    }

    /// Exact 1:1 local-space OBB `(center, half_extents)` matching cooked `shared.hpak` vehicle hulls.
    pub fn collider_box(&self) -> ([f32; 3], [f32; 3]) {
        match self.kind {
            // Solid lower chassis (`z = 0.0..0.56`) with open roll-cage cockpit & turret so occupants can be seen & shot!
            VehicleKind::Warthog => ([0.01, 0.0, 0.28], [0.94, 0.48, 0.28]),
            VehicleKind::Banshee => ([-0.16, 0.0, 0.80], [0.89, 1.09, 0.75]),
            VehicleKind::Ghost => ([0.0, 0.0, 0.36], [0.82, 0.72, 0.36]),
            VehicleKind::Scorpion => ([-0.10, 0.0, 0.56], [1.45, 0.92, 0.56]),
            VehicleKind::Pelican => ([-0.28, 0.0, 1.57], [5.30, 3.84, 1.67]),
            VehicleKind::CovenantDropship => ([0.07, 0.0, 1.94], [4.57, 2.95, 1.73]),
        }
    }

    pub fn speed_wu(&self) -> f32 {
        sqrtf_approx(self.vel[0] * self.vel[0] + self.vel[1] * self.vel[1] + self.vel[2] * self.vel[2])
    }

    /// Lightweight, zero-side-effect client-side local driver prediction step (at most 2 raycasts/tick)
    /// used by `NetworkDuel::presentation_vehicle` so driving a Ghost, Warthog, Banshee, or Scorpion
    /// online feels 0 ms responsive and 30 FPS smooth instead of stalling on 15 Hz snapshots.
    pub fn predict_local_step(
        &mut self,
        want_yaw: f32,
        want_pitch: f32,
        cv: ControlValues,
        col: CollisionWorld<'_>,
    ) {
        if !self.active {
            return;
        }
        if dot3(self.forward, self.forward) < 0.5 || dot3(self.up, self.up) < 0.5 {
            let (sy0, cy0) = sim_sin_cos(self.yaw);
            self.forward = [cy0, sy0, 0.0];
            self.up = [0.0, 0.0, 1.0];
        }
        let col_world = col.without_props();
        match self.kind {
            VehicleKind::Ghost => {
                let left = self.left();
                let mut lin_vel = [self.vel[0] * DT, self.vel[1] * DT, self.vel[2] * DT];
                let (ws, wc) = sim_sin_cos(want_yaw);
                let desired_facing = [wc, ws, 0.0];
                let steering = lib_atan2(dot3(left, desired_facing), dot3(self.forward, desired_facing));
                let wheelie = cv.jump || cv.crouch;

                let mut ti = cv.move_forward.clamp(-1.0, 1.0);
                let mut tj = -cv.move_right.clamp(-1.0, 1.0);
                let tmag2 = ti * ti + tj * tj;
                if tmag2 > 1.0 {
                    let inv = 1.0 / sqrtf_approx(tmag2);
                    ti *= inv;
                    tj *= inv;
                }
                let max_speed = GHOST_MAX_SPEED_TICK * if wheelie { 0.80 } else { 1.0 };
                let local_vi = dot3(lin_vel, self.forward);
                let local_vj = dot3(lin_vel, left);
                let mut acc_i = max_speed * ti - local_vi;
                let mut acc_j = max_speed * tj - local_vj;
                let amag2 = acc_i * acc_i + acc_j * acc_j;
                if amag2 > GHOST_MAX_ACCEL_TICK * GHOST_MAX_ACCEL_TICK && amag2 > 1e-12 {
                    let s = GHOST_MAX_ACCEL_TICK / sqrtf_approx(amag2);
                    acc_i *= s;
                    acc_j *= s;
                }
                let air_keep = 1.0 - GHOST_AIR_FRICTION;
                lin_vel[0] = (lin_vel[0] + self.forward[0] * acc_i + left[0] * acc_j) * air_keep;
                lin_vel[1] = (lin_vel[1] + self.forward[1] * acc_i + left[1] * acc_j) * air_keep;

                // Quadratic yaw steering matching `step_ghost`
                let sign = if steering > 0.0 { 1.0 } else if steering < 0.0 { -1.0 } else { 0.0 };
                let mut desired_wz = sqrtf_approx(steering.abs() * GHOST_YAW_DESIRED_K) * sign;
                if desired_wz.abs() > 1e-6 && (steering / desired_wz) < 2.0 {
                    desired_wz = steering * 0.5;
                }
                let wz = (self.ang_vel[2] + (desired_wz - self.ang_vel[2]).clamp(-GHOST_YAW_ACCEL_TICK, GHOST_YAW_ACCEL_TICK)) * air_keep;
                self.ang_vel[2] = wz;
                self.yaw = wrap_angle(self.yaw + wz);

                // Horizontal move with single swept wall guard
                let mut dx = lin_vel[0];
                let mut dy = lin_vel[1];
                let step_xy = sqrtf_approx(dx * dx + dy * dy);
                if step_xy > 1e-4 && !col_world.tris.is_empty() {
                    let dir = [dx / step_xy, dy / step_xy, 0.0];
                    if let Some(wh) = raycast_world([self.pos[0], self.pos[1], self.pos[2] + 0.42], dir, step_xy + 0.85, col_world) {
                        if wh.normal[2].abs() < 0.55 {
                            let vn = dx * wh.normal[0] + dy * wh.normal[1];
                            if vn < 0.0 {
                                dx -= wh.normal[0] * vn;
                                dy -= wh.normal[1] * vn;
                                lin_vel[0] = dx;
                                lin_vel[1] = dy;
                            }
                        }
                    }
                }
                self.pos[0] += dx;
                self.pos[1] += dy;

                // Single downward hover-height probe so Ghost tracks Blood Gulch hills smoothly
                let target_h = if wheelie { 0.72 } else { 0.56 };
                if !col_world.tris.is_empty() {
                    if let Some(gh) = raycast_world([self.pos[0], self.pos[1], self.pos[2] + 0.85], [0.0, 0.0, -1.0], 3.2, col_world) {
                        self.ground_z = gh.point[2];
                        let want_z = gh.point[2] + target_h;
                        let dz = want_z - self.pos[2];
                        if dz.abs() < 1.2 {
                            self.pos[2] += dz * 0.42;
                            lin_vel[2] = dz * 0.42;
                        } else {
                            lin_vel[2] -= BLAM_GRAVITY_TICK;
                            self.pos[2] += lin_vel[2];
                        }
                        if gh.normal[2] >= 0.45 {
                            let target_up = norm3([gh.normal[0] * 0.65, gh.normal[1] * 0.65, gh.normal[2].max(0.8)], [0.0, 0.0, 1.0]);
                            self.up = norm3(
                                [
                                    self.up[0] + (target_up[0] - self.up[0]) * 0.25,
                                    self.up[1] + (target_up[1] - self.up[1]) * 0.25,
                                    self.up[2] + (target_up[2] - self.up[2]) * 0.25,
                                ],
                                [0.0, 0.0, 1.0],
                            );
                        }
                    } else {
                        lin_vel[2] -= BLAM_GRAVITY_TICK;
                        self.pos[2] += lin_vel[2];
                    }
                } else {
                    self.pos[2] += lin_vel[2];
                }
                self.vel = [lin_vel[0] * 30.0, lin_vel[1] * 30.0, lin_vel[2] * 30.0];
                let (sy, cy) = sim_sin_cos(self.yaw);
                let raw_fwd = [cy, sy, 0.0];
                let dfu = dot3(raw_fwd, self.up);
                self.forward = norm3(
                    [raw_fwd[0] - self.up[0] * dfu, raw_fwd[1] - self.up[1] * dfu, raw_fwd[2] - self.up[2] * dfu],
                    [cy, sy, 0.0],
                );
                let f_xy = sqrtf_approx(self.forward[0] * self.forward[0] + self.forward[1] * self.forward[1]).max(1e-4);
                let nl = self.left();
                self.pitch = lib_atan2(self.forward[2], f_xy);
                self.roll = lib_atan2(-nl[2], self.up[2]);
            }
            VehicleKind::Banshee => {
                let mut lin_vel = [self.vel[0] * DT, self.vel[1] * DT, self.vel[2] * DT];
                let mut spd_tick = dot3(lin_vel, self.forward);
                let want_spd = if cv.move_forward >= 0.0 {
                    cv.move_forward * BANSHEE_MAX_FWD_TICK
                } else {
                    cv.move_forward * BANSHEE_MAX_REV_TICK
                };
                blam_speed_seek(
                    &mut spd_tick,
                    BANSHEE_MAX_FWD_TICK,
                    BANSHEE_MAX_REV_TICK,
                    BANSHEE_ACCEL_TICK,
                    BANSHEE_DECEL_TICK,
                    want_spd,
                    1.0,
                );
                let dyaw = wrap_angle(want_yaw - self.yaw).clamp(-0.14, 0.14);
                self.yaw = wrap_angle(self.yaw + dyaw);
                let dpitch = (want_pitch.clamp(-0.95, 0.95) - self.pitch).clamp(-BANSHEE_MAX_PITCH_RATE, BANSHEE_MAX_PITCH_RATE);
                self.pitch = (self.pitch + dpitch).clamp(-0.95, 0.95);
                let (sy, cy) = sim_sin_cos(self.yaw);
                let (sp, cp) = sim_sin_cos(self.pitch);
                let fwd = [cy * cp, sy * cp, sp];
                let desired = [fwd[0] * spd_tick, fwd[1] * spd_tick, fwd[2] * spd_tick];
                let blend = 0.24f32;
                lin_vel[0] += (desired[0] - lin_vel[0]) * blend;
                lin_vel[1] += (desired[1] - lin_vel[1]) * blend;
                lin_vel[2] += (desired[2] - lin_vel[2]) * blend;
                let step_len = sqrtf_approx(lin_vel[0] * lin_vel[0] + lin_vel[1] * lin_vel[1] + lin_vel[2] * lin_vel[2]);
                if step_len > 1e-4 && !col_world.tris.is_empty() {
                    let dir = [lin_vel[0] / step_len, lin_vel[1] / step_len, lin_vel[2] / step_len];
                    if let Some(h) = raycast_world([self.pos[0], self.pos[1], self.pos[2] + 0.55], dir, step_len + 1.0, col_world) {
                        let vn = dot3(lin_vel, h.normal);
                        if vn < 0.0 {
                            lin_vel[0] -= h.normal[0] * vn;
                            lin_vel[1] -= h.normal[1] * vn;
                            lin_vel[2] -= h.normal[2] * vn;
                        }
                    }
                }
                self.pos[0] += lin_vel[0];
                self.pos[1] += lin_vel[1];
                self.pos[2] += lin_vel[2];
                self.vel = [lin_vel[0] * 30.0, lin_vel[1] * 30.0, lin_vel[2] * 30.0];
                self.forward = fwd;
                let raw_up = [-cy * sp, -sy * sp, cp];
                self.up = norm3(raw_up, [0.0, 0.0, 1.0]);
                self.turret_pitch = self.pitch;
            }
            VehicleKind::Scorpion => {
                // Independent turret tracks aim immediately (0 ms turret latency!)
                let dty = wrap_angle(want_yaw - self.turret_yaw).clamp(-0.095, 0.095);
                self.turret_yaw = wrap_angle(self.turret_yaw + dty);
                let dtp = (want_pitch.clamp(-0.24, 0.52) - self.turret_pitch).clamp(-0.045, 0.045);
                self.turret_pitch = (self.turret_pitch + dtp).clamp(-0.24, 0.52);

                let mut lin_vel = [self.vel[0] * DT, self.vel[1] * DT, self.vel[2] * DT];
                let mut cur_fwd = dot3(lin_vel, self.forward);
                let throttle = cv.move_forward.clamp(-1.0, 1.0);
                let want_spd = if throttle >= 0.0 {
                    throttle * SCORPION_MAX_FWD_TICK
                } else {
                    throttle * SCORPION_MAX_REV_TICK
                };
                blam_speed_seek(
                    &mut cur_fwd,
                    SCORPION_MAX_FWD_TICK,
                    SCORPION_MAX_REV_TICK,
                    SCORPION_ACCEL_TICK,
                    SCORPION_DECEL_TICK,
                    want_spd,
                    1.0,
                );
                let steer_err = wrap_angle(want_yaw - self.yaw);
                let turn_in = if cv.move_right.abs() > 0.12 {
                    -cv.move_right.clamp(-1.0, 1.0)
                } else if throttle.abs() > 0.10 {
                    (steer_err * 1.4).clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                let wz = (turn_in * 0.036).clamp(-0.036, 0.036);
                self.yaw = wrap_angle(self.yaw + wz);
                let (sy, cy) = sim_sin_cos(self.yaw);
                let dx = cy * cur_fwd;
                let dy = sy * cur_fwd;
                let step_xy = sqrtf_approx(dx * dx + dy * dy);
                let (mut mdx, mut mdy) = (dx, dy);
                if step_xy > 1e-4 && !col_world.tris.is_empty() {
                    let dir = [dx / step_xy, dy / step_xy, 0.0];
                    if let Some(wh) = raycast_world([self.pos[0], self.pos[1], self.pos[2] + 0.65], dir, step_xy + 1.45, col_world) {
                        if wh.normal[2].abs() < 0.55 {
                            let vn = mdx * wh.normal[0] + mdy * wh.normal[1];
                            if vn < 0.0 {
                                mdx -= wh.normal[0] * vn;
                                mdy -= wh.normal[1] * vn;
                            }
                        }
                    }
                }
                self.pos[0] += mdx;
                self.pos[1] += mdy;
                if !col_world.tris.is_empty() {
                    if let Some(gh) = raycast_world([self.pos[0], self.pos[1], self.pos[2] + 1.1], [0.0, 0.0, -1.0], 2.5, col_world) {
                        let dz = gh.point[2] - self.pos[2];
                        if dz.abs() < 0.9 {
                            self.pos[2] += dz * 0.5;
                            lin_vel[2] = dz * 0.5;
                        }
                    }
                }
                self.vel = [mdx * 30.0, mdy * 30.0, lin_vel[2] * 30.0];
                let raw_fwd = [cy, sy, 0.0];
                let dfu = dot3(raw_fwd, self.up);
                self.forward = norm3(
                    [raw_fwd[0] - self.up[0] * dfu, raw_fwd[1] - self.up[1] * dfu, raw_fwd[2] - self.up[2] * dfu],
                    [cy, sy, 0.0],
                );
                let f_xy = sqrtf_approx(self.forward[0] * self.forward[0] + self.forward[1] * self.forward[1]).max(1e-4);
                let nl = self.left();
                self.pitch = lib_atan2(self.forward[2], f_xy);
                self.roll = lib_atan2(-nl[2], self.up[2]);
            }
            VehicleKind::Warthog => {
                // Lightweight kinematic Warthog driver prediction (2 raycasts/tick instead of 15-point rigid body)
                if self.is_flipped() {
                    return;
                }
                let throttle = cv.move_forward.clamp(-1.0, 1.0);
                let handbrake = cv.jump || cv.crouch;
                let steer_err = wrap_angle(want_yaw - self.yaw);
                let want_steer = (steer_err * 0.85).clamp(-WARTHOG_MAX_TURN_RAD, WARTHOG_MAX_TURN_RAD);
                let dsteer = (want_steer - self.steer_angle).clamp(-WARTHOG_TURN_RATE_TICK, WARTHOG_TURN_RATE_TICK);
                self.steer_angle = (self.steer_angle + dsteer).clamp(-WARTHOG_MAX_TURN_RAD, WARTHOG_MAX_TURN_RAD);

                let fwd_speed = dot3(self.vel, self.forward);
                let left = self.left();
                let lat_speed = dot3(self.vel, left);
                let max_fwd = 9.2f32;
                let max_rev = 4.6f32;
                let mut new_fwd = if handbrake {
                    fwd_speed * 0.88
                } else if throttle.abs() > 0.05 {
                    let target = if throttle > 0.0 { throttle * max_fwd } else { throttle * max_rev };
                    let accel = if (target - fwd_speed).abs() > 0.0 && target * fwd_speed < 0.0 { 0.42 } else { 0.24 };
                    fwd_speed + (target - fwd_speed).clamp(-accel, accel)
                } else {
                    fwd_speed * 0.94
                };
                let new_lat = lat_speed * if handbrake { 0.92 } else { 0.78 };
                // 4-wheel counter-steering yaw rate proportional to forward speed
                let yaw_sign = if new_fwd >= -0.05 { 1.0 } else { -1.0 };
                let speed_fac = (new_fwd.abs() / 3.0).clamp(0.0, 1.0);
                let dyaw = self.steer_angle * 0.145 * speed_fac * yaw_sign;
                self.yaw = wrap_angle(self.yaw + dyaw);
                let (sy, cy) = sim_sin_cos(self.yaw);
                let raw_fwd = [cy, sy, 0.0];
                let dfu = dot3(raw_fwd, self.up);
                self.forward = norm3(
                    [raw_fwd[0] - self.up[0] * dfu, raw_fwd[1] - self.up[1] * dfu, raw_fwd[2] - self.up[2] * dfu],
                    [cy, sy, 0.0],
                );
                let nl = self.left();
                let mut vx = self.forward[0] * new_fwd + nl[0] * new_lat;
                let mut vy = self.forward[1] * new_fwd + nl[1] * new_lat;
                let mut vz = self.vel[2];
                let dx = vx * DT;
                let dy = vy * DT;
                let step_xy = sqrtf_approx(dx * dx + dy * dy);
                if step_xy > 1e-4 && !col_world.tris.is_empty() {
                    let dir = [dx / step_xy, dy / step_xy, 0.0];
                    if let Some(wh) = raycast_world([self.pos[0], self.pos[1], self.pos[2] + 0.55], dir, step_xy + 1.05, col_world) {
                        if wh.normal[2].abs() < 0.55 {
                            let vn = vx * wh.normal[0] + vy * wh.normal[1];
                            if vn < 0.0 {
                                vx -= wh.normal[0] * vn;
                                vy -= wh.normal[1] * vn;
                                new_fwd *= 0.7;
                            }
                        }
                    }
                }
                let _ = new_fwd;
                self.pos[0] += vx * DT;
                self.pos[1] += vy * DT;
                if !col_world.tris.is_empty() {
                    if let Some(gh) = raycast_world([self.pos[0], self.pos[1], self.pos[2] + 0.95], [0.0, 0.0, -1.0], 1.65, col_world) {
                        let target_z = gh.point[2] + 0.14;
                        let dz = target_z - self.pos[2];
                        if dz >= -0.45 && dz <= 0.85 {
                            self.pos[2] += dz * 0.55;
                            vz = (dz * 0.55) * 30.0;
                            self.on_ground = true;
                        } else {
                            vz += GRAVITY * DT;
                            self.pos[2] += vz * DT;
                            self.on_ground = false;
                        }
                    } else {
                        vz += GRAVITY * DT;
                        self.pos[2] += vz * DT;
                        self.on_ground = false;
                    }
                } else {
                    self.pos[2] += vz * DT;
                }
                self.vel = [vx, vy, vz];
                let f_xy = sqrtf_approx(self.forward[0] * self.forward[0] + self.forward[1] * self.forward[1]).max(1e-4);
                self.pitch = lib_atan2(self.forward[2], f_xy);
                self.roll = lib_atan2(-nl[2], self.up[2]);
            }
            _ => {}
        }
    }
}

#[inline]
fn wrap_angle(mut a: f32) -> f32 {
    const PI: f32 = core::f32::consts::PI;
    const TAU: f32 = core::f32::consts::TAU;
    while a > PI { a -= TAU; }
    while a < -PI { a += TAU; }
    a
}

/// Exact Blam! `physics_variable_speed_update_seek` (`physics_variables.c:46-117`):
/// seeks `speed` toward `target` (clamped to `[-neg_max, +pos_max]`) using `accel * delta` when
/// speeding up away from zero and `decel * delta` when braking toward zero.
#[inline]
fn blam_speed_seek(
    speed: &mut f32,
    pos_max: f32,
    neg_max: f32,
    accel: f32,
    decel: f32,
    target: f32,
    delta: f32,
) {
    let clamped_target = target.clamp(-neg_max, pos_max);
    let mag = delta.abs();
    let acc = mag * accel;
    let dec = mag * decel;
    if *speed < clamped_target {
        if *speed <= -dec {
            *speed += dec;
        } else if *speed >= 0.0 {
            *speed += acc;
        } else if dec > 1e-6 {
            *speed = (*speed / dec + 1.0) * acc;
        } else {
            *speed += acc;
        }
        *speed = (*speed).min(clamped_target).min(pos_max);
    } else if *speed > clamped_target {
        if *speed >= dec {
            *speed -= dec;
        } else if *speed <= 0.0 {
            *speed -= acc;
        } else if dec > 1e-6 {
            *speed = (*speed / dec - 1.0) * acc;
        } else {
            *speed -= acc;
        }
        *speed = (*speed).max(clamped_target).max(-neg_max);
    }
}

/// Exact Blam! `compute_acceleration` (`vehicles.c:1201-1222`):
/// computes acceleration from current velocity `cur` toward `desired` (pre-compensating `BLAM_GRAVITY_TICK`),
/// blending magnitude clamp between `maximum` (aligned thrust) and `minimum` (lateral turn / braking).
#[inline]
fn blam_compute_acceleration(
    desired: [f32; 3],
    cur: [f32; 3],
    maximum: f32,
    minimum: f32,
) -> [f32; 3] {
    let mut r = [
        desired[0] - cur[0],
        desired[1] - cur[1],
        desired[2] - cur[2] + BLAM_GRAVITY_TICK,
    ];
    let r2 = dot3(r, r);
    let d2 = dot3(desired, desired);
    let dot = dot3(desired, r);
    let limit = if dot > 1e-6 && r2 > 1e-12 && d2 > 1e-12 {
        (maximum - minimum) * ((dot * dot / r2) / d2) + minimum
    } else {
        minimum
    };
    if r2 > limit * limit && r2 > 1e-12 {
        let s = limit / sqrtf_approx(r2);
        r = [r[0] * s, r[1] * s, r[2] * s];
    }
    r
}

/// Exact Blam! `pitch_vectors` (`real_math.c:2252-2269`): pitches `(forward, up)` upward by angle `rad`.
#[inline]
fn blam_pitch_vectors(fwd: [f32; 3], up: [f32; 3], rad: f32) -> ([f32; 3], [f32; 3]) {
    let (sn, cs) = sim_sin_cos(rad);
    let nf = [
        fwd[0] * cs + up[0] * sn,
        fwd[1] * cs + up[1] * sn,
        fwd[2] * cs + up[2] * sn,
    ];
    let nu = [
        up[0] * cs - fwd[0] * sn,
        up[1] * cs - fwd[1] * sn,
        up[2] * cs - fwd[2] * sn,
    ];
    (norm3(nf, fwd), norm3(nu, up))
}

/// Exact Blam! `yaw_vectors` (`real_math.c:2237-2250`): rotates `vec` around unit `axis` by `rad`.
#[inline]
fn blam_yaw_vector(vec: [f32; 3], axis: [f32; 3], rad: f32) -> [f32; 3] {
    let (sn, cs) = sim_sin_cos(rad);
    let c = cross3(axis, vec);
    norm3(
        [
            vec[0] * cs + c[0] * sn,
            vec[1] * cs + c[1] * sn,
            vec[2] * cs + c[2] * sn,
        ],
        vec,
    )
}

/// Extract shortest-arc `(axis, angle_rad)` rotating orthonormal basis `(cur_fwd, cur_left, cur_up)`
/// onto `(des_fwd, des_left, des_up)` (`R_err = R_des * R_cur^T`), matching `vehicles.c:1004-1008`.
#[inline]
fn basis_rotation_error(
    cur_fwd: [f32; 3],
    cur_left: [f32; 3],
    cur_up: [f32; 3],
    des_fwd: [f32; 3],
    des_left: [f32; 3],
    des_up: [f32; 3],
) -> ([f32; 3], f32) {
    let r00 = des_fwd[0] * cur_fwd[0] + des_left[0] * cur_left[0] + des_up[0] * cur_up[0];
    let r01 = des_fwd[0] * cur_fwd[1] + des_left[0] * cur_left[1] + des_up[0] * cur_up[1];
    let r02 = des_fwd[0] * cur_fwd[2] + des_left[0] * cur_left[2] + des_up[0] * cur_up[2];
    let r10 = des_fwd[1] * cur_fwd[0] + des_left[1] * cur_left[0] + des_up[1] * cur_up[0];
    let r11 = des_fwd[1] * cur_fwd[1] + des_left[1] * cur_left[1] + des_up[1] * cur_up[1];
    let r12 = des_fwd[1] * cur_fwd[2] + des_left[1] * cur_left[2] + des_up[1] * cur_up[2];
    let r20 = des_fwd[2] * cur_fwd[0] + des_left[2] * cur_left[0] + des_up[2] * cur_up[0];
    let r21 = des_fwd[2] * cur_fwd[1] + des_left[2] * cur_left[1] + des_up[2] * cur_up[1];
    let r22 = des_fwd[2] * cur_fwd[2] + des_left[2] * cur_left[2] + des_up[2] * cur_up[2];

    let ax = r21 - r12;
    let ay = r02 - r20;
    let az = r10 - r01;
    let sin2 = sqrtf_approx(ax * ax + ay * ay + az * az);
    let trace = r00 + r11 + r22;
    let cos2 = (trace - 1.0).clamp(-2.0, 2.0);
    let angle = lib_atan2(sin2, cos2);
    if sin2 > 1e-6 {
        let inv = 1.0 / sin2;
        ([ax * inv, ay * inv, az * inv], angle)
    } else if trace < 0.0 {
        // Near 180° flip: rotate cleanly around world Z
        ([0.0, 0.0, 1.0], angle)
    } else {
        ([0.0, 0.0, 1.0], 0.0)
    }
}

impl World {
    pub fn spawn_vehicle(
        &mut self,
        kind: VehicleKind,
        pos: [f32; 3],
        yaw: f32,
    ) -> Result<usize, crate::PoolFull> {
        for (i, v) in self.vehicles.iter_mut().enumerate() {
            if !v.active {
                let mut nv = Vehicle::EMPTY;
                nv.active = true;
                nv.kind = kind;
                nv.team = match kind {
                    VehicleKind::Warthog | VehicleKind::Pelican | VehicleKind::Scorpion => TEAM_HUMAN,
                    VehicleKind::Banshee | VehicleKind::CovenantDropship | VehicleKind::Ghost => TEAM_COVENANT,
                };
                let (sy0, cy0) = sim_sin_cos(yaw);
                nv.pos = pos;
                nv.yaw = yaw;
                nv.spawn_pos = pos;
                nv.spawn_yaw = yaw;
                nv.forward = [cy0, sy0, 0.0];
                nv.up = [0.0, 0.0, 1.0];
                nv.turret_yaw = yaw;
                nv.hover_center = pos;
                nv.ground_z = if kind == VehicleKind::Ghost { pos[2] - 0.24 } else { pos[2] };
                nv.health = kind.max_health();
                *v = nv;
                return Ok(i);
            }
        }
        Err(crate::PoolFull)
    }

    /// Spawn Blood Gulch's authoritative 8 retail vehicles into slots `0..8` for MP arena.
    pub fn spawn_bloodgulch_mp_vehicles(&mut self) {
        self.vehicles = [Vehicle::EMPTY; MAX_VEHICLES];
        for (kind, pos, yaw) in BLOOD_GULCH_MP_VEHICLES {
            let _ = self.spawn_vehicle(kind, pos, yaw);
        }
    }

    /// Spawn Sidewinder's authoritative 8 retail vehicles (2 Warthogs, 4 Ghosts, 2 Scorpions).
    pub fn spawn_sidewinder_mp_vehicles(&mut self) {
        self.vehicles = [Vehicle::EMPTY; MAX_VEHICLES];
        for (kind, pos, yaw) in SIDEWINDER_MP_VEHICLES {
            let _ = self.spawn_vehicle(kind, pos, yaw);
        }
    }

    /// Spawn retail MP vehicles for any vehicle-enabled MP map (`Blood Gulch` / `Sidewinder`).
    pub fn spawn_mp_vehicles_for_map(&mut self, mission_id: u8) {
        if mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
            self.spawn_bloodgulch_mp_vehicles();
        } else if mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID {
            self.spawn_sidewinder_mp_vehicles();
        } else {
            self.vehicles = [Vehicle::EMPTY; MAX_VEHICLES];
        }
    }

    /// Reset vehicle slot `vi` cleanly back to its original `(spawn_pos, spawn_yaw)`.
    pub fn respawn_vehicle_slot(&mut self, vi: usize) {
        if vi >= MAX_VEHICLES {
            return;
        }
        let kind = self.vehicles[vi].kind;
        let pos = self.vehicles[vi].spawn_pos;
        let yaw = self.vehicles[vi].spawn_yaw;
        let mut nv = Vehicle::EMPTY;
        nv.active = true;
        nv.kind = kind;
        nv.team = match kind {
            VehicleKind::Warthog | VehicleKind::Pelican | VehicleKind::Scorpion => TEAM_HUMAN,
            VehicleKind::Banshee | VehicleKind::CovenantDropship | VehicleKind::Ghost => TEAM_COVENANT,
        };
        let (sy0, cy0) = sim_sin_cos(yaw);
        nv.pos = pos;
        nv.yaw = yaw;
        nv.spawn_pos = pos;
        nv.spawn_yaw = yaw;
        nv.forward = [cy0, sy0, 0.0];
        nv.up = [0.0, 0.0, 1.0];
        nv.turret_yaw = yaw;
        nv.hover_center = pos;
        nv.ground_z = if kind == VehicleKind::Ghost { pos[2] - 0.24 } else { pos[2] };
        nv.health = kind.max_health();
        self.vehicles[vi] = nv;
    }

    /// Visual & audio catastrophic explosion FX for a destroyed vehicle (shared by Offline, Online Host, and Online Guest!).
    pub fn spawn_vehicle_explosion_fx(&mut self, blast_pos: [f32; 3], kind: VehicleKind) {
        let heavy = matches!(kind, VehicleKind::Scorpion | VehicleKind::Warthog);
        let shake_r = if heavy { 18.0f32 } else { 13.0f32 };
        let shake_pow = if heavy { 2.15f32 } else { 1.55f32 };
        // Bright white-gold core + fiery orange fireball + dark smoke plume + flying sparks
        for k in 0..10 {
            let ang = (k as f32) * (core::f32::consts::TAU / 10.0);
            let (sa, ca) = sim_sin_cos(ang);
            let spd = if heavy { 3.6 } else { 2.8 };
            self.spawn_particle(
                [blast_pos[0], blast_pos[1], blast_pos[2] + 0.35],
                [ca * spd, sa * spd, 2.2 + (k % 3) as f32 * 0.75],
                if (k & 1) == 0 { 0xFF38_98FF } else { 0xFF90_F0FF },
                if heavy { 0.34 } else { 0.25 },
                18,
            );
            if (k & 1) == 0 {
                self.spawn_particle(
                    [blast_pos[0] + ca * 0.35, blast_pos[1] + sa * 0.35, blast_pos[2] + 0.55],
                    [ca * 1.4, sa * 1.4, 2.6],
                    0xD034_3438,
                    if heavy { 0.42 } else { 0.32 },
                    26,
                );
            }
        }
        self.spawn_particle(
            [blast_pos[0], blast_pos[1], blast_pos[2] + 0.45],
            [0.0, 0.0, 0.9],
            0xFFFF_F4B8,
            if heavy { 0.52 } else { 0.38 },
            10,
        );
        self.audio_queue.push_3d(pack_format::SoundId::FragExplode, blast_pos, 1.0);
        self.audio_queue.push_3d(pack_format::SoundId::RocketFire, blast_pos, 0.85);
        let pp = self.bipeds[self.player_index].pos;
        let dx = pp[0] - blast_pos[0];
        let dy = pp[1] - blast_pos[1];
        let dz = pp[2] - blast_pos[2];
        let pd = sqrtf_approx(dx * dx + dy * dy + dz * dz);
        if pd < shake_r {
            self.hs_vm.add_explosion_shake((1.0 - pd / shake_r) * shake_pow);
        }
    }

    /// Emit rising grey smoke (`< 55%` HP) and critical black smoke + fire sparks (`< 28%` HP) on damaged vehicles.
    pub fn emit_vehicle_damage_fx(&mut self, vi: usize) {
        if vi >= MAX_VEHICLES {
            return;
        }
        let v = self.vehicles[vi];
        if !v.active || !v.kind.is_destructible() {
            return;
        }
        let max_hp = v.kind.max_health().max(1.0);
        let frac = v.health / max_hp;
        if frac >= 0.55 {
            return;
        }
        let emit_pos = match v.kind {
            VehicleKind::Warthog => v.local_to_world([0.55, 0.0, 0.48]),
            VehicleKind::Scorpion => v.local_to_world([-0.85, 0.0, 0.78]),
            _ => [v.pos[0], v.pos[1], v.pos[2] + 0.55],
        };
        let phase = (self.tick_count as usize).wrapping_add(vi * 5);
        if frac < 0.28 {
            if (phase % 3) == 0 {
                self.spawn_particle(emit_pos, [0.15, -0.10, 1.35], 0xCC22_2226, 0.20, 16);
                self.spawn_particle(emit_pos, [-0.35, 0.30, 1.85], 0xF028_98FF, 0.11, 8);
            }
        } else if (phase % 6) == 0 {
            self.spawn_particle(emit_pos, [0.10, 0.08, 1.05], 0xA854_545A, 0.16, 15);
        }
    }

    /// Apply weapon/explosive hull damage to a playable vehicle; detonates & kills occupants at `<= 0` HP!
    pub fn damage_vehicle(
        &mut self,
        vi: usize,
        raw_dmg: f32,
        attacker: usize,
        hit_pos: [f32; 3],
        is_explosive: bool,
        col: CollisionWorld<'_>,
    ) -> bool {
        if vi >= MAX_VEHICLES || raw_dmg <= 0.0 {
            return false;
        }
        let v = self.vehicles[vi];
        if !v.active || !v.kind.is_destructible() || v.health <= 0.0 {
            return false;
        }
        // In Team MP modes with Friendly Fire OFF, prevent friendly-fire griefing on a teammate-occupied vehicle.
        if self.mp_config.mode.is_team() && !self.mp_config.friendly_fire && attacker < MAX_BIPEDS {
            let ateam = self.bipeds[attacker].team;
            let ally_inside = v.seats.iter().any(|&s| {
                s >= 0
                    && (s as usize) < MAX_BIPEDS
                    && (s as usize) != attacker
                    && self.bipeds[s as usize].active
                    && self.bipeds[s as usize].health > 0.0
                    && self.bipeds[s as usize].team == ateam
            });
            if ally_inside {
                return false;
            }
        }
        // Armor scaling: heavy vehicles resist small-arms fire strongly and absorb extra explosive splash
        // so vehicles feel durable in MP firefights while still being destructible by rockets/grenades.
        let armor_scale = if is_explosive {
            match v.kind {
                VehicleKind::Scorpion => 0.48,
                VehicleKind::Warthog => 0.72,
                VehicleKind::Ghost => 0.85,
                VehicleKind::Banshee => 0.90,
                _ => 0.0,
            }
        } else {
            match v.kind {
                VehicleKind::Scorpion => 0.12,
                VehicleKind::Warthog => 0.25,
                VehicleKind::Ghost => 0.35,
                VehicleKind::Banshee => 0.45,
                _ => 0.0,
            }
        };
        let eff_dmg = raw_dmg * armor_scale;
        if eff_dmg <= 0.0 {
            return false;
        }
        self.vehicles[vi].health = (self.vehicles[vi].health - eff_dmg).max(0.0);
        self.vehicles[vi].at_rest = false;

        // Crisp metallic impact spark & local hitmarker feedback
        if !is_explosive {
            self.spawn_particle(hit_pos, [0.0, 0.0, 0.95], 0xFF58_C8FF, 0.075, 7);
            self.audio_queue.push_3d(pack_format::SoundId::BulletImpact, hit_pos, 0.72);
        }
        if attacker == self.player_index {
            self.last_shot_hit = true;
            let critical = self.vehicles[vi].health <= 0.0
                || self.vehicles[vi].health < v.kind.max_health() * 0.28;
            self.trigger_hitmarker(critical);
        }
        if self.vehicles[vi].health <= 0.0 {
            self.detonate_vehicle(vi, attacker, col);
            return true;
        }
        false
    }

    /// Catastrophically destroy vehicle `vi`: explode with fireball/scorch/sound, kill seated occupants,
    /// splash nearby soldiers & chain-damage neighboring vehicles, and arm 20s MP respawn!
    pub fn detonate_vehicle(&mut self, vi: usize, attacker: usize, col: CollisionWorld<'_>) {
        if vi >= MAX_VEHICLES || !self.vehicles[vi].active {
            return;
        }
        let v = self.vehicles[vi];
        let kind = v.kind;
        let seats = v.seats;
        let blast_pos = v.com_world();
        // Mark inactive FIRST so chain-reaction blasts cannot infinitely re-enter this slot!
        self.vehicles[vi].active = false;
        self.vehicles[vi].health = 0.0;
        self.vehicles[vi].seats = [-1; 3];
        let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id);
        self.vehicles[vi].respawn_ticks = if is_mp { 30 * 20 } else { 0 };

        // 1. Kill all seated occupants & attribute kill cleanly to `attacker`!
        let killer = if attacker < MAX_BIPEDS { attacker } else { self.player_index };
        for s in 0..3 {
            let occ = seats[s];
            if occ >= 0 && (occ as usize) < MAX_BIPEDS {
                let oi = occ as usize;
                if self.bipeds[oi].active && self.bipeds[oi].health > 0.0 {
                    let ps = self.bipeds[oi].shield;
                    let ph = self.bipeds[oi].health;
                    self.bipeds[oi].shield = 0.0;
                    self.bipeds[oi].health = 0.0;
                    self.bipeds[oi].last_hit_flags = 0;
                    self.clamp_biped_above_floor(oi, col);
                    self.launch_explosive_death(oi, blast_pos, 1.0, 1.35);
                    self.emit_damage_audio(oi, ps, ph);
                    self.record_kill_and_blood(killer, oi, col);
                }
            }
        }

        // 2. Explosion splash damages nearby unseated infantry & triggers chain blast on adjacent vehicles!
        let blast_r = match kind {
            VehicleKind::Scorpion => 4.8f32,
            VehicleKind::Warthog => 4.0f32,
            _ => 3.4f32,
        };
        let peak_dmg = match kind {
            VehicleKind::Scorpion => 260.0f32,
            VehicleKind::Warthog => 210.0f32,
            _ => 170.0f32,
        };
        for bi in 0..MAX_BIPEDS {
            if !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.is_blocked_friendly_fire(killer, bi) {
                continue;
            }
            let bp = self.bipeds[bi].pos;
            let dx = bp[0] - blast_pos[0];
            let dy = bp[1] - blast_pos[1];
            let dz = (bp[2] + 0.42) - blast_pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 >= blast_r * blast_r {
                continue;
            }
            let d = sqrtf_approx(d2);
            let falloff = (1.0 - d / blast_r).clamp(0.0, 1.0);
            let ps = self.bipeds[bi].shield;
            let ph = self.bipeds[bi].health;
            self.bipeds[bi].apply_damage_ext(peak_dmg * falloff, killer == self.player_index);
            let inv_d = 1.0 / d.max(0.15);
            self.bipeds[bi].vel[0] += (dx * inv_d) * 5.2 * falloff;
            self.bipeds[bi].vel[1] += (dy * inv_d) * 5.2 * falloff;
            self.bipeds[bi].vel[2] += 2.8 * falloff;
            self.bipeds[bi].on_ground = false;
            self.bipeds[bi].wake();
            if ph > 0.0 && self.bipeds[bi].health <= 0.0 {
                self.launch_explosive_death(bi, blast_pos, falloff, 1.25);
                self.record_kill_and_blood(killer, bi, col);
            }
            self.emit_damage_audio(bi, ps, ph);
        }
        for ovi in 0..MAX_VEHICLES {
            if ovi == vi || !self.vehicles[ovi].active {
                continue;
            }
            let ovp = self.vehicles[ovi].com_world();
            let dx = ovp[0] - blast_pos[0];
            let dy = ovp[1] - blast_pos[1];
            let dz = ovp[2] - blast_pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            let chain_r = blast_r + 1.2;
            if d2 < chain_r * chain_r {
                self.vehicles[ovi].apply_explosion_impulse(blast_pos, 7.2, 4.8, chain_r);
                let d = sqrtf_approx(d2);
                let falloff = (1.0 - d / chain_r).clamp(0.0, 1.0);
                self.damage_vehicle(ovi, peak_dmg * 0.75 * falloff, killer, ovp, true, col);
            }
        }

        // 3. Fireball, dark smoke, scorch mark, explosion boom, and camera shake!
        if let Some(sh) = self.raycast_all([blast_pos[0], blast_pos[1], blast_pos[2] + 0.5], [0.0, 0.0, -1.0], 3.2, col) {
            self.add_blood_or_scorch_decal(sh.point, sh.normal, crate::DECAL_SCORCH, 1.25);
        }
        let owner_team = if killer < MAX_BIPEDS { self.bipeds[killer].team } else { TEAM_HUMAN };
        self.emit_sound(blast_pos, 56.0, owner_team);
        self.spawn_vehicle_explosion_fx(blast_pos, kind);
    }

    /// Lift a biped cleanly above walkable BSP terrain if their position dipped beneath a slope/floor
    /// (e.g. dying while seated in a tilted/flipped Ghost, Warthog, Banshee, or Scorpion on Blood Gulch).
    pub(crate) fn clamp_biped_above_floor(&mut self, bi: usize, col: CollisionWorld<'_>) {
        if bi >= MAX_BIPEDS || col.tris.is_empty() {
            return;
        }
        let p = self.bipeds[bi].pos;
        // Probe down from +1.05 wu (well below interior roofs/ceilings) to catch terrain up to +0.95 wu above `p[2]`.
        if let Some(hit) = crate::collision::raycast_world([p[0], p[1], p[2] + 1.05], [0.0, 0.0, -1.0], 1.35, col.without_props()) {
            if hit.normal[2] >= 0.55 && hit.point[2] > p[2] && hit.point[2] <= p[2] + 0.98 {
                self.bipeds[bi].pos[2] = hit.point[2] + 0.03;
                if self.bipeds[bi].vel[2] < 0.0 {
                    self.bipeds[bi].vel[2] = 0.0;
                }
            }
        }
    }

    /// Remove biped `bi` from any vehicle seat without teleporting (used on death/disconnect).
    pub fn clear_biped_vehicle_seats(&mut self, bi: usize) {
        let target = bi as i16;
        for v in &mut self.vehicles {
            for s in &mut v.seats {
                if *s == target {
                    *s = -1;
                    v.at_rest = false;
                }
            }
        }
    }

    /// World-space seat anchor positions `[Driver, Gunner/LeftTread, Passenger/RightTread]` for vehicle `v`.
    pub fn vehicle_seat_positions(v: &Vehicle) -> [[f32; 3]; 3] {
        let vpos = v.pos;
        let vyaw = v.yaw;
        let (sy, cy) = sim_sin_cos(vyaw);
        match v.kind {
            VehicleKind::Warthog => [
                v.local_to_world([0.18, 0.30, 0.28]),
                v.local_to_world([-0.68, 0.00, 0.52]),
                v.local_to_world([0.18, -0.30, 0.28]),
            ],
            VehicleKind::Scorpion => [
                // Driver hatch (exact `frame hatch driver`), Left tread rider, Right tread rider
                v.local_to_world([0.25, 0.19, 0.64]),
                v.local_to_world([0.38, 0.72, 0.60]),
                v.local_to_world([0.38, -0.72, 0.60]),
            ],
            VehicleKind::Banshee => [
                v.local_to_world([-0.18, 0.0, 0.55]),
                v.local_to_world([-0.18, 0.0, 0.55]),
                v.local_to_world([-0.18, 0.0, 0.55]),
            ],
            VehicleKind::Ghost => {
                // Exact retail `vehicles\ghost\ghost.mode`: `frame hull`(0.393,0,0.171) +
                // `frame seat`(-0.209,0,-0.071) + `marker 'driver'`(-0.259,0,0.014) = (-0.075, 0.0, 0.114)!
                let seat_pt = v.local_to_world([-0.075, 0.0, 0.114]);
                [seat_pt, seat_pt, seat_pt]
            }
            _ => [
                [vpos[0] + 0.18 * cy - 0.30 * sy, vpos[1] + 0.18 * sy + 0.30 * cy, vpos[2] + 0.28],
                [vpos[0] - 0.68 * cy, vpos[1] - 0.68 * sy, vpos[2] + 0.52],
                [vpos[0] + 0.18 * cy + 0.30 * sy, vpos[1] + 0.18 * sy - 0.30 * cy, vpos[2] + 0.28],
            ],
        }
    }

    /// Spawn iconic Level 2 (*Halo* `a30_a`) vehicles right near the landing valley!
    pub fn spawn_a30_vehicles(&mut self) {
        // Driveable M12 Warthog right ahead of the player on the valley meadow!
        let _ = self.spawn_vehicle(VehicleKind::Warthog, [31.8, -98.2, 58.6], 1.55);
        // Parked flyable Banshee nearby so the player can test both Warthog & Banshee!
        let _ = self.spawn_vehicle(VehicleKind::Banshee, [26.5, -94.0, 58.8], 1.40);
        // AI-piloted Covenant Banshee patrolling overhead in the canyon!
        if let Ok(bi) = self.spawn_vehicle(VehicleKind::Banshee, [18.0, -75.0, 69.0], 0.0) {
            self.vehicles[bi].has_waypoint = true;
            self.vehicles[bi].hover_center = [24.0, -78.0, 69.0];
        }
        // UNSC Pelican hovering on approach over the valley ridge!
        if let Ok(pi) = self.spawn_vehicle(VehicleKind::Pelican, [12.0, -68.0, 74.0], -0.4) {
            self.vehicles[pi].has_waypoint = true;
            self.vehicles[pi].waypoint = [28.0, -86.0, 66.0];
        }
    }

    /// Return `(vehicle_index, SeatRole)` if biped `bi` is currently inside a vehicle.
    pub fn biped_vehicle(&self, bi: usize) -> Option<(usize, SeatRole)> {
        for (vi, v) in self.vehicles.iter().enumerate() {
            if !v.active { continue; }
            if v.seats[0] == bi as i16 { return Some((vi, SeatRole::Driver)); }
            if v.seats[1] == bi as i16 { return Some((vi, SeatRole::Gunner)); }
            if v.seats[2] == bi as i16 { return Some((vi, SeatRole::Passenger)); }
        }
        None
    }

    /// True when `bi` can aim, fire, scope, throw grenades, or carry a CTF flag
    /// (on foot, Warthog passenger, or Scorpion left/right tread passenger).
    /// False for any Driver seat and for the Warthog rear LAAG turret Gunner.
    pub fn seat_allows_handheld_weapons(&self, bi: usize) -> bool {
        match self.biped_vehicle(bi) {
            None => true,
            Some((_, SeatRole::Passenger)) => true,
            Some((vi, SeatRole::Gunner)) => self.vehicles[vi].kind == VehicleKind::Scorpion,
            Some((_, SeatRole::Driver)) => false,
        }
    }

    /// Index of nearest flipped Warthog within `2.75 wu` of biped `bi` ("Press [Use] to flip Warthog").
    pub fn near_flippable_warthog(&self, bi: usize) -> Option<usize> {
        if bi >= MAX_BIPEDS || !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
            return None;
        }
        let bpos = self.bipeds[bi].pos;
        let mut best: Option<(usize, f32)> = None;
        for (vi, v) in self.vehicles.iter().enumerate() {
            if !v.active || !v.is_flipped() || v.upending_ticks > 0 {
                continue;
            }
            let c = v.com_world();
            let dx = c[0] - bpos[0];
            let dy = c[1] - bpos[1];
            let dz = c[2] - bpos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 <= 2.75 * 2.75 && best.map_or(true, |(_, bd)| d2 < bd) {
                best = Some((vi, d2));
            }
        }
        best.map(|(vi, _)| vi)
    }

    /// OpenCE `_player_action_result_flip_vehicle` (`players.c:1986-2017`): start 30-tick roll-upright torque!
    pub fn start_flip_warthog(&mut self, bi: usize, vi: usize) -> bool {
        if vi >= MAX_VEHICLES || bi >= MAX_BIPEDS || !self.vehicles[vi].active || !self.vehicles[vi].is_flipped() {
            return false;
        }
        let bpos = self.bipeds[bi].pos;
        let v = &mut self.vehicles[vi];
        let com = v.com_world();
        let approach = [com[0] - bpos[0], com[1] - bpos[1], com[2] - bpos[2]];
        let l = v.left();
        // Choose roll sign that rolls the Warthog away from the player onto its wheels
        v.upending_dir = if dot3(approach, l) >= 0.0 { 1 } else { -1 };
        v.upending_ticks = 1;
        v.at_rest = false;
        v.on_ground = false;
        v.vel[2] = v.vel[2].max(2.15);
        self.audio_queue.push_3d(pack_format::SoundId::WarthogSuspension, com, 0.90);
        true
    }

    /// True if biped `bi` is on foot within interact radius of a drivable or flippable vehicle.
    pub fn near_enterable_vehicle(&self, bi: usize) -> bool {
        if bi >= MAX_BIPEDS || !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
            return false;
        }
        if self.near_flippable_warthog(bi).is_some() {
            return true;
        }
        let bpos = self.bipeds[bi].pos;
        for v in &self.vehicles {
            if !v.active || v.kind == VehicleKind::Pelican || v.kind == VehicleKind::CovenantDropship || v.is_flipped() {
                continue;
            }
            let c = v.com_world();
            let dx = c[0] - bpos[0];
            let dy = c[1] - bpos[1];
            let dz = c[2] - bpos[2];
            let r_enter = if v.kind == VehicleKind::Scorpion { 2.85f32 } else { 2.4f32 };
            if dx * dx + dy * dy + dz * dz <= r_enter * r_enter {
                return true;
            }
        }
        false
    }

    /// Enter the nearest upright active vehicle within interact radius into the first open seat.
    pub fn enter_nearest_vehicle(&mut self, bi: usize) -> bool {
        if self.biped_vehicle(bi).is_some() {
            return false;
        }
        let bpos = self.bipeds[bi].pos;
        let mut best: Option<(usize, f32)> = None;
        for (vi, v) in self.vehicles.iter().enumerate() {
            if !v.active || v.kind == VehicleKind::Pelican || v.kind == VehicleKind::CovenantDropship || v.is_flipped() {
                continue;
            }
            let c = v.com_world();
            let dx = c[0] - bpos[0];
            let dy = c[1] - bpos[1];
            let dz = c[2] - bpos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            let r_enter = if v.kind == VehicleKind::Scorpion { 2.85f32 } else { 2.4f32 };
            if d2 <= r_enter * r_enter && best.map_or(true, |(_, bd)| d2 < bd) {
                best = Some((vi, d2));
            }
        }
        if let Some((vi, _)) = best {
            let max_s = self.vehicles[vi].max_seats();
            let carrying_flag = self.mp_objective.is_carrying_objective_weapon(bi);
            let pref: [usize; 3] = if self.vehicles[vi].kind == VehicleKind::Warthog {
                let v = self.vehicles[vi];
                let (sy, cy) = sim_sin_cos(v.yaw);
                let rx = bpos[0] - v.pos[0];
                let ry = bpos[1] - v.pos[1];
                let fwd_d = rx * cy + ry * sy;
                let right_d = rx * sy - ry * cy;
                if carrying_flag && v.seats[0] >= 0 && v.seats[2] < 0 {
                    [2, 0, 1] // Halo CE CTF Warthog run: flag carrier hops straight into Passenger seat!
                } else if v.seats[0] >= 0 && fwd_d < -0.55 {
                    [1, 0, 2] // Strictly behind rear turret -> Gunner first
                } else if right_d > 0.35 && v.seats[0] >= 0 {
                    [2, 0, 1] // Right side while driver occupied -> Passenger
                } else {
                    [0, 1, 2] // Default -> Driver first
                }
            } else {
                [0, 1, 2]
            };
            for &s in &pref {
                if s < max_s && self.vehicles[vi].seats[s] < 0 {
                    self.vehicles[vi].seats[s] = bi as i16;
                    self.vehicles[vi].gunner_idle_ticks = 0;
                    self.vehicles[vi].at_rest = false;
                    self.bipeds[bi].scoped = false;
                    self.bipeds[bi].zoom_level = 0;
                    self.bipeds[bi].vel = [0.0; 3];
                    if s == 0 && self.vehicles[vi].kind == VehicleKind::Warthog {
                        let vp = self.vehicles[vi].pos;
                        self.vehicles[vi].engine_rpm = self.vehicles[vi].engine_rpm.max(0.28);
                        self.audio_queue.push_3d(pack_format::SoundId::WarthogEnter, vp, 0.92);
                    }
                    return true;
                }
            }
        }
        false
    }

    /// Exit current vehicle cleanly to its horizontal left side (`1.4 wu` offset, safe even if tilted/flipped).
    pub fn exit_vehicle(&mut self, bi: usize) -> bool {
        self.exit_vehicle_with_col(bi, CollisionWorld::EMPTY)
    }

    /// Collision-aware vehicle exit: tests Left, Right, Rear, and Roof exit candidates so exiting on a
    /// steep Blood Gulch hillside or beside a base wall NEVER embeds the player underneath terrain or behind a wall!
    pub fn exit_vehicle_with_col(&mut self, bi: usize, col: CollisionWorld<'_>) -> bool {
        let Some((vi, seat)) = self.biped_vehicle(bi) else {
            return false;
        };
        let (vpos, com, vyaw, vvel, vkind) = {
            let v = &mut self.vehicles[vi];
            v.seats[seat as usize] = -1;
            v.at_rest = false;
            (v.pos, v.com_world(), v.yaw, v.vel, v.kind)
        };
        if seat == SeatRole::Driver && matches!(vkind, VehicleKind::Warthog | VehicleKind::Scorpion) {
            self.audio_queue.push_3d(pack_format::SoundId::WarthogExit, vpos, 0.85);
        }
        let (sy, cy) = sim_sin_cos(vyaw);
        let side_dist = if vkind == VehicleKind::Scorpion { 1.95f32 } else { 1.40f32 };
        let safe_z = com[2].max(vpos[2]) + 0.25;
        let candidates = [
            [com[0] - sy * side_dist, com[1] + cy * side_dist, safe_z], // Left side (retail default)
            [com[0] + sy * side_dist, com[1] - cy * side_dist, safe_z], // Right side fallback
            [com[0] - cy * side_dist, com[1] - sy * side_dist, safe_z], // Rear fallback
            [com[0], com[1], safe_z + 0.85],                            // Above hull fallback
        ];
        let mut chosen = candidates[0];
        if !col.tris.is_empty() {
            let bsp_only = col.without_props();
            let origin_check = [com[0], com[1], safe_z];
            for &cand in &candidates {
                if crate::collision::check_wall_segment(origin_check, cand, bsp_only).is_some() {
                    continue;
                }
                let mut pos = cand;
                if let Some(fh) = crate::collision::raycast_world([pos[0], pos[1], pos[2] + 1.35], [0.0, 0.0, -1.0], 2.20, bsp_only) {
                    if fh.normal[2] >= 0.55 && fh.point[2] > pos[2] && fh.point[2] <= pos[2] + 1.25 {
                        pos[2] = fh.point[2] + 0.05;
                    }
                }
                chosen = pos;
                break;
            }
        }
        self.bipeds[bi].pos = chosen;
        self.bipeds[bi].vel = [vvel[0] * 0.3, vvel[1] * 0.3, 0.55];
        self.bipeds[bi].on_ground = false;
        self.clamp_biped_above_floor(bi, col);
        true
    }

    /// Switch seats inside a multi-seat Warthog (Driver -> Gunner -> Passenger -> Driver, Step 6.5).
    pub fn cycle_vehicle_seat(&mut self, bi: usize) -> bool {
        let Some((vi, cur_seat)) = self.biped_vehicle(bi) else {
            return false;
        };
        let max_s = self.vehicles[vi].max_seats();
        if max_s <= 1 {
            return false;
        }
        for step in 1..max_s {
            let next_s = (cur_seat as usize + step) % max_s;
            if self.vehicles[vi].seats[next_s] < 0 {
                self.vehicles[vi].seats[cur_seat as usize] = -1;
                self.vehicles[vi].seats[next_s] = bi as i16;
                return true;
            }
        }
        false
    }

    /// Step all active vehicles, player driving/gunning, AI Marine gunners, and dropships (Phase 6).
    pub fn step_vehicles(&mut self, cv: ControlValues, col: CollisionWorld<'_>) {
        let pi = self.player_index;

        // Handle player enter/exit/flip (Reload/Use tap) and Warthog seat cycling (Switch Weapon tap)
        let in_veh = self.biped_vehicle(pi);
        if cv.use_action || cv.reload {
            if in_veh.is_some() {
                self.exit_vehicle_with_col(pi, col);
            } else if let Some(fvi) = self.near_flippable_warthog(pi) {
                self.start_flip_warthog(pi, fvi);
            } else if self.enter_nearest_vehicle(pi) {
                // Entered vehicle!
            }
        } else if cv.change_weapon && in_veh.is_some() {
            self.cycle_vehicle_seat(pi);
        }

        // Eject dead/invalid occupants from ALL active vehicles (Warthog, Ghost, Banshee, Scorpion)
        // and clamp their corpse cleanly above terrain so tilted/flipped vehicle deaths never drop under the floor!
        for vi in 0..MAX_VEHICLES {
            if !self.vehicles[vi].active {
                continue;
            }
            for s in 0..3 {
                let occ = self.vehicles[vi].seats[s];
                if occ >= 0 {
                    let oi = occ as usize;
                    if oi >= MAX_BIPEDS || !self.bipeds[oi].active || self.bipeds[oi].health <= 0.0 {
                        self.vehicles[vi].seats[s] = -1;
                        self.vehicles[vi].at_rest = false;
                        if oi < MAX_BIPEDS && self.bipeds[oi].active {
                            self.bipeds[oi].on_ground = false;
                            self.clamp_biped_above_floor(oi, col);
                        }
                    }
                }
            }
        }

        // Step 6.13: Allied Marines/teammates near an actively driven Warthog board the Gunner seat,
        // AND dismount cleanly (just like Halo CE!) if the driver exits, dies, or combat moves out of range!
        let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id);
        for vi in 0..MAX_VEHICLES {
            if !self.vehicles[vi].active || self.vehicles[vi].kind != VehicleKind::Warthog {
                continue;
            }
            let drv = self.vehicles[vi].seats[0];
            let gun = self.vehicles[vi].seats[1];
            if self.vehicles[vi].ai_board_cd > 0 {
                self.vehicles[vi].ai_board_cd -= 1;
            }
            // Auto-board allied teammates:
            // - When the PLAYER drives a Warthog: allies happily board Gunner (`seats[1]`) then Passenger (`seats[2]`).
            // - When an AI bot drives in MP: NEVER pack a 3rd AI passenger, and only occasionally take a gunner
            //   within tight range early in the ride so AI Warthogs stay fair, brief skirmish raids!
            let player_is_drv = drv == pi as i16;
            let allow_ally_board = drv >= 0 && (drv as usize) < MAX_BIPEDS && if !is_mp || player_is_drv {
                self.vehicles[vi].seats[1] < 0 || self.vehicles[vi].seats[2] < 0
            } else {
                self.vehicles[vi].seats[1] < 0
                    && self.vehicles[vi].ai_drive_ticks < 140
                    && (self.tick_count % 60) == (vi as u32 % 60)
                    && self.next_rand_f32() < 0.30
            };
            if allow_ally_board {
                let vp = self.vehicles[vi].pos;
                let dteam = self.bipeds[drv as usize].team;
                let board_r = if !is_mp { 4.2f32 } else if player_is_drv { 3.4f32 } else { 2.4f32 };
                for bi in 0..MAX_BIPEDS {
                    if bi == pi || bi == drv as usize || !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 {
                        continue;
                    }
                    if self.bipeds[bi].team == dteam && self.biped_vehicle(bi).is_none() {
                        let dx = self.bipeds[bi].pos[0] - vp[0];
                        let dy = self.bipeds[bi].pos[1] - vp[1];
                        let dz = self.bipeds[bi].pos[2] - vp[2];
                        if dx * dx + dy * dy + dz * dz < board_r * board_r {
                            if self.vehicles[vi].seats[1] < 0 {
                                self.vehicles[vi].seats[1] = bi as i16;
                                self.vehicles[vi].gunner_idle_ticks = 0;
                                self.vehicles[vi].ai_burst_shots = 0;
                                break;
                            } else if (!is_mp || player_is_drv) && self.vehicles[vi].seats[2] < 0 {
                                self.vehicles[vi].seats[2] = bi as i16;
                                break;
                            }
                        }
                    }
                }
            }
            // In Blood Gulch MP, AI bots RARELY take a Warthog on their own:
            // - Never during the opening 6 seconds (`tick_count >= 180`) so players get first pick.
            // - 20-second cooldown (`ai_board_cd == 0`) after any AI driver exits.
            // - Global cap of AT MOST 1 AI-driven Warthog on the entire map, rolled every 5s at 20% chance!
            if is_mp
                && matches!(
                    self.script_vm.mission_id,
                    pack_format::campaign::BLOOD_GULCH_MISSION_ID
                        | pack_format::campaign::SIDEWINDER_MISSION_ID
                )
                && self.tick_count >= 180
                && self.vehicles[vi].ai_board_cd == 0
                && self.vehicles[vi].seats[0] < 0
                && self.vehicles[vi].health >= 150.0
                && (self.tick_count % 150) == (vi as u32 % 150)
            {
                let any_ai_hog = self.vehicles.iter().any(|ov| {
                    ov.active
                        && ov.kind == VehicleKind::Warthog
                        && ov.seats[0] >= 0
                        && (ov.seats[0] as usize) != pi
                });
                if !any_ai_hog && self.next_rand_f32() < 0.20 {
                    let vp = self.vehicles[vi].pos;
                    let mut best_drv: Option<(usize, f32)> = None;
                    for bi in 0..MAX_BIPEDS {
                        if bi == pi || !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
                            continue;
                        }
                        let bteam = self.bipeds[bi].team;
                        let dx = self.bipeds[bi].pos[0] - vp[0];
                        let dy = self.bipeds[bi].pos[1] - vp[1];
                        let dz = self.bipeds[bi].pos[2] - vp[2];
                        let d2 = dx * dx + dy * dy + dz * dz;
                        if d2 < 2.8 * 2.8 && best_drv.map_or(true, |(_, bd)| d2 < bd) {
                            let enemy_too_close = self.bipeds.iter().enumerate().any(|(ti, tb)| {
                                ti != bi && tb.active && tb.health > 0.0 && tb.team != bteam && {
                                    let ex = tb.pos[0] - vp[0];
                                    let ey = tb.pos[1] - vp[1];
                                    ex * ex + ey * ey < 8.0 * 8.0
                                }
                            });
                            if !enemy_too_close && self.bipeds[bi].shield >= 40.0 {
                                best_drv = Some((bi, d2));
                            }
                        }
                    }
                    if let Some((bi, _)) = best_drv {
                        self.vehicles[vi].seats[0] = bi as i16;
                        self.vehicles[vi].ai_stuck_ticks = 0;
                        self.vehicles[vi].ai_reverse_ticks = 0;
                        self.vehicles[vi].ai_drive_ticks = 0;
                        self.vehicles[vi].engine_rpm = 0.28;
                        self.audio_queue.push_3d(pack_format::SoundId::WarthogEnter, vp, 0.72);
                    }
                }
            }
            // Dismount Passenger AI if driver leaves/dies so passengers never sit stranded in empty Warthogs!
            let pass = self.vehicles[vi].seats[2];
            if pass >= 0 && pass != pi as i16 && self.vehicles[vi].seats[0] < 0 {
                self.exit_vehicle_with_col(pass as usize, col);
            }
            // Authentic Halo CE AI gunner dismount: never get stuck in a parked Warthog turret!
            if gun >= 0 && gun != pi as i16 {
                let gi = gun as usize;
                let gteam = self.bipeds[gi].team;
                let vp = self.vehicles[vi].pos;
                let mut enemy_in_range = false;
                let check_r2 = if is_mp { 18.0 * 18.0 } else { 24.0 * 24.0 };
                for ti in 0..MAX_BIPEDS {
                    let tb = &self.bipeds[ti];
                    if !tb.active || tb.health <= 0.0 || tb.team == gteam {
                        continue;
                    }
                    let dx = tb.pos[0] - vp[0];
                    let dy = tb.pos[1] - vp[1];
                    let dz = tb.pos[2] - vp[2];
                    if dx * dx + dy * dy + dz * dz < check_r2 {
                        enemy_in_range = true;
                        break;
                    }
                }
                let no_driver = self.vehicles[vi].seats[0] < 0;
                if no_driver || !enemy_in_range {
                    self.vehicles[vi].gunner_idle_ticks = self.vehicles[vi].gunner_idle_ticks.saturating_add(1);
                } else {
                    self.vehicles[vi].gunner_idle_ticks = 0;
                }
                let limit: u16 = if is_mp {
                    if no_driver { 18 } else { 90 } // ~0.6s after driver exits or 3s quiet in MP!
                } else if no_driver && !enemy_in_range {
                    60 // 2.0s in Campaign when alone & quiet
                } else if no_driver {
                    150 // 5.0s if defending parked Warthog without driver
                } else {
                    u16::MAX // stay on turret while player is driving in Campaign!
                };
                let mp_gunner_bail = is_mp
                    && self.vehicles[vi].seats[0] != pi as i16
                    && self.bipeds[gi].shield <= 12.0;
                if mp_gunner_bail || self.vehicles[vi].gunner_idle_ticks >= limit {
                    self.vehicles[vi].gunner_idle_ticks = 0;
                    self.exit_vehicle_with_col(gi, col);
                }
            }
        }

        for vi in 0..MAX_VEHICLES {
            if !self.vehicles[vi].active {
                if self.vehicles[vi].respawn_ticks > 0 {
                    self.vehicles[vi].respawn_ticks -= 1;
                    if self.vehicles[vi].respawn_ticks == 0 {
                        self.respawn_vehicle_slot(vi);
                    }
                }
                continue;
            }
            if self.vehicles[vi].kind.is_destructible() && self.vehicles[vi].health <= 0.0 {
                self.detonate_vehicle(vi, MAX_BIPEDS, col);
                continue;
            }
            if is_mp && self.vehicles[vi].kind.is_destructible() && self.vehicles[vi].pos[2] < -15.0 {
                for s in 0..3 {
                    let occ = self.vehicles[vi].seats[s];
                    if occ >= 0 && (occ as usize) < MAX_BIPEDS {
                        self.exit_vehicle_with_col(occ as usize, col);
                    }
                }
                self.vehicles[vi].active = false;
                self.vehicles[vi].respawn_ticks = 30 * 20;
                continue;
            }
            self.emit_vehicle_damage_fx(vi);
            if self.vehicles[vi].fire_cooldown > 0 {
                self.vehicles[vi].fire_cooldown -= 1;
            }
            if self.vehicles[vi].boost_cooldown > 0 {
                self.vehicles[vi].boost_cooldown -= 1;
            }

            let kind = self.vehicles[vi].kind;
            let driver = self.vehicles[vi].seats[0];
            let gunner = self.vehicles[vi].seats[1];
            let player_driving = driver == pi as i16;
            let player_gunning = gunner == pi as i16;

            // Update player look angles while inside vehicle (plus optional StickMoves left/right steer assist)
            if player_driving || player_gunning || self.vehicles[vi].seats[2] == pi as i16 {
                let pb = &mut self.bipeds[pi];
                let mut dyaw = cv.look_yaw * 0.068;
                if player_driving && kind == VehicleKind::Warthog && cv.look_yaw.abs() < 0.05 && cv.move_right.abs() > 0.15 {
                    dyaw -= cv.move_right * 0.055;
                }
                pb.yaw += dyaw;
                pb.pitch = (pb.pitch + cv.look_pitch * 0.055).clamp(-1.05, 1.05);
            }

            match kind {
                VehicleKind::Warthog => {
                    let hdrv = player_driving.then_some(pi);
                    self.step_warthog(vi, hdrv, cv, col);
                    // Turret / LAAG Chaingun (Step 6.4 & 6.13)
                    if player_gunning {
                        let ty = self.bipeds[pi].yaw;
                        let tp = self.bipeds[pi].pitch;
                        self.vehicles[vi].turret_yaw = ty;
                        self.vehicles[vi].turret_pitch = tp;
                        if cv.fire && self.vehicles[vi].fire_cooldown == 0 {
                            self.fire_warthog_chaingun(vi, pi, ty, tp, col);
                        }
                    } else if gunner >= 0 && (gunner as usize) < MAX_BIPEDS {
                        // Balanced AI Warthog Gunner: realistic turret slew rate, short LAAG bursts with breather pauses,
                        // and authentic Halo CE chaingun spread (never an aimbot laser!).
                        let gi = gunner as usize;
                        if self.bipeds[gi].active && self.bipeds[gi].health > 0.0 {
                            let gteam = self.bipeds[gi].team;
                            let vpos = self.vehicles[vi].pos;
                            let gun_r = if is_mp { 22.0f32 } else { 20.0f32 };
                            let mut best_t: Option<(usize, f32)> = None;
                            for ti in 0..MAX_BIPEDS {
                                let tb = &self.bipeds[ti];
                                if !tb.active || tb.health <= 0.0 || tb.team == gteam {
                                    continue;
                                }
                                let t_ban = self.biped_vehicle(ti).is_some_and(|(bvi, _)| self.vehicles[bvi].kind == VehicleKind::Banshee);
                                let eff_r = if t_ban { 38.0f32 } else { gun_r };
                                let dx = tb.pos[0] - vpos[0];
                                let dy = tb.pos[1] - vpos[1];
                                let dz = tb.pos[2] - vpos[2];
                                let d2 = dx * dx + dy * dy + dz * dz;
                                let score_d2 = if t_ban { d2 * 0.55 } else { d2 };
                                if d2 < eff_r * eff_r && best_t.map_or(true, |(_, bd)| score_d2 < bd) {
                                    best_t = Some((ti, score_d2));
                                }
                            }
                            if let Some((ti, _)) = best_t {
                                let t_veh = self.biped_vehicle(ti).map(|(bvi, _)| bvi);
                                let mut tpos = t_veh.map_or(self.bipeds[ti].eye_pos(), |bvi| self.vehicles[bvi].com_world());
                                let muzzle_z = vpos[2] + 0.85;
                                let raw_dx = tpos[0] - vpos[0];
                                let raw_dy = tpos[1] - vpos[1];
                                let raw_dz = tpos[2] - muzzle_z;
                                let raw_dist = sqrtf_approx(raw_dx * raw_dx + raw_dy * raw_dy + raw_dz * raw_dz).max(0.1);
                                if let Some(bvi) = t_veh {
                                    // Fair predictive lead for fast-flying Banshees & Ghosts!
                                    let t_lead = (raw_dist / 24.0).clamp(0.0, 0.85) * 0.72;
                                    let vv = self.vehicles[bvi].vel;
                                    tpos = [tpos[0] + vv[0] * t_lead, tpos[1] + vv[1] * t_lead, tpos[2] + vv[2] * t_lead];
                                }
                                let dx = tpos[0] - vpos[0];
                                let dy = tpos[1] - vpos[1];
                                let dz = tpos[2] - muzzle_z;
                                let dist = sqrtf_approx(dx * dx + dy * dy + dz * dz).max(0.1);
                                let want_ty = lib_atan2(dy, dx);
                                let want_tp = (dz / dist).clamp(-0.6, 0.95);
                                let max_slew = if is_mp { 0.095f32 } else { 0.14f32 };
                                let dyaw = wrap_angle(want_ty - self.vehicles[vi].turret_yaw);
                                let cur_ty = wrap_angle(self.vehicles[vi].turret_yaw + dyaw.clamp(-max_slew, max_slew));
                                let dpitch = want_tp - self.vehicles[vi].turret_pitch;
                                let cur_tp = (self.vehicles[vi].turret_pitch + dpitch.clamp(-0.08, 0.08)).clamp(-0.6, 0.95);
                                self.vehicles[vi].turret_yaw = cur_ty;
                                self.vehicles[vi].turret_pitch = cur_tp;
                                let g_orig = [vpos[0], vpos[1], muzzle_z];
                                let g_dir = [raw_dx / raw_dist, raw_dy / raw_dist, raw_dz / raw_dist];
                                let g_blocked = if t_veh.is_some() {
                                    crate::collision::raycast_blocked_world(g_orig, g_dir, (raw_dist - 0.45).max(0.1), col)
                                } else {
                                    self.raycast_all_blocked_ignoring_vehicle(
                                        g_orig,
                                        g_dir,
                                        (raw_dist - 0.35).max(0.1),
                                        col,
                                        Some(vi),
                                    )
                                };
                                if !g_blocked && dyaw.abs() < 0.22 && self.vehicles[vi].fire_cooldown == 0 {
                                    let spread = if is_mp {
                                        if self.vehicles[vi].seats[0] == pi as i16 { 0.075f32 } else { 0.125f32 }
                                    } else {
                                        0.045f32
                                    };
                                    let jx = (self.next_rand_f32() * 2.0 - 1.0) * spread;
                                    let jy = (self.next_rand_f32() * 2.0 - 1.0) * (spread * 0.65);
                                    self.fire_warthog_chaingun(vi, gi, cur_ty + jx, (cur_tp + jy).clamp(-0.6, 0.95), col);
                                    if is_mp {
                                        self.vehicles[vi].ai_burst_shots = self.vehicles[vi].ai_burst_shots.saturating_add(1);
                                        if self.vehicles[vi].ai_burst_shots >= 4 {
                                            self.vehicles[vi].ai_burst_shots = 0;
                                            self.vehicles[vi].fire_cooldown = 24; // ~0.8s breather between bursts!
                                        } else {
                                            self.vehicles[vi].fire_cooldown = 7; // moderate burst cadence
                                        }
                                    } else {
                                        self.vehicles[vi].fire_cooldown = 4;
                                    }
                                }
                            }
                        }
                    }
                    // AI Passenger (`seats[2]`) fires their held weapon out the side at enemies within 22 wu!
                    let passenger = self.vehicles[vi].seats[2];
                    if self.vehicles[vi].passenger_fire_cd > 0 {
                        self.vehicles[vi].passenger_fire_cd -= 1;
                    }
                    if passenger >= 0 && passenger != pi as i16 && (passenger as usize) < MAX_BIPEDS && self.vehicles[vi].passenger_fire_cd == 0 {
                        let psi = passenger as usize;
                        if self.bipeds[psi].active && self.bipeds[psi].health > 0.0 {
                            let pteam = self.bipeds[psi].team;
                            let pe = self.bipeds[psi].eye_pos();
                            let mut best_pt: Option<(usize, f32)> = None;
                            for ti in 0..MAX_BIPEDS {
                                let tb = &self.bipeds[ti];
                                if !tb.active || tb.health <= 0.0 || tb.team == pteam { continue; }
                                let dx = tb.pos[0] - pe[0];
                                let dy = tb.pos[1] - pe[1];
                                let dz = tb.pos[2] - pe[2];
                                let d2 = dx * dx + dy * dy + dz * dz;
                                if d2 < 22.0 * 22.0 && best_pt.map_or(true, |(_, bd)| d2 < bd) {
                                    best_pt = Some((ti, d2));
                                }
                            }
                            if let Some((ti, _)) = best_pt {
                                let te = self.bipeds[ti].eye_pos();
                                let dx = te[0] - pe[0];
                                let dy = te[1] - pe[1];
                                let dz = te[2] - pe[2];
                                let d = sqrtf_approx(dx * dx + dy * dy + dz * dz).max(0.1);
                                let dir = [dx / d, dy / d, dz / d];
                                self.bipeds[psi].yaw = lib_atan2(dy, dx);
                                if !self.raycast_all_blocked_ignoring_vehicle(pe, dir, (d - 0.35).max(0.1), col, Some(vi)) {
                                    let muzzle = [pe[0] + dir[0] * 0.45, pe[1] + dir[1] * 0.45, pe[2] + dir[2] * 0.45];
                                    let wk = self.ai[psi].weapon_kind;
                                    let pkind = if wk == 5 { ProjectileKind::Needle } else if wk == 2 || wk == 3 { ProjectileKind::PlasmaBolt } else { ProjectileKind::Bullet };
                                    let jx = (self.next_rand_f32() * 2.0 - 1.0) * 0.12;
                                    let jy = (self.next_rand_f32() * 2.0 - 1.0) * 0.12;
                                    let jz = (self.next_rand_f32() * 2.0 - 1.0) * 0.08;
                                    let pvel = [(dir[0] + jx) * 14.0, (dir[1] + jy) * 14.0, (dir[2] + jz) * 14.0];
                                    let _ = self.spawn_projectile(pkind, psi as u16, muzzle, pvel, 36);
                                    self.audio_queue.push_3d(pack_format::SoundId::AssaultRifleFire, muzzle, 0.72);
                                    self.vehicles[vi].passenger_fire_cd = 18;
                                }
                            }
                        }
                    }
                }
                VehicleKind::Banshee => {
                    let hdrv = player_driving.then_some(pi);
                    self.step_banshee(vi, hdrv, cv, None, col);
                }
                VehicleKind::Ghost => {
                    let hdrv = player_driving.then_some(pi);
                    self.step_ghost(vi, hdrv, cv, None, col);
                }
                VehicleKind::Scorpion => {
                    let hdrv = player_driving.then_some(pi);
                    self.step_scorpion(vi, hdrv, cv, None, col);
                }
                VehicleKind::Pelican | VehicleKind::CovenantDropship => {
                    self.step_dropship(vi);
                }
            }

            // Lock seated bipeds to exact Halo CE vehicle seat anchors (full 3D rigid-body basis!)
            let vcopy = self.vehicles[vi];
            let vyaw = vcopy.yaw;
            let seat_world = Self::vehicle_seat_positions(&vcopy);
            for s in 0..3 {
                let bi = self.vehicles[vi].seats[s];
                if bi >= 0 && (bi as usize) < MAX_BIPEDS {
                    let b = &mut self.bipeds[bi as usize];
                    b.pos = seat_world[s];
                    b.vel = self.vehicles[vi].vel;
                    b.on_ground = true;
                    if s == 0 && bi as usize != pi {
                        b.yaw = vyaw;
                    }
                }
            }
        }
    }

    /// Ensure room for `needed` vehicle projectiles inside a networked slot cap (`ARENA_SLOTS = 12`
    /// or 1v1 `SLOTS = 28`). When rapid-fire Ghost/Banshee/Warthog bursts saturate the wire slots,
    /// cleanly recycle the oldest in-flight `PlasmaBolt` or `Bullet` (smallest `fuse_ticks`, never
    /// evicting rockets, fuel rods, grenades, or needles!) so sustained vehicle fire NEVER jams.
    fn ensure_vehicle_proj_capacity(&mut self, proj_slot_cap: Option<usize>, needed: usize) -> bool {
        let Some(slots) = proj_slot_cap else {
            return true;
        };
        let slots = slots.min(crate::MAX_PROJECTILES);
        let pool = (slots + halo_net::play::MAX_PLAYERS).min(crate::MAX_PROJECTILES);
        let mut used = self.projectiles[..pool]
            .iter()
            .filter(|p| p.active && p.fuse_ticks != 0)
            .count();
        while used + needed > slots {
            let mut oldest: Option<(usize, u16)> = None;
            for (idx, p) in self.projectiles[..slots].iter().enumerate() {
                if !p.active || p.fuse_ticks == 0 {
                    continue;
                }
                if !matches!(p.kind, ProjectileKind::PlasmaBolt | ProjectileKind::Bullet) {
                    continue;
                }
                if oldest.is_none_or(|(_, best_f)| p.fuse_ticks < best_f) {
                    oldest = Some((idx, p.fuse_ticks));
                }
            }
            let Some((evict_idx, _)) = oldest else {
                return false;
            };
            self.projectiles[evict_idx] = crate::Projectile::EMPTY;
            used -= 1;
        }
        true
    }

    /// Authoritative multi-player arena vehicle step (Blood Gulch Warthogs & Ghosts):
    /// handles per-seat `[X]` enter/exit/flip & seat-switch, driver steering, LAAG gunner aim/fire,
    /// roadkill splatters, and vehicle respawns (void/destroyed 20s, abandoned 45s).
    /// Returns `consumed_use[seat]` for seats that interacted with a vehicle on this tick.
    pub fn step_mp_arena_vehicles(
        &mut self,
        inputs: &[ControlValues; halo_net::play::MAX_PLAYERS],
        active_mask: u8,
        player_count: usize,
        proj_slot_cap: Option<usize>,
        col: CollisionWorld<'_>,
    ) -> [bool; halo_net::play::MAX_PLAYERS] {
        use halo_net::play::vehicles::ARENA_VEHICLES;
        let mut consumed_use = [false; halo_net::play::MAX_PLAYERS];
        let count = player_count.min(halo_net::play::MAX_PLAYERS);

        // 1. Eject any dead or inactive occupant immediately.
        for vi in 0..ARENA_VEHICLES {
            if !self.vehicles[vi].active {
                continue;
            }
            for s in 0..3 {
                let occ = self.vehicles[vi].seats[s];
                if occ >= 0 {
                    let oi = occ as usize;
                    if oi >= count
                        || (active_mask & (1 << oi)) == 0
                        || !self.bipeds[oi].active
                        || self.bipeds[oi].health <= 0.0
                    {
                        self.vehicles[vi].seats[s] = -1;
                        self.vehicles[vi].at_rest = false;
                        if oi < count && self.bipeds[oi].active {
                            self.bipeds[oi].on_ground = false;
                            self.clamp_biped_above_floor(oi, col);
                        }
                    }
                }
            }
        }

        // 2. Per-seat enter / exit / flip (`use_action` / `reload`) and Warthog seat-switch (`change_weapon`).
        for i in 0..count {
            if (active_mask & (1 << i)) == 0 || !self.bipeds[i].active || self.bipeds[i].health <= 0.0 {
                continue;
            }
            let cv = inputs[i];
            let in_veh = self.biped_vehicle(i);
            if cv.use_action || cv.reload {
                if in_veh.is_some() {
                    self.exit_vehicle_with_col(i, col);
                    consumed_use[i] = true;
                } else if let Some(fvi) = self.near_flippable_warthog(i) {
                    self.start_flip_warthog(i, fvi);
                    consumed_use[i] = true;
                } else if self.enter_nearest_vehicle(i) {
                    consumed_use[i] = true;
                }
            } else if cv.change_weapon && in_veh.is_some() {
                self.cycle_vehicle_seat(i);
            }
        }

        // 3. Step each arena vehicle (0..ARENA_VEHICLES) with its live human driver / gunner controls.
        for vi in 0..ARENA_VEHICLES {
            if !self.vehicles[vi].active {
                if self.vehicles[vi].respawn_ticks > 0 {
                    self.vehicles[vi].respawn_ticks -= 1;
                    if self.vehicles[vi].respawn_ticks == 0 {
                        self.respawn_vehicle_slot(vi);
                    }
                }
                continue;
            }
            if self.vehicles[vi].fire_cooldown > 0 {
                self.vehicles[vi].fire_cooldown -= 1;
            }
            if self.vehicles[vi].boost_cooldown > 0 {
                self.vehicles[vi].boost_cooldown -= 1;
            }

            // Destruction explosion & void-fall respawn (20s = 600 ticks).
            if self.vehicles[vi].kind.is_destructible() && self.vehicles[vi].health <= 0.0 {
                self.detonate_vehicle(vi, MAX_BIPEDS, col);
                continue;
            }
            if self.vehicles[vi].pos[2] < -15.0 {
                for s in 0..3 {
                    let occ = self.vehicles[vi].seats[s];
                    if occ >= 0 && (occ as usize) < MAX_BIPEDS {
                        self.exit_vehicle_with_col(occ as usize, col);
                    }
                }
                self.vehicles[vi].active = false;
                self.vehicles[vi].respawn_ticks = 30 * 20;
                continue;
            }
            self.emit_vehicle_damage_fx(vi);

            // Abandoned away from base respawn (45s = 1350 ticks, classic Halo CE Blood Gulch rule).
            let occupied = self.vehicles[vi].seats.iter().any(|&s| s >= 0);
            if occupied {
                self.vehicles[vi].abandoned_ticks = 0;
            } else {
                let sp = self.vehicles[vi].spawn_pos;
                let vp = self.vehicles[vi].pos;
                let dx = vp[0] - sp[0];
                let dy = vp[1] - sp[1];
                let dz = vp[2] - sp[2];
                if dx * dx + dy * dy + dz * dz > 6.0 * 6.0 || self.vehicles[vi].is_flipped() {
                    self.vehicles[vi].abandoned_ticks =
                        self.vehicles[vi].abandoned_ticks.saturating_add(1);
                    if self.vehicles[vi].abandoned_ticks >= 30 * 45 {
                        self.respawn_vehicle_slot(vi);
                        continue;
                    }
                } else {
                    self.vehicles[vi].abandoned_ticks = 0;
                }
            }

            let kind = self.vehicles[vi].kind;
            // Apply look angles for every seated occupant.
            for s in 0..3 {
                let occ = self.vehicles[vi].seats[s];
                if occ < 0 || (occ as usize) >= count {
                    continue;
                }
                let bi = occ as usize;
                let cv = inputs[bi];
                let pb = &mut self.bipeds[bi];
                let mut dyaw = cv.look_yaw * 0.068;
                if s == 0
                    && kind == VehicleKind::Warthog
                    && cv.look_yaw.abs() < 0.05
                    && cv.move_right.abs() > 0.15
                {
                    dyaw -= cv.move_right * 0.055;
                }
                pb.yaw += dyaw;
                pb.pitch = (pb.pitch + cv.look_pitch * 0.055).clamp(-1.05, 1.05);
            }

            let driver_seat = (self.vehicles[vi].seats[0] >= 0
                && (self.vehicles[vi].seats[0] as usize) < count)
                .then_some(self.vehicles[vi].seats[0] as usize);
            let driver_cv = driver_seat.map_or(ControlValues::default(), |di| inputs[di]);

            match kind {
                VehicleKind::Warthog => {
                    self.step_warthog(vi, driver_seat, driver_cv, col);
                    let gunner = self.vehicles[vi].seats[1];
                    if gunner >= 0 && (gunner as usize) < count {
                        let gi = gunner as usize;
                        let ty = self.bipeds[gi].yaw;
                        let tp = self.bipeds[gi].pitch;
                        self.vehicles[vi].turret_yaw = ty;
                        self.vehicles[vi].turret_pitch = tp;
                        if inputs[gi].fire
                            && self.vehicles[vi].fire_cooldown == 0
                            && self.ensure_vehicle_proj_capacity(proj_slot_cap, 1)
                        {
                            self.fire_warthog_chaingun(vi, gi, ty, tp, col);
                        }
                    }
                }
                VehicleKind::Ghost => {
                    self.step_ghost(vi, driver_seat, driver_cv, proj_slot_cap, col);
                }
                VehicleKind::Banshee => {
                    self.step_banshee(vi, driver_seat, driver_cv, proj_slot_cap, col);
                }
                VehicleKind::Scorpion => {
                    self.step_scorpion(vi, driver_seat, driver_cv, proj_slot_cap, col);
                }
                _ => {}
            }

            // Lock seated occupants to exact 3D seat anchors.
            let seat_world = Self::vehicle_seat_positions(&self.vehicles[vi]);
            let vvel = self.vehicles[vi].vel;
            for s in 0..3 {
                let occ = self.vehicles[vi].seats[s];
                if occ >= 0 && (occ as usize) < count {
                    let b = &mut self.bipeds[occ as usize];
                    b.pos = seat_world[s];
                    b.vel = vvel;
                    b.on_ground = true;
                }
            }
        }
        consumed_use
    }

    /// Pack authoritative vehicles `0..ARENA_VEHICLES` for `Body::ArenaSnapshot`.
    pub fn snapshot_arena_vehicles(&self) -> halo_net::play::vehicles::ArenaVehicles {
        use halo_net::play::vehicles::{
            ArenaVehicle, ArenaVehicles, ARENA_VEHICLES, EMPTY_SEAT, KIND_BANSHEE, KIND_GHOST,
            KIND_SCORPION, KIND_WARTHOG,
        };
        let mut out = ArenaVehicles::default();
        for i in 0..ARENA_VEHICLES {
            let v = &self.vehicles[i];
            if !v.active {
                continue;
            }
            let kind = match v.kind {
                VehicleKind::Warthog => KIND_WARTHOG,
                VehicleKind::Ghost => KIND_GHOST,
                VehicleKind::Banshee => KIND_BANSHEE,
                VehicleKind::Scorpion => KIND_SCORPION,
                _ => continue,
            };
            let seats = v.seats.map(|s| {
                if s >= 0 && (s as usize) < halo_net::play::MAX_PLAYERS {
                    s as u8
                } else {
                    EMPTY_SEAT
                }
            });
            let steer = ((v.steer_angle / WARTHOG_MAX_TURN_RAD) * 3.0).clamp(-3.0, 3.0) as i8;
            let tpitch = if v.kind == VehicleKind::Banshee { v.pitch } else { v.turret_pitch };
            let firing = v.fire_cooldown > 0 || (v.kind == VehicleKind::Scorpion && v.boost_cooldown > 96);
            out.0[i] = Some(ArenaVehicle {
                kind,
                pos: v.pos,
                vel: v.vel,
                yaw: v.yaw,
                up: v.up,
                turret_yaw: v.turret_yaw,
                turret_pitch: tpitch,
                seats,
                health: (v.health * 0.5).clamp(0.0, 255.0) as u8,
                engine_rpm: (v.engine_rpm * 255.0).clamp(0.0, 255.0) as u8,
                firing,
                steer,
                fire_seq: v.fire_seq & 15,
            });
        }
        out
    }

    /// Apply authoritative `ArenaVehicles` snapshot to a dedicated client replica world.
    pub fn restore_arena_vehicles(&mut self, snap: &halo_net::play::vehicles::ArenaVehicles) {
        self.restore_arena_vehicles_with_col(snap, CollisionWorld::EMPTY);
    }

    /// Collision-aware `ArenaVehicles` snapshot restore: pins Ghost hover shadows & antigravity glows
    /// onto real terrain even mid-jump over hills, drives Ghost boost thruster flares/trails from
    /// wire `engine_rpm`, and plays vehicle enter/exit/fire/explosion audio & VFX identically to offline!
    pub fn restore_arena_vehicles_with_col(
        &mut self,
        snap: &halo_net::play::vehicles::ArenaVehicles,
        col: CollisionWorld<'_>,
    ) {
        let _ = self.restore_arena_vehicles_ex(snap, col, None);
    }

    /// Extended `ArenaVehicles` snapshot restore returning per-vehicle `fire_seq` shot deltas.
    /// `suppress_fire_veh`: optional vehicle index whose primary rapid-fire sound is already being
    /// predicted locally at zero latency on the client (avoids double-playing shots!).
    pub fn restore_arena_vehicles_ex(
        &mut self,
        snap: &halo_net::play::vehicles::ArenaVehicles,
        col: CollisionWorld<'_>,
        suppress_fire_veh: Option<usize>,
    ) -> [u8; halo_net::play::vehicles::ARENA_VEHICLES] {
        use halo_net::play::vehicles::{
            ARENA_VEHICLES, EMPTY_SEAT, KIND_BANSHEE, KIND_GHOST, KIND_SCORPION,
        };
        let mut shot_deltas = [0u8; ARENA_VEHICLES];
        for i in 0..ARENA_VEHICLES {
            let prev_active = self.vehicles[i].active;
            let prev_kind = self.vehicles[i].kind;
            let prev_pos = self.vehicles[i].com_world();
            let prev_drv = if prev_active { self.vehicles[i].seats[0] } else { -1 };
            let prev_firing = prev_active && self.vehicles[i].fire_cooldown > 0;
            let prev_fire_seq = if prev_active { self.vehicles[i].fire_seq } else { 0 };
            let prev_boost = if prev_active { self.vehicles[i].boost_cooldown } else { 0 };
            let Some(sv) = snap.0[i] else {
                if prev_active && prev_kind.is_destructible() && prev_pos[2] > -10.0 {
                    // Authoritative vehicle was destroyed on the server -> play full fireball/boom/shake on guest!
                    self.spawn_vehicle_explosion_fx(prev_pos, prev_kind);
                }
                self.vehicles[i] = Vehicle::EMPTY;
                continue;
            };
            let kind = match sv.kind {
                KIND_GHOST => VehicleKind::Ghost,
                KIND_BANSHEE => VehicleKind::Banshee,
                KIND_SCORPION => VehicleKind::Scorpion,
                _ => VehicleKind::Warthog,
            };
            let (sy, cy) = sim_sin_cos(sv.yaw);
            let up = norm3(sv.up, [0.0, 0.0, 1.0]);
            // Orthonormalize forward against reconstructed 3D `up` vector.
            let raw_fwd = [cy, sy, 0.0];
            let dot_fu = dot3(raw_fwd, up);
            let fwd_proj = [
                raw_fwd[0] - up[0] * dot_fu,
                raw_fwd[1] - up[1] * dot_fu,
                raw_fwd[2] - up[2] * dot_fu,
            ];
            let fwd = norm3(fwd_proj, [cy, sy, 0.0]);
            let left = cross3(up, fwd);
            let f_xy = sqrtf_approx(fwd[0] * fwd[0] + fwd[1] * fwd[1]).max(1e-4);

            let v = &mut self.vehicles[i];
            v.active = true;
            v.kind = kind;
            v.team = if matches!(kind, VehicleKind::Ghost | VehicleKind::Banshee) {
                TEAM_COVENANT
            } else {
                TEAM_HUMAN
            };
            v.pos = sv.pos;
            v.vel = sv.vel;
            v.yaw = sv.yaw;
            v.forward = fwd;
            v.up = up;
            v.pitch = if kind == VehicleKind::Banshee { sv.turret_pitch } else { lib_atan2(fwd[2], f_xy) };
            v.roll = lib_atan2(-left[2], up[2]);
            v.turret_yaw = sv.turret_yaw;
            v.turret_pitch = sv.turret_pitch;
            v.seats = sv.seats.map(|s| if s == EMPTY_SEAT { -1 } else { s as i16 });
            v.health = sv.health as f32 * 2.0;
            v.engine_rpm = sv.engine_rpm as f32 / 255.0;
            v.steer_angle = (sv.steer as f32 / 3.0) * WARTHOG_MAX_TURN_RAD;
            v.fire_cooldown = if sv.firing { 2 } else { 0 };
            v.fire_seq = sv.fire_seq & 15;
            let ghost_rpm_norm = (v.speed_wu() / (GHOST_MAX_SPEED_TICK * 30.0)).clamp(0.0, 1.0);
            v.boost_cooldown = if kind == VehicleKind::Ghost {
                0
            } else if prev_active && prev_kind == kind {
                prev_boost.saturating_sub(2)
            } else {
                0
            };
            v.drive_speed = if kind == VehicleKind::Ghost {
                ghost_rpm_norm
            } else {
                v.speed_wu()
            };
            v.on_ground = kind != VehicleKind::Banshee || sv.pos[2] < 1.2;
            v.ground_z = if kind == VehicleKind::Ghost {
                let occupied = v.seats[0] >= 0;
                let fallback_gz = sv.pos[2] - if occupied { 0.56 } else { 0.26 };
                if !col.tris.is_empty() {
                    raycast_world([sv.pos[0], sv.pos[1], sv.pos[2] + 0.35], [0.0, 0.0, -1.0], 4.8, col.without_props())
                        .map_or(fallback_gz, |h| h.point[2])
                } else {
                    fallback_gz
                }
            } else {
                sv.pos[2]
            };
            let new_drv = v.seats[0];
            if prev_active && prev_kind == kind && matches!(kind, VehicleKind::Warthog | VehicleKind::Scorpion) {
                if prev_drv < 0 && new_drv >= 0 {
                    self.audio_queue.push_3d(pack_format::SoundId::WarthogEnter, sv.pos, 0.90);
                } else if prev_drv >= 0 && new_drv < 0 {
                    self.audio_queue.push_3d(pack_format::SoundId::WarthogExit, sv.pos, 0.85);
                }
            }

            let same_veh = prev_active && prev_kind == kind;
            let seq_delta = if same_veh {
                sv.fire_seq.wrapping_sub(prev_fire_seq) & 15
            } else {
                0
            };
            let legacy_edge = sv.firing && !prev_firing && sv.fire_seq == 0 && prev_fire_seq == 0;
            let fired_now = seq_delta > 0 || legacy_edge;
            shot_deltas[i] = if seq_delta > 0 { seq_delta } else if legacy_edge { 1 } else { 0 };
            let vcopy = *v;
            if fired_now && suppress_fire_veh != Some(i) {
                match kind {
                    VehicleKind::Warthog => {
                        let pivot = vcopy.local_to_world([-0.52, 0.0, 0.85]);
                        self.audio_queue.push_3d(pack_format::SoundId::WarthogChaingun, pivot, 0.90);
                        self.spawn_particle(pivot, [0.0, 0.0, 0.15], 0xE040_D0FF, 0.055, 2);
                    }
                    VehicleKind::Scorpion => {
                        if seq_delta > 0 {
                            // Coaxial 7.62mm MG triggered directly from authoritative `fire_seq` (works even if bullet
                            // hits a wall before the next 15 Hz projectile snapshot!). 90mm Cannon stays in `projectiles::restore_arena`.
                            let pivot = vcopy.local_to_world([-0.70, 0.0, 1.21]);
                            self.audio_queue.push_3d(pack_format::SoundId::WarthogChaingun, pivot, 0.88);
                            self.spawn_particle(pivot, [0.0, 0.0, 0.12], 0xE040_D0FF, 0.06, 2);
                        }
                    }
                    VehicleKind::Ghost => {
                        self.audio_queue.push_3d(pack_format::SoundId::PlasmaRifleFire, sv.pos, 0.90);
                        for side in [-0.36f32, 0.36f32] {
                            let m = vcopy.local_to_world([0.78, -side, 0.18]);
                            self.spawn_particle(m, [0.0, 0.0, 0.12], 0xFFFF_E850, 0.06, 2);
                        }
                    }
                    VehicleKind::Banshee => {
                        self.audio_queue.push_3d(pack_format::SoundId::PlasmaRifleFire, sv.pos, 0.92);
                        for side in [-0.52f32, 0.52f32] {
                            let m = vcopy.local_to_world([1.05, -side, 0.45]);
                            self.spawn_particle(m, [0.0, 0.0, 0.10], 0xFFFF_E040, 0.07, 2);
                        }
                    }
                    _ => {
                        self.audio_queue.push_3d(pack_format::SoundId::PlasmaRifleFire, sv.pos, 0.85);
                    }
                }
            }
            self.emit_vehicle_damage_fx(i);
        }
        // Keep seated bipeds aligned to their vehicle seat anchors on the replica too.
        for i in 0..ARENA_VEHICLES {
            if !self.vehicles[i].active {
                continue;
            }
            let seat_world = Self::vehicle_seat_positions(&self.vehicles[i]);
            let vvel = self.vehicles[i].vel;
            for s in 0..3 {
                let occ = self.vehicles[i].seats[s];
                if occ >= 0 && (occ as usize) < halo_net::play::MAX_PLAYERS {
                    let b = &mut self.bipeds[occ as usize];
                    if b.active && b.health > 0.0 {
                        b.pos = seat_world[s];
                        b.vel = vvel;
                        b.on_ground = true;
                    }
                }
            }
        }
        shot_deltas
    }

    /// OpenCE 15-mass-point rigid-body Warthog simulation (`physics.c` + `vehicles.c` + retail `warthog.phys`):
    /// - True 3D `(forward, up, ang_vel)` rigid body with retail mass (5000), COM, and inverse inertia `M[1]`
    /// - 4-wheel counter-steering (`±steer/2`, ±30° @ 180°/s), handbrake powerslide, authentic Halo CE gravity
    ///   (`3.2087 wu/s^2`) & underdamped spring-damper suspension bounce (`ground_depth=0.15, damp=0.052`)
    /// - Natural body roll, hill airtime, barrel rolls, upside-down turret resting, auto-eject & flip-upright torque
    /// - Swept anti-tunneling + hard bump-stops guaranteeing zero wall/floor clipping, plus `at_rest` sleep (0 CPU)
    fn step_warthog(
        &mut self,
        vi: usize,
        human_driver: Option<usize>,
        cv: ControlValues,
        col: CollisionWorld<'_>,
    ) {
        let player_driving = human_driver.is_some();
        let mut v = self.vehicles[vi];
        v.skid_sound_cd = v.skid_sound_cd.saturating_sub(1);
        v.impact_sound_cd = v.impact_sound_cd.saturating_sub(1);

        // Guard uninitialized basis (e.g. direct struct init in tests)
        if dot3(v.forward, v.forward) < 0.5 || dot3(v.up, v.up) < 0.5 {
            let (sy0, cy0) = sim_sin_cos(v.yaw);
            v.forward = [cy0, sy0, 0.0];
            v.up = [0.0, 0.0, 1.0];
        }

        let ai_drv = if !player_driving && v.seats[0] >= 0 && (v.seats[0] as usize) < MAX_BIPEDS {
            Some(v.seats[0] as usize)
        } else {
            None
        };
        let is_driven = player_driving || ai_drv.is_some();

        // Wake sleeping Warthog immediately if driven, upending, or moving
        if is_driven || v.upending_ticks > 0 || v.drive_speed.abs() > 0.002 {
            v.at_rest = false;
        }
        if v.at_rest {
            v.vel = [0.0; 3];
            v.ang_vel = [0.0; 3];
            v.drive_speed = 0.0;
            v.engine_rpm = (v.engine_rpm - 0.06).max(0.0);
            v.on_ground = true;
            self.vehicles[vi] = v;
            return;
        }

        let was_on_ground = v.on_ground;
        let prev_vz = v.vel[2];
        let pre_spd = sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);

        let mut throttle = 0.0f32;
        let mut handbrake = false;
        let mut want_yaw = v.yaw;
        let mut ai_wants_exit = false;

        if let Some(di) = human_driver {
            // Saturate PSP analog stick smoothly (worn PSP nubs often cap at ~0.78) so Warthog always hits 100% throttle!
            let raw_t = cv.move_forward;
            throttle = if raw_t.abs() > 0.12 {
                (raw_t / 0.78).clamp(-1.0, 1.0)
            } else {
                0.0
            };
            handbrake = cv.jump;
            want_yaw = self.bipeds[di].yaw;
        } else if let Some(di) = ai_drv {
            // Autonomous MP AI Warthog driver: orbits/rushes enemies, dodges rocks/walls via 3 feelers, reverses if stuck!
            let dteam = self.bipeds[di].team;
            let has_gunner = v.seats[1] >= 0;
            let (sy, cy) = sim_sin_cos(v.yaw);
            let mut best_e: Option<([f32; 3], f32)> = None;
            for ti in 0..MAX_BIPEDS {
                let tb = &self.bipeds[ti];
                if !tb.active || tb.health <= 0.0 || tb.team == dteam { continue; }
                let dx = tb.pos[0] - v.pos[0];
                let dy = tb.pos[1] - v.pos[1];
                let d2 = dx * dx + dy * dy;
                if best_e.map_or(true, |(_, bd)| d2 < bd) {
                    best_e = Some((tb.pos, d2));
                }
            }
            let goal = if let Some((epos, d2)) = best_e {
                let d = sqrtf_approx(d2).max(0.1);
                if has_gunner && d < 16.0 {
                    let nx = (epos[0] - v.pos[0]) / d;
                    let ny = (epos[1] - v.pos[1]) / d;
                    let side = if (di & 1) == 0 { 1.0f32 } else { -1.0f32 };
                    [epos[0] - nx * 11.0 - ny * side * 9.0, epos[1] - ny * 11.0 + nx * side * 9.0, epos[2]]
                } else {
                    epos
                }
            } else {
                [68.0, -122.0, 0.5]
            };
            let goal = if self.script_vm.mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
                [goal[0].clamp(36.0, 106.0), goal[1].clamp(-164.0, -74.0), goal[2]]
            } else if self.script_vm.mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID {
                [goal[0].clamp(-46.0, 46.0), goal[1].clamp(-34.0, 56.0), goal[2]]
            } else {
                goal
            };
            want_yaw = lib_atan2(goal[1] - v.pos[1], goal[0] - v.pos[0]);
            if self.script_vm.mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID
                && (v.pos[0] < 36.0 || v.pos[0] > 106.0 || v.pos[1] < -164.0 || v.pos[1] > -74.0)
            {
                want_yaw = lib_atan2(-120.0 - v.pos[1], 68.0 - v.pos[0]);
            } else if self.script_vm.mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID
                && (v.pos[0] < -46.0 || v.pos[0] > 46.0 || v.pos[1] < -34.0 || v.pos[1] > 56.0)
            {
                want_yaw = lib_atan2(12.0 - v.pos[1], 0.0 - v.pos[0]);
            }
            if !col.tris.is_empty() {
                let orig = [v.pos[0], v.pos[1], v.pos[2] + 0.55];
                let hit_c = raycast_world(orig, [cy, sy, 0.0], 5.2, col);
                let ahead_probe = [v.pos[0] + cy * 4.2, v.pos[1] + sy * 4.2, v.pos[2] + 1.2];
                let no_floor_ahead = raycast_world(ahead_probe, [0.0, 0.0, -1.0], 5.0, col.without_props()).is_none();
                if hit_c.is_some() || no_floor_ahead {
                    let (sl, cl) = sim_sin_cos(v.yaw + 0.58);
                    let (sr, cr) = sim_sin_cos(v.yaw - 0.58);
                    let dl = raycast_world(orig, [cl, sl, 0.0], 7.0, col).map_or(7.0, |h| h.t);
                    let dr = raycast_world(orig, [cr, sr, 0.0], 7.0, col).map_or(7.0, |h| h.t);
                    want_yaw = wrap_angle(v.yaw + if dl >= dr { 0.85 } else { -0.85 });
                }
            }
            if v.ai_reverse_ticks > 0 {
                v.ai_reverse_ticks -= 1;
                throttle = -0.85;
                want_yaw = wrap_angle(v.yaw + if (di & 1) == 0 { 0.7 } else { -0.7 });
            } else {
                let diff = wrap_angle(want_yaw - v.yaw);
                throttle = if diff.abs() > 1.35 { 0.55 } else { 0.92 };
            }
            v.ai_drive_ticks = v.ai_drive_ticks.saturating_add(1);
            if pre_spd < 0.75 {
                v.ai_stuck_ticks = v.ai_stuck_ticks.saturating_add(1);
                if v.ai_stuck_ticks == 22 {
                    v.ai_reverse_ticks = 18;
                }
                if v.ai_stuck_ticks > 48 {
                    ai_wants_exit = true;
                }
            } else {
                v.ai_stuck_ticks = v.ai_stuck_ticks.saturating_sub(2);
            }
            let arrived_solo = !has_gunner
                && v.ai_drive_ticks >= 75
                && best_e.is_some_and(|(_, d2)| d2 < 8.5 * 8.5);
            if v.ai_drive_ticks >= 270
                || self.bipeds[di].shield <= 15.0
                || arrived_solo
                || v.health < 110.0
            {
                ai_wants_exit = true;
            }
        }

        // 1. OpenCE `vehicles.c:2504-2566`: Upending torque when player flips an upside-down Warthog back upright!
        if v.upending_ticks > 0 {
            if v.upending_ticks <= 30 && v.up[2] <= 0.90 {
                let roll_mag = (-2.0 * v.up[2]).clamp(0.20, 0.75);
                let torque_sign = if v.upending_dir >= 0 { 0.30 } else { -0.30 };
                let cross_fu = cross3(v.forward, v.up);
                let axis_raw = [
                    v.forward[0] - v.forward[2] * cross_fu[0],
                    v.forward[1] - v.forward[2] * cross_fu[1],
                    v.forward[2] - v.forward[2] * cross_fu[2],
                ];
                let axis = norm3(axis_raw, v.forward);
                let omega = torque_sign * roll_mag;
                v.ang_vel = [axis[0] * omega, axis[1] * omega, axis[2] * omega];
                v.upending_ticks += 1;
            } else {
                v.upending_ticks = 0;
                v.upending_dir = 0;
            }
        }

        // 2. OpenCE `vehicles.c:2570-2605` + `physics_variables.c`: Seek `drive_speed` (wu/tick) & 4-wheel `steer_angle` (rad)
        let flipped_now = v.is_flipped();
        let (max_fwd, max_rev, spd_acc, spd_dec) = if player_driving {
            // Player Warthog: weighty ~6.2-6.5 wu/s flat ground (~43 mph, ~7.2 downhill), steady heavy V8 acceleration!
            (0.228f32, 0.100f32, 0.0082f32, 0.0125f32)
        } else if ai_drv.is_some() {
            // AI MP driver: moderate dodgeable speed (~4.6 wu/s) preserving Blood Gulch infantry balance
            (0.165f32, 0.085f32, 0.0060f32, 0.0110f32)
        } else {
            (0.0f32, 0.0f32, 0.0055f32, 0.0085f32)
        };
        let target_drive = if !is_driven || handbrake || flipped_now {
            0.0
        } else if throttle >= 0.0 {
            throttle * max_fwd
        } else {
            throttle * max_rev
        };
        if v.drive_speed < target_drive {
            let step = if v.drive_speed < 0.0 { spd_dec } else { spd_acc };
            v.drive_speed = (v.drive_speed + step).min(target_drive);
        } else if v.drive_speed > target_drive {
            let step = if v.drive_speed > 0.0 { spd_dec } else { spd_acc };
            v.drive_speed = (v.drive_speed - step).max(target_drive);
        }

        let fwd = v.forward;
        let up = v.up;
        let left = cross3(up, fwd);

        if is_driven && !flipped_now {
            let (ws, wc) = sim_sin_cos(want_yaw);
            let desired_facing = [wc, ws, 0.0];
            let steer_cross = dot3(left, desired_facing);
            let steer_dot = dot3(fwd, desired_facing);
            let mut steer_ang = lib_atan2(steer_cross, steer_dot);
            if v.drive_speed < -0.005 {
                steer_ang = -steer_ang;
            }
            if steer_ang.abs() < 0.035 {
                steer_ang *= 0.35;
            }
            // Speed-sensitive steering: nimble low-speed turns, steady high-speed control (no violent spin-outs)
            let spd_frac = (pre_spd / 6.5).clamp(0.0, 1.0);
            let eff_max_turn = WARTHOG_MAX_TURN_RAD - 0.08 * spd_frac;
            let desired_turn = steer_ang.clamp(-eff_max_turn, eff_max_turn);
            let td = desired_turn - v.steer_angle;
            v.steer_angle += td.clamp(-WARTHOG_TURN_RATE_TICK, WARTHOG_TURN_RATE_TICK);
        } else {
            v.steer_angle *= 0.85;
        }

        // 3. OpenCE `physics_compute_new` (`physics.c:776-1058`): 15-mass-point forces & torques around COM!
        let com_world = basis_transform(v.pos, fwd, left, up, WARTHOG_COM);
        let mut lin_vel = [v.vel[0] * DT, v.vel[1] * DT, v.vel[2] * DT]; // wu/tick
        let mut ang_vel = v.ang_vel; // rad/tick

        let half_steer = v.steer_angle * 0.5;
        let (s_half, c_half) = sim_sin_cos(half_steer);
        let tire_fwd_front = [
            fwd[0] * c_half + left[0] * s_half,
            fwd[1] * c_half + left[1] * s_half,
            fwd[2] * c_half + left[2] * s_half,
        ];
        let tire_fwd_rear = [
            fwd[0] * c_half - left[0] * s_half,
            fwd[1] * c_half - left[1] * s_half,
            fwd[2] * c_half - left[2] * s_half,
        ];

        let mut total_force = [0.0f32, 0.0, -WARTHOG_MASS * HALO_GRAVITY_TICK];
        let mut total_torque = [0.0f32; 3];
        let mut old_mp_pos = [[0.0f32; 3]; 15];
        let mut on_ground_pts: u8 = 0;
        let mut tires_on_ground: u8 = 0;
        let mut at_rest_pts: u8 = 0;
        let mut cur_susp_comp = [0.0f32; 4];
        let mut hull_hit_pos: Option<[f32; 3]> = None;
        let mut hull_hit_speed = 0.0f32;

        // Gentle parking brake on empty stationary Warthogs so parked hogs on Blood Gulch hills stay put!
        let parked_brake = !is_driven && v.upending_ticks == 0 && dot3(lin_vel, lin_vel) < 0.00025;

        for idx in 0..15 {
            let mp = &WARTHOG_MASS_POINTS[idx];
            let mp_pos = basis_transform(v.pos, fwd, left, up, mp.pos);
            old_mp_pos[idx] = mp_pos;
            let r = [mp_pos[0] - com_world[0], mp_pos[1] - com_world[1], mp_pos[2] - com_world[2]];
            let wxr = cross3(ang_vel, r);
            let mp_vel = [lin_vel[0] + wxr[0], lin_vel[1] + wxr[1], lin_vel[2] + wxr[2]];
            if dot3(mp_vel, mp_vel) < 0.00012 {
                at_rest_pts += 1;
            }

            let mp_fwd = match mp.kind {
                0 => tire_fwd_front,
                1 => tire_fwd_rear,
                _ => fwd,
            };

            let contact = if !col.tris.is_empty() {
                sphere_contact_world(mp_pos, mp.radius, col)
            } else if mp_pos[2] < mp.radius {
                Some(([0.0, 0.0, 1.0], mp.radius - mp_pos[2]))
            } else {
                None
            };

            let mut mp_force = [0.0f32; 3];

            if let Some((n, depth)) = contact {
                on_ground_pts += 1;
                if mp.kind < 2 {
                    tires_on_ground += 1;
                    cur_susp_comp[idx] = (depth / WARTHOG_GROUND_DEPTH).clamp(0.0, 1.4);
                }
                let n_vel = dot3(mp_vel, n);

                // Detect metallic hull/bumper/rollcage smash for sparks + heavy crash sound!
                if mp.metallic && n_vel < -0.055 && (-n_vel) > hull_hit_speed {
                    hull_hit_speed = -n_vel;
                    hull_hit_pos = Some(mp_pos);
                }

                // Damped off-road spring-damper normal force (heavy suspension bounce without sky-launching!).
                // Cap per-point upward impulse so high-speed dune crests & rock grazes absorb cleanly.
                let spring_mass = if mp.kind < 2 { WARTHOG_MASS * 0.72 } else { WARTHOG_MASS * 0.40 };
                let n_force_mag = (spring_mass
                    * ((HALO_GRAVITY_TICK / WARTHOG_GROUND_DEPTH) * depth - n_vel * WARTHOG_GROUND_DAMP))
                    .clamp(0.0, WARTHOG_MASS * 0.055);
                mp_force[0] += n[0] * n_force_mag;
                mp_force[1] += n[1] * n_force_mag;
                mp_force[2] += n[2] * n_force_mag;

                // Tangential velocity relative to ground plane
                let v_rel = [
                    mp_vel[0] - n[0] * n_vel,
                    mp_vel[1] - n[1] * n_vel,
                    mp_vel[2] - n[2] * n_vel,
                ];
                let fric_mult = if parked_brake { 2.0 } else { 1.0 };
                let ground_scale = -mp.mass * WARTHOG_GROUND_FRICTION * fric_mult;
                let mut gf = [v_rel[0] * ground_scale, v_rel[1] * ground_scale, v_rel[2] * ground_scale];

                // Powered 4-wheel tire drive force (`physics.c:881-899`)
                if mp.kind < 2 && v.drive_speed.abs() > 1e-5 {
                    let frac = ((n[2] - WARTHOG_GROUND_K0) / (WARTHOG_GROUND_K1 - WARTHOG_GROUND_K0)).clamp(0.0, 1.0);
                    let align = dot3(up, n).clamp(0.0, 1.0);
                    let weight = align * align * frac * frac * ground_scale;
                    let v_pow = [
                        mp_fwd[0] * (-v.drive_speed),
                        mp_fwd[1] * (-v.drive_speed),
                        mp_fwd[2] * (-v.drive_speed),
                    ];
                    let pd = dot3(v_pow, n);
                    let v_pow_proj = [v_pow[0] - n[0] * pd, v_pow[1] - n[1] * pd, v_pow[2] - n[2] * pd];
                    gf[0] += v_pow_proj[0] * weight;
                    gf[1] += v_pow_proj[1] * weight;
                    gf[2] += v_pow_proj[2] * weight;
                }

                // Anisotropic tire friction evaluation (`physics.c:720-774`) + handbrake rear drift cut!
                if mp.kind < 2 {
                    let fpar = mp.fpar;
                    let fperp = if handbrake && is_driven {
                        if mp.kind == 1 { 0.18 } else { 0.58 }
                    } else {
                        mp.fperp
                    };
                    let par_mag = dot3(gf, mp_fwd);
                    let f_par = [mp_fwd[0] * par_mag, mp_fwd[1] * par_mag, mp_fwd[2] * par_mag];
                    let f_perp = [gf[0] - f_par[0], gf[1] - f_par[1], gf[2] - f_par[2]];
                    mp_force[0] += f_par[0] * fpar + f_perp[0] * fperp;
                    mp_force[1] += f_par[1] * fpar + f_perp[1] * fperp;
                    mp_force[2] += f_par[2] * fpar + f_perp[2] * fperp;
                } else {
                    mp_force[0] += gf[0];
                    mp_force[1] += gf[1];
                    mp_force[2] += gf[2];
                }
            }

            // Air drag (`physics.c:958-979`)
            let air_scale = -mp.mass * WARTHOG_AIR_FRICTION;
            mp_force[0] += mp_vel[0] * air_scale;
            mp_force[1] += mp_vel[1] * air_scale;
            mp_force[2] += mp_vel[2] * air_scale;

            let torque = cross3(r, mp_force);
            total_force[0] += mp_force[0];
            total_force[1] += mp_force[1];
            total_force[2] += mp_force[2];
            total_torque[0] += torque[0];
            total_torque[1] += torque[1];
            total_torque[2] += torque[2];
        }

        // 4. OpenCE `physics_update_new` (`physics.c:1476-1574`): integrate linear & angular velocity!
        let inv_mass = 1.0 / WARTHOG_MASS;
        lin_vel[0] += total_force[0] * inv_mass;
        lin_vel[1] += total_force[1] * inv_mass;
        lin_vel[2] += total_force[2] * inv_mass;

        let ang_accel = warthog_inv_inertia_mul(fwd, left, up, total_torque);
        ang_vel[0] += ang_accel[0];
        ang_vel[1] += ang_accel[1];
        ang_vel[2] += ang_accel[2];

        // Grounded chassis shock-absorber & anti-roll bar damping: settles off-road bounce smoothly
        // and prevents accidental barrel-rolling during normal turns (explosions/cliffs still flip!).
        if tires_on_ground >= 2 && !flipped_now && v.upending_ticks == 0 {
            let w_roll = dot3(ang_vel, fwd) * 0.88;
            let w_pitch = dot3(ang_vel, left) * 0.84;
            // Smart directional yaw stabilization: keeps intentional corners & `[X]` handbrake
            // powerslides snappy while immediately damping involuntary fishtailing & straight-line wander!
            let raw_yaw = dot3(ang_vel, up);
            let counter_spin = is_driven && v.steer_angle.abs() > 0.08 && (raw_yaw * v.steer_angle) < 0.0;
            let going_straight = !is_driven || v.steer_angle.abs() < 0.14;
            let yaw_damp = if handbrake && is_driven {
                1.0
            } else if counter_spin || going_straight {
                0.84
            } else {
                1.0
            };
            let w_yaw = raw_yaw * yaw_damp;
            // Gentle straight-line side-slip settle when exiting a drift (never fights `[X]` powerslides!)
            if is_driven && !handbrake && v.steer_angle.abs() < 0.14 {
                let lat_v = dot3(lin_vel, left);
                let bleed = lat_v * 0.10;
                lin_vel[0] -= left[0] * bleed;
                lin_vel[1] -= left[1] * bleed;
                lin_vel[2] -= left[2] * bleed;
            }
            ang_vel = [
                fwd[0] * w_roll + left[0] * w_pitch + up[0] * w_yaw,
                fwd[1] * w_roll + left[1] * w_pitch + up[1] * w_yaw,
                fwd[2] * w_roll + left[2] * w_pitch + up[2] * w_yaw,
            ];
            if up[2] > 0.55 {
                let upright_axis = cross3(up, [0.0, 0.0, 1.0]);
                let stab_roll = dot3(upright_axis, fwd) * 0.004;
                ang_vel[0] += fwd[0] * stab_roll;
                ang_vel[1] += fwd[1] * stab_roll;
                ang_vel[2] += fwd[2] * stab_roll;
            }
        } else if tires_on_ground == 0 {
            // Mild aerodynamic tumble damping in mid-air so jumps feel heavy, never hyper-spinny
            ang_vel = [ang_vel[0] * 0.965, ang_vel[1] * 0.965, ang_vel[2] * 0.985];
        }

        // Safety velocity clamps (keeps wild multi-rocket blasts & sharp corners 100% stable, never NaN/explosive)
        let lv2 = dot3(lin_vel, lin_vel);
        if lv2 > 0.50 * 0.50 {
            let s = 0.50 / sqrtf_approx(lv2);
            lin_vel = [lin_vel[0] * s, lin_vel[1] * s, lin_vel[2] * s];
        }
        let av2 = dot3(ang_vel, ang_vel);
        if av2 > 0.24 * 0.24 {
            let s = 0.24 / sqrtf_approx(av2);
            ang_vel = [ang_vel[0] * s, ang_vel[1] * s, ang_vel[2] * s];
        }

        let mut com_new = [com_world[0] + lin_vel[0], com_world[1] + lin_vel[1], com_world[2] + lin_vel[2]];
        let (mut new_fwd, mut new_up) = rotate_basis_by_ang_vel(fwd, up, ang_vel);
        let mut new_left = cross3(new_up, new_fwd);
        let mut new_pos = {
            let com_off = basis_rotate(new_fwd, new_left, new_up, WARTHOG_COM);
            [com_new[0] - com_off[0], com_new[1] - com_off[1], com_new[2] - com_off[2]]
        };

        // 5. OpenCE `physics.c:1581-1676` swept anti-tunneling pass across all 15 mass points!
        let mut wall_impact = false;
        let mut wall_impact_pos = [0.0f32; 3];
        if !col.tris.is_empty() {
            for _pass in 0..3 {
                let mut found = false;
                let mut best_t = 1.0f32;
                let mut worst_n = [0.0f32, 0.0, 1.0];
                let mut worst_delta = [0.0f32; 3];
                let mut worst_pt = [0.0f32; 3];

                for idx in 0..15 {
                    let swept = basis_transform(new_pos, new_fwd, new_left, new_up, WARTHOG_MASS_POINTS[idx].pos);
                    let delta = [
                        swept[0] - old_mp_pos[idx][0],
                        swept[1] - old_mp_pos[idx][1],
                        swept[2] - old_mp_pos[idx][2],
                    ];
                    let d2 = dot3(delta, delta);
                    if d2 < 1e-8 {
                        continue;
                    }
                    let dlen = sqrtf_approx(d2);
                    let inv_d = 1.0 / dlen;
                    let dir = [delta[0] * inv_d, delta[1] * inv_d, delta[2] * inv_d];
                    if let Some(hit) = raycast_world(old_mp_pos[idx], dir, dlen, col) {
                        let frac = (hit.t * inv_d).clamp(0.0, 1.0);
                        if !found || frac < best_t {
                            found = true;
                            best_t = frac;
                            worst_n = hit.normal;
                            worst_delta = delta;
                            worst_pt = hit.point;
                        }
                    }
                }
                if !found {
                    break;
                }
                let nd = dot3(worst_delta, worst_n).abs();
                let eps = if nd > 1e-4 { (0.008 / nd).min(0.25) } else { 0.03 };
                let t = (best_t - eps).max(0.0);
                let vn = dot3(lin_vel, worst_n);
                if vn < 0.0 {
                    // Chunky heavy metallic wall/rock bounce (restitution ~0.18 on steep walls)
                    let bounce = if worst_n[2].abs() < 0.65 && vn < -0.045 { 0.18 } else { 0.0 };
                    let remove = (1.0 - t + bounce) * vn;
                    lin_vel[0] -= worst_n[0] * remove;
                    lin_vel[1] -= worst_n[1] * remove;
                    lin_vel[2] -= worst_n[2] * remove;
                    if vn < -0.055 && worst_n[2].abs() < 0.65 {
                        wall_impact = true;
                        wall_impact_pos = worst_pt;
                        // Subtle grazing crash spin torque around COM
                        let r_hit = [worst_pt[0] - com_world[0], worst_pt[1] - com_world[1], worst_pt[2] - com_world[2]];
                        let imp = [worst_n[0] * (-vn * 1400.0), worst_n[1] * (-vn * 1400.0), worst_n[2] * (-vn * 1400.0)];
                        let dw = warthog_inv_inertia_mul(fwd, left, up, cross3(r_hit, imp));
                        ang_vel[0] = (ang_vel[0] * t + dw[0]).clamp(-0.28, 0.28);
                        ang_vel[1] = (ang_vel[1] * t + dw[1]).clamp(-0.28, 0.28);
                        ang_vel[2] = (ang_vel[2] * t + dw[2]).clamp(-0.28, 0.28);
                    } else {
                        ang_vel = [ang_vel[0] * t, ang_vel[1] * t, ang_vel[2] * t];
                    }
                } else {
                    ang_vel = [ang_vel[0] * t, ang_vel[1] * t, ang_vel[2] * t];
                }
                com_new = [com_world[0] + lin_vel[0], com_world[1] + lin_vel[1], com_world[2] + lin_vel[2]];
                let (rf, ru) = rotate_basis_by_ang_vel(fwd, up, ang_vel);
                new_fwd = rf;
                new_up = ru;
                new_left = cross3(new_up, new_fwd);
                let com_off = basis_rotate(new_fwd, new_left, new_up, WARTHOG_COM);
                new_pos = [com_new[0] - com_off[0], com_new[1] - com_off[1], com_new[2] - com_off[2]];
            }
        }

        // 6. Hard bump-stop depenetration backstop: preserves full spring stroke (<= 0.145 wu on tires)
        //    while guaranteeing zero floor/wall/boulder clipping even on huge drops or high-speed slams!
        for _bp in 0..2 {
            let mut max_excess = 0.0f32;
            let mut push_n = [0.0f32; 3];
            let mut hit_metallic = false;
            let mut hit_pt = [0.0f32; 3];
            for idx in 0..15 {
                let mp = &WARTHOG_MASS_POINTS[idx];
                let mp_p = basis_transform(new_pos, new_fwd, new_left, new_up, mp.pos);
                let contact = if !col.tris.is_empty() {
                    sphere_contact_world(mp_p, mp.radius, col)
                } else if mp_p[2] < mp.radius {
                    Some(([0.0, 0.0, 1.0], mp.radius - mp_p[2]))
                } else {
                    None
                };
                if let Some((n, depth)) = contact {
                    let soft_limit = if mp.kind < 2 { 0.210 } else { 0.095 };
                    let excess = depth - soft_limit;
                    if excess > max_excess {
                        max_excess = excess;
                        push_n = n;
                        hit_metallic = mp.metallic;
                        hit_pt = mp_p;
                    }
                }
            }
            if max_excess <= 1e-4 {
                break;
            }
            com_new[0] += push_n[0] * max_excess;
            com_new[1] += push_n[1] * max_excess;
            com_new[2] += push_n[2] * max_excess;
            new_pos[0] += push_n[0] * max_excess;
            new_pos[1] += push_n[1] * max_excess;
            new_pos[2] += push_n[2] * max_excess;
            let vn = dot3(lin_vel, push_n);
            if vn < 0.0 {
                // Zero artificial trampoline bounce on walkable terrain slopes (suspension spring handles ground bounce!);
                // keep chunky 0.18 metallic restitution on steep walls/rocks!
                let bounce = if push_n[2] > 0.65 { 0.0 } else { 0.18 };
                let rem = (1.0 + bounce) * vn;
                lin_vel[0] -= push_n[0] * rem;
                lin_vel[1] -= push_n[1] * rem;
                lin_vel[2] -= push_n[2] * rem;
                if hit_metallic && vn < -0.055 {
                    wall_impact = true;
                    wall_impact_pos = hit_pt;
                }
            }
        }

        // Write back updated state & sync Euler (yaw/pitch/roll) for HUD, AI, camera, and legacy callers
        v.pos = new_pos;
        v.vel = [lin_vel[0] * 30.0, lin_vel[1] * 30.0, lin_vel[2] * 30.0];
        v.forward = new_fwd;
        v.up = new_up;
        v.ang_vel = ang_vel;
        v.on_ground = on_ground_pts > 0;

        let f_xy = sqrtf_approx(new_fwd[0] * new_fwd[0] + new_fwd[1] * new_fwd[1]);
        if f_xy > 1e-4 {
            v.yaw = lib_atan2(new_fwd[1], new_fwd[0]);
        }
        v.pitch = lib_atan2(new_fwd[2], f_xy.max(1e-4));
        v.roll = lib_atan2(-new_left[2], new_up[2]);

        // 7. Auto-sleep empty stationary Warthogs (0 CPU cost for parked hogs!)
        if !is_driven
            && v.upending_ticks == 0
            && on_ground_pts >= 3
            && at_rest_pts >= 12
            && dot3(lin_vel, lin_vel) < 0.000012
            && dot3(ang_vel, ang_vel) < 0.000012
            && v.drive_speed.abs() < 0.002
        {
            v.at_rest = true;
            v.vel = [0.0; 3];
            v.ang_vel = [0.0; 3];
            v.drive_speed = 0.0;
        }

        // 8. Authentic 3-gear Halo CE Warthog RPM curve
        let post_spd = sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
        if is_driven {
            let norm_spd = (post_spd / 6.3).clamp(0.0, 1.0);
            let gear_rpm = if norm_spd < 0.34 {
                0.24 + (norm_spd / 0.34) * 0.56
            } else if norm_spd < 0.68 {
                0.42 + ((norm_spd - 0.34) / 0.34) * 0.46
            } else {
                0.56 + ((norm_spd - 0.68) / 0.32) * 0.44
            };
            let air_rev = if tires_on_ground == 0 && throttle.abs() > 0.2 { 0.18 } else { 0.0 };
            let target_rpm = (0.18 + (gear_rpm - 0.18) * (0.45 + 0.55 * throttle.abs()) + air_rev).clamp(0.18, 1.0);
            v.engine_rpm += (target_rpm - v.engine_rpm) * 0.18;
        } else {
            v.engine_rpm = (v.engine_rpm - 0.06).max(0.0);
        }

        let player_riding = v.seats[0] == self.player_index as i16
            || v.seats[1] == self.player_index as i16
            || v.seats[2] == self.player_index as i16;

        // 9. Car Effect 1: OpenCE `vehicles.c:1729` suspension clunk (> 0.30 shift or hard jump landing) + tire dust!
        let mut max_comp_shift = 0.0f32;
        for k in 0..4 {
            let sh = cur_susp_comp[k] - v.prev_susp_comp[k];
            if sh > max_comp_shift {
                max_comp_shift = sh;
            }
        }
        v.prev_susp_comp = cur_susp_comp;
        if ((max_comp_shift > 0.30) || (!was_on_ground && tires_on_ground > 0 && prev_vz < -1.2))
            && v.impact_sound_cd == 0
        {
            v.impact_sound_cd = 10;
            let vol = (max_comp_shift * 0.65 + (-prev_vz).max(0.0) * 0.18).clamp(0.42, 0.96);
            self.audio_queue.push_3d(pack_format::SoundId::WarthogSuspension, v.pos, vol);
            if player_riding {
                self.hs_vm.add_explosion_shake((max_comp_shift * 0.18 + (-prev_vz).max(0.0) * 0.04).clamp(0.08, 0.28));
            }
            for k in [2usize, 3usize] {
                let dp = basis_transform(v.pos, new_fwd, new_left, new_up, WARTHOG_MASS_POINTS[k].pos);
                self.spawn_particle(
                    [dp[0], dp[1], dp[2] - 0.18],
                    [-v.vel[0] * 0.15, -v.vel[1] * 0.15, 0.95],
                    0xB878_B0CC,
                    0.14,
                    14,
                );
            }
        }

        // 10. Car Effect 2: Wall / rock / rollover metallic crash sound + sparks + camera shake!
        if (wall_impact || hull_hit_pos.is_some() || (pre_spd > 2.8 && (pre_spd - post_spd) > 1.95))
            && v.impact_sound_cd == 0
        {
            v.impact_sound_cd = 12;
            let impact_mag = (pre_spd - post_spd).max(hull_hit_speed * 30.0);
            let ivol = (impact_mag * 0.22 + 0.35).clamp(0.48, 0.98);
            let spark_pt = if wall_impact {
                wall_impact_pos
            } else {
                hull_hit_pos.unwrap_or_else(|| basis_transform(v.pos, new_fwd, new_left, new_up, [0.85, 0.0, 0.35]))
            };
            self.audio_queue.push_3d(pack_format::SoundId::WarthogImpact, spark_pt, ivol);
            if player_riding {
                self.hs_vm.add_explosion_shake((impact_mag * 0.06).clamp(0.14, 0.34));
            }
            for k in 0..4 {
                let sgn = (k as f32) - 1.5;
                self.spawn_particle(
                    spark_pt,
                    [-new_fwd[0] * 1.4 + new_left[0] * sgn * 1.1, -new_fwd[1] * 1.4 + new_left[1] * sgn * 1.1, 1.5],
                    0xF040_B8FF,
                    0.065,
                    9,
                );
            }
        }

        // 11. Car Effect 3: Powerslide tire skid sound + rear-tire gravel rooster tails!
        let lat_vel = dot3(v.vel, new_left);
        let drifting = is_driven && tires_on_ground >= 2 && (lat_vel.abs() > 1.65 || (handbrake && post_spd > 2.2));
        if drifting {
            if v.skid_sound_cd == 0 {
                v.skid_sound_cd = 16;
                let svol = (lat_vel.abs() * 0.20 + 0.35).clamp(0.45, 0.88);
                self.audio_queue.push_3d(pack_format::SoundId::WarthogSkid, v.pos, svol);
            }
            if (self.tick_count & 1) == 0 {
                for k in [2usize, 3usize] {
                    let wp = basis_transform(v.pos, new_fwd, new_left, new_up, WARTHOG_MASS_POINTS[k].pos);
                    self.spawn_particle(
                        [wp[0], wp[1], wp[2] - 0.18],
                        [-v.vel[0] * 0.26, -v.vel[1] * 0.26, 0.90],
                        0xC076_AEC8,
                        0.13,
                        14,
                    );
                }
            }
        } else if is_driven && tires_on_ground >= 2 && post_spd > 2.4 && (self.tick_count & 3) == 0 {
            let k = if (self.tick_count & 4) == 0 { 2usize } else { 3usize };
            let wp = basis_transform(v.pos, new_fwd, new_left, new_up, WARTHOG_MASS_POINTS[k].pos);
            self.spawn_particle(
                [wp[0], wp[1], wp[2] - 0.18],
                [-v.vel[0] * 0.18, -v.vel[1] * 0.18, 0.55],
                0x9078_AEC8,
                0.105,
                11,
            );
        }

        // 12. OpenCE `bipeds.c:4248`: Auto-eject all occupants if the Warthog stays flipped (`up.z < 0.20`)!
        let mut eject_flipped = false;
        if v.is_flipped() {
            v.flipped_ticks = v.flipped_ticks.saturating_add(1);
            if v.flipped_ticks >= 14 || (v.on_ground && v.flipped_ticks >= 6) {
                eject_flipped = true;
            }
        } else {
            v.flipped_ticks = 0;
        }

        // 13. Roadkill splatter when upright & moving fast (player > 2.8 wu/s, AI > 3.6 wu/s) — never splatters teammates or ejected flipped drivers!
        let splat_min_spd = if player_driving { 2.8f32 } else { 3.6f32 };
        if !v.is_flipped() && post_spd > splat_min_spd {
            let drv = if v.seats[0] >= 0 && (v.seats[0] as usize) < MAX_BIPEDS {
                Some(v.seats[0] as usize)
            } else {
                None
            };
            let drv_team = drv.map(|d| self.bipeds[d].team);
            let hog_c = v.com_world();
            for bi in 0..MAX_BIPEDS {
                if !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
                    continue;
                }
                if let Some(dt) = drv_team {
                    if self.bipeds[bi].team == dt && !self.allows_mp_friendly_fire() {
                        continue;
                    }
                }
                let dx = self.bipeds[bi].pos[0] - hog_c[0];
                let dy = self.bipeds[bi].pos[1] - hog_c[1];
                let dz = self.bipeds[bi].pos[2] - hog_c[2];
                if dx * dx + dy * dy + dz * dz < 1.25 * 1.25 {
                    let was_alive = self.bipeds[bi].health > 0.0;
                    self.bipeds[bi].apply_damage(160.0);
                    if was_alive && self.bipeds[bi].health <= 0.0 {
                        let killer = drv.unwrap_or(self.player_index);
                        self.bipeds[bi].last_hit_flags |= halo_net::play::KILL_FLAG_SPLATTER;
                        self.launch_explosive_death(bi, hog_c, 0.85, 1.15);
                        self.record_kill_and_blood(killer, bi, col);
                        self.audio_queue.push_3d(pack_format::SoundId::WarthogImpact, hog_c, 0.90);
                    }
                    self.spawn_particle(self.bipeds[bi].pos, [0.0, 0.0, 1.5], 0xFF40_40FF, 0.09, 9);
                }
            }
        }

        self.vehicles[vi] = v;
        if eject_flipped {
            for s in 0..3 {
                let occ = self.vehicles[vi].seats[s];
                if occ >= 0 && (occ as usize) < MAX_BIPEDS {
                    self.exit_vehicle_with_col(occ as usize, col);
                }
            }
        } else if ai_wants_exit {
            if let Some(di) = ai_drv {
                self.exit_vehicle_with_col(di, col);
                self.vehicles[vi].ai_drive_ticks = 0;
                self.vehicles[vi].ai_board_cd = 600; // 20s before any AI considers driving this Warthog again!
            }
        }
    }

    fn fire_warthog_chaingun(&mut self, vi: usize, shooter_idx: usize, ty: f32, tp: f32, col: CollisionWorld<'_>) {
        self.vehicles[vi].fire_cooldown = 3; // 600 rpm continuous LAAG bursts
        self.vehicles[vi].fire_seq = self.vehicles[vi].fire_seq.wrapping_add(1) & 15;
        let (sy, cy) = sim_sin_cos(ty);
        let (sp, cp) = sim_sin_cos(tp);
        let dir = [cy * cp, sy * cp, sp];
        let pivot = self.vehicles[vi].local_to_world([-0.52, 0.0, 1.04]);
        let muzzle = [pivot[0] + dir[0] * 0.65, pivot[1] + dir[1] * 0.65, pivot[2] + dir[2] * 0.4];
        let vel = [dir[0] * 16.0, dir[1] * 16.0, dir[2] * 16.0];
        if !self.raycast_all_blocked_ignoring_vehicle(pivot, dir, 0.68, col, Some(vi)) {
            let _ = self.spawn_projectile(ProjectileKind::Bullet, shooter_idx as u16, muzzle, vel, 40);
        }
        self.audio_queue.push_3d(pack_format::SoundId::WarthogChaingun, muzzle, 0.95);
        self.spawn_particle(muzzle, [0.0, 0.0, 0.15], 0xE040_D0FF, 0.055, 2);
        self.emit_sound(muzzle, 14.0, TEAM_HUMAN);
    }

    /// Retail Halo CE Ghost physics (`ChupathingyCE/source/units/vehicles.c:update_alien_scout_physics`,
    /// lines 2105-2393) + `bloodgulch.map` `ghost_mp.vehi`/`ghost.phys` tag parameters:
    /// - NO Halo-2 boost surge (`v.boost_cooldown = 0`, retail top speed `0.225 wu/tick = 6.75 wu/s`).
    /// - `hover` fraction (`0..=1`, ramping `±0.1/tick` toward grounded antigrav contact ratio) scales
    ///   thrust & yaw torque so airborne Ghosts carry momentum naturally instead of steering on rails.
    /// - Local-space acceleration clamped by `GHOST_MAX_ACCEL_TICK` (`~4.95 wu/s^2`) + `on_ground_ticks`
    ///   sharp-turn traction reduction (`|steering| > 45 deg`) for Halo CE's signature drifty hover slide.
    /// - Quadratic time-optimal yaw angular velocity torque (`desired_wz = sqrt(|steer| * 0.00698) * sign`,
    ///   clamped angular accel `±0.00349 rad/tick^2`) for authentic yaw momentum.
    /// - Authentic CE `[JUMP]` / `[CROUCH]` nose-lift wheelie (`flags bit 3`): reduces `max_speed *= 0.80`,
    ///   pitches nose UP (`-0.005818` around `+left`), and adds upward hover lift (`+0.004 wu/tick^2`)
    ///   plus airborne ledge-clearance push (`airborne_ticks < 30`).
    fn step_ghost(
        &mut self,
        vi: usize,
        human_driver: Option<usize>,
        cv: ControlValues,
        proj_slot_cap: Option<usize>,
        col: CollisionWorld<'_>,
    ) {
        let mut v = self.vehicles[vi];
        v.boost_cooldown = 0; // Retail Halo CE Ghost has NO Halo-2 boost surge!

        // Guard uninitialized basis (e.g. direct test setup)
        if dot3(v.forward, v.forward) < 0.5 || dot3(v.up, v.up) < 0.5 {
            let (sy0, cy0) = sim_sin_cos(v.yaw);
            v.forward = [cy0, sy0, 0.0];
            v.up = [0.0, 0.0, 1.0];
        }
        let left = cross3(v.up, v.forward);
        let mut lin_vel = [v.vel[0] * DT, v.vel[1] * DT, v.vel[2] * DT]; // wu/tick
        let mut ang_vel = v.ang_vel; // rad/tick

        // Retail Halo CE `ghost.phys` antigravity levitation (`antigrav_height = 0.75`):
        // rises visibly to `0.58 wu` (+ gentle hover bob) when piloted, settles to `0.26 wu` when parked.
        let hover_bob = if human_driver.is_some() {
            let (bs, _) = sim_sin_cos((self.tick_count as f32) * 0.14 + (vi as f32) * 1.7);
            0.024 * bs
        } else {
            0.0
        };
        let target_hover_h = if human_driver.is_some() { 0.58 + hover_bob } else { 0.26 };

        // Probe terrain underneath Ghost (4 antigrav points when piloted, 1 center probe when parked)
        // to compute exact `ground_z`, terrain normal, `grounded_ratio`, and hull ground-scrape state.
        let mut has_ground_below = false;
        let mut ground_n = [0.0f32, 0.0, 1.0];
        let mut grounded_ratio = 0.0f32;
        let mut hull_scrape = false;
        if !col.tris.is_empty() {
            let center_probe = [v.pos[0], v.pos[1], v.pos[2] + 1.2];
            if let Some(gh) = raycast_world(center_probe, [0.0, 0.0, -1.0], 6.0, col) {
                v.ground_z = gh.point[2];
                has_ground_below = true;
                let center_clr = v.pos[2] - gh.point[2];
                if human_driver.is_some() {
                    let pts = [
                        [0.55f32, 0.42f32],
                        [0.55, -0.42],
                        [-0.45, 0.42],
                        [-0.45, -0.42],
                    ];
                    let mut grd_hits = 0u8;
                    let mut n_sum = [0.0f32; 3];
                    let mut n_cnt = 0u8;
                    for &[lx, ly] in &pts {
                        let px = v.pos[0] + v.forward[0] * lx + left[0] * ly;
                        let py = v.pos[1] + v.forward[1] * lx + left[1] * ly;
                        let pz = v.pos[2] + v.forward[2] * lx + left[2] * ly;
                        if let Some(h) = raycast_world([px, py, pz + 0.85], [0.0, 0.0, -1.0], 2.8, col) {
                            let clr = pz - h.point[2];
                            // Generous retail `antigrav_height = 0.75` cushion so rolling dunes keep full hover thrust!
                            if clr <= target_hover_h + 0.75 {
                                grd_hits += 1;
                            }
                            if clr < 0.10 {
                                hull_scrape = true;
                            }
                            if h.normal[2] >= 0.45 {
                                n_sum[0] += h.normal[0];
                                n_sum[1] += h.normal[1];
                                n_sum[2] += h.normal[2];
                                n_cnt += 1;
                            }
                        }
                    }
                    // Any 2+ antigrav pads in cushion range deliver near-full hover authority over undulating hills
                    // while leaving the ground completely (`grd_hits == 0`) still ramps `v.hover -> 0.0`.
                    grounded_ratio = match grd_hits {
                        0 => 0.0,
                        1 => 0.55,
                        2 => 0.85,
                        _ => 1.0,
                    };
                    if n_cnt > 0 {
                        ground_n = norm3([n_sum[0] * 0.65, n_sum[1] * 0.65, n_sum[2].max(0.8)], [0.0, 0.0, 1.0]);
                    } else if gh.normal[2] >= 0.45 {
                        ground_n = norm3([gh.normal[0] * 0.65, gh.normal[1] * 0.65, gh.normal[2].max(0.8)], [0.0, 0.0, 1.0]);
                    }
                } else {
                    if center_clr <= target_hover_h + 0.42 {
                        grounded_ratio = 1.0;
                    }
                    if center_clr < 0.20 {
                        hull_scrape = true;
                    }
                    if gh.normal[2] >= 0.45 {
                        ground_n = norm3([gh.normal[0] * 0.65, gh.normal[1] * 0.65, gh.normal[2].max(0.8)], [0.0, 0.0, 1.0]);
                    }
                }
            }
        } else {
            has_ground_below = true;
            v.ground_z = 0.0;
            let clr = v.pos[2];
            if clr <= target_hover_h + 0.42 {
                grounded_ratio = 1.0;
            }
            if clr < 0.20 {
                hull_scrape = true;
            }
        }

        // Exact Blam! `compute_airborne_ticks` (`vehicles.c:895-927`):
        // hull-scrape (flag bit 1) increments `on_ground_ticks`, antigrav contact (flag bit 4) clears `airborne_ticks`.
        if hull_scrape {
            v.airborne_ticks = 0;
            v.on_ground_ticks = v.on_ground_ticks.saturating_add(1);
        } else if grounded_ratio > 0.0 {
            v.airborne_ticks = 0;
            v.on_ground_ticks = 0;
        } else {
            v.airborne_ticks = v.airborne_ticks.saturating_add(1);
            v.on_ground_ticks = 0;
        }

        let mut accel_effort = 0.0f32;
        let mut wheelie_lift = 0.0f32;

        if let Some(di) = human_driver {
            // Exact Blam! `vehicle_update` (`vehicles.c:2482-2496`): steering angle & CE wheelie flag
            let want_yaw = self.bipeds[di].yaw;
            let (ws, wc) = sim_sin_cos(want_yaw);
            let desired_facing = [wc, ws, 0.0];
            let steer_cross = dot3(left, desired_facing);
            let steer_dot = dot3(v.forward, desired_facing);
            let steering = lib_atan2(steer_cross, steer_dot);
            let wheelie = cv.jump || cv.crouch;

            // Stick throttle in local frame (`+i = forward`, `+j = left = -move_right`), normalized to unit circle
            let mut ti = cv.move_forward.clamp(-1.0, 1.0);
            let mut tj = -cv.move_right.clamp(-1.0, 1.0);
            let tmag2 = ti * ti + tj * tj;
            if tmag2 > 1.0 {
                let inv = 1.0 / sqrtf_approx(tmag2);
                ti *= inv;
                tj *= inv;
            }
            let throttle_mag = sqrtf_approx(tmag2).min(1.0);

            if v.up[2] > -0.2 {
                // 1. Local-space hover thrust (`vehicles.c:2153-2185`), scaled by `v.hover`
                if v.hover > 0.0 {
                    let max_speed = GHOST_MAX_SPEED_TICK * if wheelie { 0.80 } else { 1.0 };
                    let mut max_accel = GHOST_MAX_ACCEL_TICK;
                    if v.on_ground_ticks > 0 && steering.abs() > GHOST_SHARP_TURN_RAD {
                        let reduction = (v.on_ground_ticks as f32 * 0.05).min(0.98);
                        max_accel *= 1.0 - reduction;
                    }
                    let local_vi = dot3(lin_vel, v.forward);
                    let local_vj = dot3(lin_vel, left);
                    let mut acc_i = max_speed * ti - local_vi;
                    let mut acc_j = max_speed * tj - local_vj;
                    let amag2 = acc_i * acc_i + acc_j * acc_j;
                    if amag2 > max_accel * max_accel && amag2 > 1e-12 {
                        let s = max_accel / sqrtf_approx(amag2);
                        acc_i *= s;
                        acc_j *= s;
                    }
                    let w_acc = [
                        (v.forward[0] * acc_i + left[0] * acc_j) * v.hover,
                        (v.forward[1] * acc_i + left[1] * acc_j) * v.hover,
                        (v.forward[2] * acc_i + left[2] * acc_j) * v.hover,
                    ];
                    lin_vel[0] += w_acc[0];
                    lin_vel[1] += w_acc[1];
                    lin_vel[2] += w_acc[2];

                    // 2. Quadratic time-optimal yaw angular-velocity torque (`vehicles.c:2187-2206`)
                    let cur_wz = dot3(v.up, ang_vel);
                    let sign = if steering > 0.0 {
                        1.0
                    } else if steering < 0.0 {
                        -1.0
                    } else {
                        0.0
                    };
                    let mut desired_wz = sqrtf_approx(steering.abs() * GHOST_YAW_DESIRED_K) * sign;
                    if desired_wz.abs() > 1e-6 && (steering / desired_wz) < 2.0 {
                        desired_wz = steering * 0.5;
                    }
                    let yaw_err = (desired_wz - cur_wz)
                        .clamp(-GHOST_YAW_ACCEL_TICK, GHOST_YAW_ACCEL_TICK)
                        * v.hover;
                    ang_vel[0] += v.up[0] * yaw_err;
                    ang_vel[1] += v.up[1] * yaw_err;
                    ang_vel[2] += v.up[2] * yaw_err;
                }

                // 3. Airborne self-leveling pitch/roll damping + air throttle trim (`vehicles.c:2208-2294`)
                if v.hover < 1.0 {
                    let air_scale = 1.0 - v.hover;
                    let f2_len = sqrtf_approx(v.forward[0] * v.forward[0] + v.forward[1] * v.forward[1]).max(1e-4);
                    let l2_len = sqrtf_approx(left[0] * left[0] + left[1] * left[1]).max(1e-4);
                    let fwd2 = [v.forward[0] / f2_len, v.forward[1] / f2_len];
                    let left2 = [left[0] / l2_len, left[1] / l2_len];
                    let (torque_a, torque_b) = if v.up[2] > 0.0 {
                        let align_i = v.up[0] * fwd2[0] + v.up[1] * fwd2[1];
                        let align_j = v.up[0] * left2[0] + v.up[1] * left2[1];
                        let rate_i = ang_vel[0] * left2[0] + ang_vel[1] * left2[1];
                        let rate_j = -(ang_vel[0] * fwd2[0] + ang_vel[1] * fwd2[1]);
                        let level_i = -align_i - 15.0 * rate_i;
                        let level_j = -align_j - 15.0 * rate_j;
                        let sign_a = if ti * level_i > 0.0 { 1.0 } else if ti * level_i < 0.0 { -1.0 } else { 0.0 };
                        let sign_b = if tj * level_j > 0.0 { 1.0 } else if tj * level_j < 0.0 { -1.0 } else { 0.0 };
                        let ctrl_i = ti * (level_i.abs() * sign_a + 1.0).clamp(0.3, 2.5) * 0.0015514038;
                        let ctrl_j = tj * (level_j.abs() * sign_b + 1.0).clamp(0.3, 2.5) * 0.0015514038;
                        let level_scale = (1.0 - v.up[2]) * 0.0038785094 + 0.0022;
                        (level_scale * level_i + ctrl_i, level_scale * level_j + ctrl_j)
                    } else {
                        (ti * 0.0015514038, tj * 0.0015514038)
                    };
                    ang_vel[0] += (left[0] * torque_a - v.forward[0] * torque_b) * air_scale;
                    ang_vel[1] += (left[1] * torque_a - v.forward[1] * torque_b) * air_scale;
                    ang_vel[2] += (left[2] * torque_a - v.forward[2] * torque_b) * air_scale;
                }

                // 4. Grounded antigrav pitch/roll cushion stabilization + subtle turn/strafe banking
                if v.hover > 0.0 {
                    let w_pitch = dot3(ang_vel, left);
                    let w_roll = dot3(ang_vel, v.forward);
                    let cur_pitch_rel = dot3(v.forward, ground_n);
                    let target_pitch_rel = (ti * 0.035).clamp(-0.05, 0.05);
                    let cur_roll_rel = -dot3(left, ground_n);
                    let target_roll_rel = (-cv.move_right * 0.16 - steering.clamp(-0.6, 0.6) * 0.24).clamp(-0.26, 0.26);
                    let dpitch = ((cur_pitch_rel - target_pitch_rel) * 0.032 - w_pitch * 0.24) * v.hover;
                    let droll = ((cur_roll_rel - target_roll_rel) * 0.045 - w_roll * 0.28) * v.hover;
                    ang_vel[0] += left[0] * dpitch + v.forward[0] * droll;
                    ang_vel[1] += left[1] * dpitch + v.forward[1] * droll;
                    ang_vel[2] += left[2] * dpitch + v.forward[2] * droll;
                }

                // 5. Authentic Halo CE `[JUMP]` / `[CROUCH]` nose-lift wheelie (`vehicles.c:2296-2344`)
                if wheelie {
                    let spd_frac = (dot3(v.forward, lin_vel) / GHOST_MAX_SPEED_TICK).clamp(0.0, 1.0);
                    if spd_frac > 0.0 {
                        let w_torque = spd_frac * v.hover * GHOST_WHEELIE_PITCH_TORQUE;
                        ang_vel[0] += left[0] * w_torque;
                        ang_vel[1] += left[1] * w_torque;
                        ang_vel[2] += left[2] * w_torque;
                        wheelie_lift = spd_frac * v.hover * GHOST_WHEELIE_LIFT_ACCEL;
                    }
                    if v.airborne_ticks > 0 {
                        let axis = norm3(cross3(left, [0.0, 0.0, 1.0]), v.forward);
                        let fade = (1.0 - (v.airborne_ticks as f32) / 30.0).clamp(0.0, 1.0);
                        let air_w = (1.0 - v.hover) * fade;
                        lin_vel[0] += axis[0] * (air_w * 0.002);
                        lin_vel[1] += axis[1] * (air_w * 0.002);
                        lin_vel[2] += axis[2] * (air_w * 0.002) + air_w * 0.001;
                    }
                }
            }

            let spd_wu = sqrtf_approx(lin_vel[0] * lin_vel[0] + lin_vel[1] * lin_vel[1]) * 30.0;
            let spd_norm = (spd_wu / (GHOST_MAX_SPEED_TICK * 30.0)).clamp(0.0, 1.0);
            accel_effort = (spd_norm * 0.65 + throttle_mag * 0.35).clamp(0.0, 1.0);
            let target_rpm = (0.26 + spd_norm * 0.56 + throttle_mag * 0.10).clamp(0.24, 0.92);
            v.engine_rpm += (target_rpm - v.engine_rpm) * 0.22;

            // Twin rapid-fire Ghost Plasma Cannons (horizontal hull yaw only; usable during wheelie!)
            if cv.fire && v.fire_cooldown == 0 && self.ensure_vehicle_proj_capacity(proj_slot_cap, 2) {
                v.fire_cooldown = 5;
                v.fire_seq = v.fire_seq.wrapping_add(1) & 15;
                let (sy, cy) = sim_sin_cos(v.yaw);
                let dir = [cy, sy, 0.0];
                for side in [-0.36f32, 0.36f32] {
                    let m = v.local_to_world([0.78, -side, 0.18]);
                    let gpivot = v.local_to_world([0.0, -side, 0.18]);
                    if !self.raycast_all_blocked_ignoring_vehicle(gpivot, dir, 0.80, col, Some(vi)) {
                        let _ = self.spawn_projectile(
                            ProjectileKind::PlasmaBolt,
                            di as u16,
                            m,
                            [dir[0] * 14.5, dir[1] * 14.5, dir[2] * 14.5],
                            45,
                        );
                    }
                    self.spawn_particle(m, [0.0, 0.0, 0.12], 0xFFFF_E850, 0.06, 2);
                }
                self.audio_queue.push_3d(pack_format::SoundId::PlasmaRifleFire, v.pos, 0.90);
                self.emit_sound(v.pos, 14.0, self.bipeds[di].team);
            }
        } else {
            // Parked Ghost settles gently on ground cushion
            let drag = if grounded_ratio > 0.0 { 0.86 } else { 1.0 - GHOST_AIR_FRICTION };
            lin_vel[0] *= drag;
            lin_vel[1] *= drag;
            ang_vel = [ang_vel[0] * 0.80, ang_vel[1] * 0.80, ang_vel[2] * 0.80];
            // Gently level hull toward ground normal
            let cur_pitch_rel = dot3(v.forward, ground_n);
            let cur_roll_rel = -dot3(left, ground_n);
            ang_vel[0] += left[0] * (cur_pitch_rel * 0.04) + v.forward[0] * (cur_roll_rel * 0.05);
            ang_vel[1] += left[1] * (cur_pitch_rel * 0.04) + v.forward[1] * (cur_roll_rel * 0.05);
            ang_vel[2] += left[2] * (cur_pitch_rel * 0.04) + v.forward[2] * (cur_roll_rel * 0.05);
            v.engine_rpm = (v.engine_rpm - 0.05).max(0.0);
        }
        v.drive_speed += (accel_effort - v.drive_speed) * 0.22;

        // Retail `ghost.phys` air friction (`0.0025`) & safe angular velocity clamp
        let air_keep = 1.0 - GHOST_AIR_FRICTION;
        lin_vel[0] *= air_keep;
        lin_vel[1] *= air_keep;
        ang_vel = [ang_vel[0] * air_keep, ang_vel[1] * air_keep, ang_vel[2] * air_keep];
        let av2 = dot3(ang_vel, ang_vel);
        if av2 > 0.24 * 0.24 {
            let s = 0.24 / sqrtf_approx(av2);
            ang_vel = [ang_vel[0] * s, ang_vel[1] * s, ang_vel[2] * s];
        }

        // Integrate 3D basis via Rodrigues rotation & sync Euler angles
        let (mut new_fwd, mut new_up) = rotate_basis_by_ang_vel(v.forward, v.up, ang_vel);
        // Clamp extreme pitch/roll so Ghost stays upright & controllable over steep Blood Gulch dunes
        if new_up[2] < 0.45 {
            new_up = norm3([new_up[0], new_up[1], 0.45], [0.0, 0.0, 1.0]);
            let d = dot3(new_fwd, new_up);
            new_fwd = norm3(
                [new_fwd[0] - new_up[0] * d, new_fwd[1] - new_up[1] * d, new_fwd[2] - new_up[2] * d],
                v.forward,
            );
        }
        v.forward = new_fwd;
        v.up = new_up;
        v.ang_vel = ang_vel;
        let new_left = cross3(v.up, v.forward);
        let f_xy = sqrtf_approx(v.forward[0] * v.forward[0] + v.forward[1] * v.forward[1]).max(1e-4);
        v.yaw = lib_atan2(v.forward[1], v.forward[0]);
        v.pitch = lib_atan2(v.forward[2], f_xy);
        v.roll = lib_atan2(-new_left[2], v.up[2]);

        // Vertical antigravity hover cushion spring (`antigrav_height = 0.75`) + wheelie lift
        if has_ground_below {
            let want_z = v.ground_z + target_hover_h;
            let dz = want_z - v.pos[2];
            if dz > -0.35 {
                lin_vel[2] = (lin_vel[2] + dz * (26.0 * DT * DT) + wheelie_lift) * 0.78;
                v.on_ground = dz.abs() < 0.65;
            } else {
                lin_vel[2] += GRAVITY * DT * DT + wheelie_lift;
                v.on_ground = false;
            }
        } else {
            lin_vel[2] += GRAVITY * DT * DT + wheelie_lift;
            v.on_ground = false;
        }

        // Update Blam! `vehicle.hover` (`vehicles.c:2356-2388`): ramps `±0.1/tick` toward grounded ratio
        let hover_max = v.up[2].max(0.4);
        let hover_target = (grounded_ratio * hover_max).clamp(0.0, 1.0);
        let dh = (hover_target - v.hover).clamp(-0.1, 0.1);
        v.hover = (v.hover + dh).clamp(0.0, 1.0);

        // Convert tick velocity back to wu/s and integrate position with solid wall/floor collision
        v.vel = [lin_vel[0] * 30.0, lin_vel[1] * 30.0, lin_vel[2] * 30.0];
        let next_pos = [
            v.pos[0] + v.vel[0] * DT,
            v.pos[1] + v.vel[1] * DT,
            v.pos[2] + v.vel[2] * DT,
        ];
        if !col.tris.is_empty() {
            // Lift collision probe slightly off terrain seams (`+0.18`) so the hovering Ghost glides smoothly
            // over rolling Blood Gulch / Sidewinder slopes without ground-triangle drag scrubbing speed!
            let probe_pos = [next_pos[0], next_pos[1], next_pos[2] + 0.18];
            let res = resolve_biped_collision_world(probe_pos, v.vel, 0.66, 0.58, 2, col);
            v.pos[0] = res.pos[0];
            v.pos[1] = res.pos[1];
            // Never let ground step-down crush the antigravity levitation cushion!
            v.pos[2] = (res.pos[2] - 0.18).max(next_pos[2]);
            v.vel[0] = res.vel[0];
            v.vel[1] = res.vel[1];
        } else {
            v.pos = next_pos;
            v.ground_z = 0.0;
            if v.pos[2] < target_hover_h && v.vel[2] < 0.0 {
                v.pos[2] = target_hover_h;
                v.vel[2] = 0.0;
                v.on_ground = true;
            }
        }

        // Ghost splatter at high speed! (Never splatters teammates.)
        let spd = sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
        if spd > 3.6 {
            let drv = (v.seats[0] >= 0 && (v.seats[0] as usize) < MAX_BIPEDS)
                .then_some(v.seats[0] as usize);
            let drv_team = drv.map(|d| self.bipeds[d].team);
            for bi in 0..MAX_BIPEDS {
                if !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
                    continue;
                }
                if let Some(dt) = drv_team {
                    if self.bipeds[bi].team == dt && !self.allows_mp_friendly_fire() {
                        continue;
                    }
                }
                let dx = self.bipeds[bi].pos[0] - v.pos[0];
                let dy = self.bipeds[bi].pos[1] - v.pos[1];
                let dz = self.bipeds[bi].pos[2] - v.pos[2];
                if dx * dx + dy * dy + dz * dz < 0.95 * 0.95 {
                    let was_alive = self.bipeds[bi].health > 0.0;
                    self.bipeds[bi].apply_damage(150.0);
                    if was_alive && self.bipeds[bi].health <= 0.0 {
                        let killer = drv.unwrap_or(self.player_index);
                        self.bipeds[bi].last_hit_flags |= halo_net::play::KILL_FLAG_SPLATTER;
                        self.launch_explosive_death(bi, v.pos, 0.85, 1.15);
                        self.record_kill_and_blood(killer, bi, col);
                        self.audio_queue.push_3d(pack_format::SoundId::WarthogImpact, v.pos, 0.88);
                    }
                    self.spawn_particle(self.bipeds[bi].pos, [0.0, 0.0, 1.4], 0xFF40_40FF, 0.08, 8);
                }
            }
        }
        self.vehicles[vi] = v;
    }

    /// Retail Halo CE Banshee 3D flight physics (`ChupathingyCE/source/units/vehicles.c:update_alien_fighter_physics_new`,
    /// lines 936-1049) + `b40.map` `banshee.vehi`/`banshee.phys` tag parameters:
    /// - NO Halo-2 boost surge (`1.42x` removed) and NO lateral drone-strafe (`move_right * 2.4` removed)!
    /// - Forward-speed throttle seek (`v.drive_speed` seeking `+0.220 wu/tick = 6.60 wu/s` forward or
    ///   `-0.030 wu/tick = -0.90 wu/s` hover-stall reverse via `accel=0.008`, `decel=0.016`).
    /// - `desired_velocity = forward * speed` with `blam_compute_acceleration` clamped by `throttle * accel/decel`
    ///   for authentic wide drifting flight arcs where momentum carries naturally through turns!
    /// - Automatic aerodynamic banking from `cross2d(desired_fwd, vel) / max_fwd * bank_angle` (+ subtle rudder
    ///   roll from stick X without drone-strafing), `+15 deg` retail flight `pitch_bias`, smooth 3D angular-velocity
    ///   tracking (`max_pitch_rate = 0.200 rad/tick`), subtle gravity sag when stalled/unoccupied, and ground
    ///   antigrav cushion (`body antigrav h=0.75`).
    fn step_banshee(
        &mut self,
        vi: usize,
        human_driver: Option<usize>,
        cv: ControlValues,
        proj_slot_cap: Option<usize>,
        col: CollisionWorld<'_>,
    ) {
        let mut v = self.vehicles[vi];
        if dot3(v.forward, v.forward) < 0.5 || dot3(v.up, v.up) < 0.5 {
            let (sy0, cy0) = sim_sin_cos(v.yaw);
            v.forward = [cy0, sy0, 0.0];
            v.up = [0.0, 0.0, 1.0];
        }

        if let Some(di) = human_driver {
            let mut lin_vel = [v.vel[0] * DT, v.vel[1] * DT, v.vel[2] * DT]; // wu/tick
            let mut ang_vel = v.ang_vel; // rad/tick
            let cur_left = cross3(v.up, v.forward);

            // 1. Forward-speed throttle seek (`vehicles.c:2565-2582`):
            //    forward -> +6.60 wu/s, neutral -> smooth slowdown/sag, back -> -0.90 wu/s hover-stall.
            let target_speed = if cv.move_forward > 0.08 {
                cv.move_forward.clamp(0.0, 1.0) * BANSHEE_MAX_FWD_TICK
            } else if cv.move_forward < -0.08 {
                cv.move_forward.clamp(-1.0, 0.0) * BANSHEE_MAX_REV_TICK
            } else {
                0.0
            };
            blam_speed_seek(
                &mut v.drive_speed,
                BANSHEE_MAX_FWD_TICK,
                BANSHEE_MAX_REV_TICK,
                BANSHEE_ACCEL_TICK,
                BANSHEE_DECEL_TICK,
                target_speed,
                1.0,
            );

            // 2. Desired velocity along hull forward + Blam! `compute_acceleration` (`vehicles.c:962-974`)
            let desired_vel = [
                v.forward[0] * v.drive_speed,
                v.forward[1] * v.drive_speed,
                v.forward[2] * v.drive_speed,
            ];
            let throttle = if v.drive_speed >= 0.0 {
                (v.drive_speed / BANSHEE_MAX_FWD_TICK).clamp(0.0, 1.0)
            } else {
                (-v.drive_speed / BANSHEE_MAX_REV_TICK).clamp(0.0, 1.0)
            };
            let accel = blam_compute_acceleration(
                desired_vel,
                lin_vel,
                throttle * BANSHEE_ACCEL_TICK,
                throttle * BANSHEE_DECEL_TICK,
            );
            lin_vel[0] += accel[0];
            lin_vel[1] += accel[1];
            lin_vel[2] += accel[2] - BLAM_GRAVITY_TICK;

            // Ground antigrav cushion (`banshee.phys`: body antigrav height = 0.75, strength = 1.0)
            // so low terrain skims glide smoothly without abrupt scraping!
            let floor_height = if !col.tris.is_empty() {
                raycast_world([v.pos[0], v.pos[1], v.pos[2] + 0.5], [0.0, 0.0, -1.0], 2.0, col)
                    .map(|h| v.pos[2] - h.point[2])
            } else {
                Some(v.pos[2])
            };
            if let Some(h) = floor_height {
                if h < 0.75 {
                    let ge = (1.0 - h.max(0.0) / 0.75).clamp(0.0, 1.0);
                    let ag = (ge * ge * BLAM_GRAVITY_TICK * 1.45 - lin_vel[2] * 0.08).max(0.0);
                    lin_vel[2] += ag;
                }
            }

            // Mild aerodynamic drag when stalled/coasting
            if throttle < 0.05 {
                lin_vel[0] *= 0.992;
                lin_vel[1] *= 0.992;
            }

            // 3. 3D desired orientation + retail +15° pitch_bias + automatic aerodynamic banking (`vehicles.c:976-1015`)
            let want_yaw = self.bipeds[di].yaw;
            let want_pitch = self.bipeds[di].pitch.clamp(-0.85, 0.85);
            let (ws, wc) = sim_sin_cos(want_yaw);
            let (ps, pc) = sim_sin_cos(want_pitch);
            let raw_fwd = [wc * pc, ws * pc, ps];
            let raw_up = norm3(
                [-raw_fwd[0] * raw_fwd[2], -raw_fwd[1] * raw_fwd[2], 1.0 - raw_fwd[2] * raw_fwd[2]],
                [1.0, 0.0, 0.0],
            );
            // Apply retail `banshee.vehi` `+15°` flight pitch bias, clamped safely away from vertical poles
            let eff_bias = if want_pitch > 0.65 {
                BANSHEE_PITCH_BIAS * ((0.92 - want_pitch) / 0.27).clamp(0.0, 1.0)
            } else {
                BANSHEE_PITCH_BIAS
            };
            let (des_fwd, mut des_up) = blam_pitch_vectors(raw_fwd, raw_up, eff_bias);

            // Automatic aerodynamic banking proportional to `cross2d(desired_fwd, vel) / max_fwd * bank_angle`
            // plus subtle rudder roll from stick X (ZERO lateral drone-strafing!).
            let slip = (des_fwd[0] * lin_vel[1] - des_fwd[1] * lin_vel[0]) / BANSHEE_MAX_FWD_TICK;
            let bank = (slip * BANSHEE_BANK_ANGLE + cv.move_right * 0.35).clamp(-1.18, 1.18);
            des_up = blam_yaw_vector(des_up, des_fwd, bank);
            let des_left = norm3(cross3(des_up, des_fwd), [-ws, wc, 0.0]);

            // Smooth 3D angular-velocity tracking with inertia (clamped by `max_pitch_rate = 0.200 rad/tick`)
            let (axis, angle) = basis_rotation_error(v.forward, cur_left, v.up, des_fwd, des_left, des_up);
            let desired_omega = angle * BANSHEE_MAX_PITCH_RATE * (1.0 / core::f32::consts::PI);
            let des_av = [axis[0] * desired_omega, axis[1] * desired_omega, axis[2] * desired_omega];
            ang_vel[0] += (des_av[0] - ang_vel[0]) * 0.45;
            ang_vel[1] += (des_av[1] - ang_vel[1]) * 0.45;
            ang_vel[2] += (des_av[2] - ang_vel[2]) * 0.45;
            let av2 = dot3(ang_vel, ang_vel);
            if av2 > BANSHEE_MAX_PITCH_RATE * BANSHEE_MAX_PITCH_RATE {
                let s = BANSHEE_MAX_PITCH_RATE / sqrtf_approx(av2);
                ang_vel = [ang_vel[0] * s, ang_vel[1] * s, ang_vel[2] * s];
            }

            let (new_fwd, new_up) = rotate_basis_by_ang_vel(v.forward, v.up, ang_vel);
            v.forward = new_fwd;
            v.up = new_up;
            v.ang_vel = ang_vel;

            // Sync retail ±30° dual tail rudders through existing `steer_angle` wire field
            let want_rudder = (-slip * 0.85 - cv.move_right * 0.55).clamp(-1.0, 1.0) * WARTHOG_MAX_TURN_RAD;
            v.steer_angle += (want_rudder - v.steer_angle) * 0.28;

            // Soft anti-ceiling clamp on Blood Gulch (keeps Banshee smoothly inside canyon skybox)
            v.vel = [lin_vel[0] * 30.0, lin_vel[1] * 30.0, lin_vel[2] * 30.0];
            if v.pos[2] > 20.5 {
                let over = (v.pos[2] - 20.5).clamp(0.0, 4.0);
                v.vel[2] -= over * 1.8;
            }
            if let Some(ch) = raycast_world([v.pos[0], v.pos[1], v.pos[2] + 0.5], [0.0, 0.0, 1.0], 2.2, col) {
                if ch.t < 1.6 && v.vel[2] > 0.0 {
                    v.vel[2] = -0.4;
                }
            }

            let spd = v.speed_wu();
            let target_rpm = (0.28 + (spd / (BANSHEE_MAX_FWD_TICK * 30.0)).clamp(0.0, 1.0) * 0.62 + throttle * 0.10)
                .clamp(0.28, 1.0);
            v.engine_rpm += (target_rpm - v.engine_rpm) * 0.18;

            // Aim weapons along hull yaw & pilot aim pitch so shots land cleanly on reticle
            let f_xy = sqrtf_approx(v.forward[0] * v.forward[0] + v.forward[1] * v.forward[1]).max(1e-4);
            let hyaw = lib_atan2(v.forward[1], v.forward[0]);
            let (hsy, hcy) = sim_sin_cos(hyaw);
            let (asp, acp) = sim_sin_cos(want_pitch);
            let aim_dir = [hcy * acp, hsy * acp, asp];
            let aim_right = [hsy, -hcy, 0.0];
            let _ = f_xy;

            // Primary Fire (`[R]`): Twin rapid-fire wingtip Plasma Cannons!
            if cv.fire && v.fire_cooldown == 0 && self.ensure_vehicle_proj_capacity(proj_slot_cap, 2) {
                v.fire_cooldown = 5;
                v.fire_seq = v.fire_seq.wrapping_add(1) & 15;
                for side in [-0.52f32, 0.52f32] {
                    let m = [
                        v.pos[0] + aim_dir[0] * 1.05 + aim_right[0] * side,
                        v.pos[1] + aim_dir[1] * 1.05 + aim_right[1] * side,
                        v.pos[2] + 0.45 + aim_dir[2] * 1.05,
                    ];
                    let bpivot = [v.pos[0] + aim_right[0] * side, v.pos[1] + aim_right[1] * side, v.pos[2] + 0.45];
                    if !self.raycast_all_blocked_ignoring_vehicle(bpivot, aim_dir, 1.08, col, Some(vi)) {
                        let _ = self.spawn_projectile(
                            ProjectileKind::PlasmaBolt,
                            di as u16,
                            m,
                            [aim_dir[0] * 15.5, aim_dir[1] * 15.5, aim_dir[2] * 15.5],
                            45,
                        );
                    }
                    self.spawn_particle(m, [0.0, 0.0, 0.1], 0xFFFF_E040, 0.07, 2);
                }
                self.audio_queue.push_3d(pack_format::SoundId::PlasmaRifleFire, v.pos, 0.92);
                self.emit_sound(v.pos, 16.0, self.bipeds[di].team);
            }

            // Secondary Fire (`[L]` / `throw_grenade`): Authentic Halo CE Banshee Fuel Rod Cannon!
            if cv.throw_grenade && v.boost_cooldown == 0 && self.ensure_vehicle_proj_capacity(proj_slot_cap, 1) {
                v.boost_cooldown = 45; // 1.5s recharge between emerald plasma mortar bombs
                let m = [
                    v.pos[0] + aim_dir[0] * 1.18,
                    v.pos[1] + aim_dir[1] * 1.18,
                    v.pos[2] + 0.32 + aim_dir[2] * 1.18,
                ];
                let bpivot = [v.pos[0], v.pos[1], v.pos[2] + 0.32];
                if !self.raycast_all_blocked_ignoring_vehicle(bpivot, aim_dir, 1.20, col, Some(vi)) {
                    let _ = self.spawn_projectile(
                        ProjectileKind::FuelRod,
                        di as u16,
                        m,
                        [aim_dir[0] * 13.5, aim_dir[1] * 13.5, aim_dir[2] * 13.5 + 0.85],
                        120,
                    );
                }
                self.spawn_particle(m, [aim_dir[0] * 1.2, aim_dir[1] * 1.2, 0.3], 0xFF48_FF60, 0.18, 6);
                self.audio_queue.push_3d(pack_format::SoundId::FuelRodFire, v.pos, 0.96);
                self.emit_sound(v.pos, 22.0, self.bipeds[di].team);
            }
        } else if v.has_waypoint {
            // Step 6.14: AI Banshee circling overhead patrol!
            v.orbit_phase += 0.022;
            let (so, co) = sim_sin_cos(v.orbit_phase);
            let radius = 14.0f32;
            let tx = v.hover_center[0] + co * radius;
            let ty = v.hover_center[1] + so * radius;
            let tz = v.hover_center[2] + so * 1.5;
            v.vel = [(tx - v.pos[0]) * 1.5, (ty - v.pos[1]) * 1.5, (tz - v.pos[2]) * 1.5];
            v.yaw = lib_atan2(v.vel[1], v.vel[0]);
            v.pitch = 0.0;
            v.pos = [v.pos[0] + v.vel[0] * DT, v.pos[1] + v.vel[1] * DT, v.pos[2] + v.vel[2] * DT];
            self.vehicles[vi] = v;
            return;
        } else {
            // Unoccupied / parked Banshee settles gently onto ground & levels out
            blam_speed_seek(
                &mut v.drive_speed,
                BANSHEE_MAX_FWD_TICK,
                BANSHEE_MAX_REV_TICK,
                BANSHEE_ACCEL_TICK,
                BANSHEE_DECEL_TICK,
                0.0,
                1.0,
            );
            v.vel[0] *= 0.86;
            v.vel[1] *= 0.86;
            v.ang_vel = [v.ang_vel[0] * 0.78, v.ang_vel[1] * 0.78, v.ang_vel[2] * 0.78];
            v.steer_angle *= 0.80;
            v.engine_rpm = (v.engine_rpm - 0.05).max(0.0);
            let (sy, cy) = sim_sin_cos(v.yaw);
            v.forward = norm3(
                [v.forward[0] + (cy - v.forward[0]) * 0.16, v.forward[1] + (sy - v.forward[1]) * 0.16, v.forward[2] * 0.84],
                [cy, sy, 0.0],
            );
            v.up = norm3([v.up[0] * 0.84, v.up[1] * 0.84, v.up[2] + (1.0 - v.up[2]) * 0.16], [0.0, 0.0, 1.0]);
            let d = dot3(v.up, v.forward);
            v.up = norm3([v.up[0] - v.forward[0] * d, v.up[1] - v.forward[1] * d, v.up[2] - v.forward[2] * d], [0.0, 0.0, 1.0]);
            if !v.on_ground {
                v.vel[2] += GRAVITY * DT;
            }
        }

        // Sync canonical Euler `(yaw, pitch, roll)` from 3D `(forward, up)` basis
        let v_left = cross3(v.up, v.forward);
        let f_xy = sqrtf_approx(v.forward[0] * v.forward[0] + v.forward[1] * v.forward[1]).max(1e-4);
        v.yaw = lib_atan2(v.forward[1], v.forward[0]);
        v.pitch = lib_atan2(v.forward[2], f_xy);
        v.roll = lib_atan2(-v_left[2], v.up[2]);
        v.turret_pitch = v.pitch;

        let next_pos = [
            v.pos[0] + v.vel[0] * DT,
            v.pos[1] + v.vel[1] * DT,
            (v.pos[2] + v.vel[2] * DT).min(23.5),
        ];
        if !col.tris.is_empty() {
            let res = resolve_biped_collision_world(next_pos, v.vel, 0.90, 0.95, 2, col);
            v.pos = res.pos;
            v.vel = res.vel;
            v.on_ground = res.on_ground;
        } else {
            v.pos = next_pos;
            if v.pos[2] < 0.0 {
                v.pos[2] = 0.0;
                v.vel[2] = 0.0;
                v.on_ground = true;
            } else {
                v.on_ground = v.pos[2] < 0.12;
            }
        }

        // Banshee high-speed swoop splatter! (Never splatters teammates.)
        let spd = v.speed_wu();
        if spd > 4.2 {
            let drv = (v.seats[0] >= 0 && (v.seats[0] as usize) < MAX_BIPEDS)
                .then_some(v.seats[0] as usize);
            let drv_team = drv.map(|d| self.bipeds[d].team);
            for bi in 0..MAX_BIPEDS {
                if !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
                    continue;
                }
                if let Some(dt) = drv_team {
                    if self.bipeds[bi].team == dt && !self.allows_mp_friendly_fire() {
                        continue;
                    }
                }
                let dx = self.bipeds[bi].pos[0] - v.pos[0];
                let dy = self.bipeds[bi].pos[1] - v.pos[1];
                let dz = self.bipeds[bi].pos[2] - v.pos[2];
                if dx * dx + dy * dy + dz * dz < 1.20 * 1.20 {
                    let was_alive = self.bipeds[bi].health > 0.0;
                    self.bipeds[bi].apply_damage(160.0);
                    if was_alive && self.bipeds[bi].health <= 0.0 {
                        let killer = drv.unwrap_or(self.player_index);
                        self.bipeds[bi].last_hit_flags |= halo_net::play::KILL_FLAG_SPLATTER;
                        self.launch_explosive_death(bi, v.pos, 0.85, 1.15);
                        self.record_kill_and_blood(killer, bi, col);
                        self.audio_queue.push_3d(pack_format::SoundId::WarthogImpact, v.pos, 0.90);
                    }
                }
            }
        }
        self.vehicles[vi] = v;
    }

    /// Retail Halo CE M808B Scorpion Main Battle Tank physics (`ChupathingyCE/source/units/vehicles.c`:
    /// `update_human_tank_physics` lines 1877-1918 & `vehicle_update` lines 2565-2618) + `bloodgulch.map`
    /// `scorpion_mp.vehi`/`scorpion.phys` (`mass=20000`, `max_fwd=4.20 wu/s`, `max_rev=3.60 wu/s`,
    /// `accel=1.80 wu/s^2`, `decel=5.40 wu/s^2`):
    /// - Heavy gradual throttle seek (`v.drive_speed`) and differential tread steering (`left = speed - turn`,
    ///   `right = speed + turn`) with heavy yaw angular inertia.
    /// - Independent turret (`turret_yaw` / `turret_pitch`) tracks camera aim separately from heavy hull facing.
    /// - 4-corner heavy suspension terrain conforming, `[R]` 90mm M512 shell (3.5s reload), `[L]` coaxial 7.62mm MG,
    ///   2 side tread passenger seats, and heavy armor crush splatter.
    fn step_scorpion(
        &mut self,
        vi: usize,
        human_driver: Option<usize>,
        cv: ControlValues,
        proj_slot_cap: Option<usize>,
        col: CollisionWorld<'_>,
    ) {
        let mut v = self.vehicles[vi];
        if dot3(v.forward, v.forward) < 0.5 || dot3(v.up, v.up) < 0.5 {
            let (sy0, cy0) = sim_sin_cos(v.yaw);
            v.forward = [cy0, sy0, 0.0];
            v.up = [0.0, 0.0, 1.0];
        }

        let mut lin_vel = [v.vel[0] * DT, v.vel[1] * DT, v.vel[2] * DT]; // wu/tick

        if let Some(di) = human_driver {
            let want_yaw = self.bipeds[di].yaw;
            let want_pitch = self.bipeds[di].pitch.clamp(-0.24, 0.52);

            // 1. Independent turret slew: weighted Halo CE Scorpion traverse (`±0.095 rad/tick`)
            let tdiff = wrap_angle(want_yaw - v.turret_yaw);
            v.turret_yaw = wrap_angle(v.turret_yaw + tdiff.clamp(-0.095, 0.095));
            v.turret_pitch += (want_pitch - v.turret_pitch) * 0.22;

            // 2. Heavy Blam! throttle seek (`vehicles.c:2576`): `[-3.60, +4.20] wu/s` @ `accel=1.80, decel=5.40 wu/s^2`
            let target_speed = if cv.move_forward >= 0.0 {
                cv.move_forward.clamp(0.0, 1.0) * SCORPION_MAX_FWD_TICK
            } else {
                cv.move_forward.clamp(-1.0, 0.0) * SCORPION_MAX_REV_TICK
            };
            blam_speed_seek(
                &mut v.drive_speed,
                SCORPION_MAX_FWD_TICK,
                SCORPION_MAX_REV_TICK,
                SCORPION_ACCEL_TICK,
                SCORPION_DECEL_TICK,
                target_speed,
                1.0,
            );

            // 3. Blam! differential tread turn seek (`vehicles.c:2602-2617`, `turn_rate = 2.0`):
            //    turns hull smoothly toward camera look direction when moving, or slow neutral pivot with stick X.
            if cv.move_right.abs() >= 0.15 {
                let target_turn = -cv.move_right.clamp(-1.0, 1.0) * SCORPION_MAX_FWD_TICK * 0.65;
                blam_speed_seek(
                    &mut v.tread_turn,
                    SCORPION_MAX_FWD_TICK,
                    SCORPION_MAX_FWD_TICK,
                    SCORPION_ACCEL_TICK,
                    SCORPION_DECEL_TICK,
                    target_turn,
                    2.0,
                );
            } else if v.drive_speed.abs() <= 0.001 {
                blam_speed_seek(
                    &mut v.tread_turn,
                    SCORPION_MAX_FWD_TICK,
                    SCORPION_MAX_FWD_TICK,
                    SCORPION_ACCEL_TICK,
                    SCORPION_DECEL_TICK,
                    0.0,
                    1.0,
                );
            } else {
                let steering_angle = wrap_angle(want_yaw - v.yaw);
                let target_turn = (steering_angle * 0.63661975).clamp(-1.0, 1.0) * SCORPION_MAX_FWD_TICK;
                blam_speed_seek(
                    &mut v.tread_turn,
                    SCORPION_MAX_FWD_TICK,
                    SCORPION_MAX_FWD_TICK,
                    SCORPION_ACCEL_TICK,
                    SCORPION_DECEL_TICK,
                    target_turn,
                    2.0,
                );
            }

            // 4. Differential tread drive (`vehicles.c:1887-1888`): `left = speed - turn`, `right = speed + turn`
            let left_tread = v.drive_speed - v.tread_turn;
            let right_tread = v.drive_speed + v.tread_turn;
            let target_fwd = 0.5 * (left_tread + right_tread);
            let target_wz = ((right_tread - left_tread) / (2.0 * SCORPION_TREAD_HALF_WIDTH)) * 0.34;
            // Heavy 20-ton angular inertia so hull pivots smoothly and planted rather than snapping
            v.ang_vel[2] += (target_wz - v.ang_vel[2]) * 0.16;
            v.yaw = wrap_angle(v.yaw + v.ang_vel[2]);

            let (sy, cy) = sim_sin_cos(v.yaw);
            let cur_fwd = lin_vel[0] * cy + lin_vel[1] * sy;
            let cur_lat = -lin_vel[0] * sy + lin_vel[1] * cy;
            let (new_fwd, new_lat) = if v.on_ground || col.tris.is_empty() {
                (cur_fwd + (target_fwd - cur_fwd) * 0.35, cur_lat * 0.65)
            } else {
                let air_keep = 1.0 - SCORPION_AIR_FRICTION;
                (cur_fwd * air_keep, cur_lat * air_keep)
            };
            lin_vel[0] = cy * new_fwd - sy * new_lat;
            lin_vel[1] = sy * new_fwd + cy * new_lat;

            let spd_norm = (new_fwd.abs() / SCORPION_MAX_FWD_TICK).clamp(0.0, 1.0);
            let turn_norm = (v.tread_turn.abs() / SCORPION_MAX_FWD_TICK).clamp(0.0, 1.0);
            let target_rpm = (0.22 + spd_norm * 0.62 + turn_norm * 0.16).clamp(0.22, 0.96);
            v.engine_rpm += (target_rpm - v.engine_rpm) * 0.15;

            // Primary Fire (`[R]`): 90mm M512 Main Tank Shell (105 ticks = 3.5s Halo CE reload)!
            if cv.fire && v.boost_cooldown == 0 && self.ensure_vehicle_proj_capacity(proj_slot_cap, 1) {
                v.boost_cooldown = 105;
                let (tsy, tcy) = sim_sin_cos(v.turret_yaw);
                let (tsp, tcp) = sim_sin_cos(v.turret_pitch);
                let dir = [tcy * tcp, tsy * tcp, tsp];
                let pivot = v.local_to_world([-0.70, 0.0, 1.25]);
                let muzzle = [
                    pivot[0] + dir[0] * 1.85,
                    pivot[1] + dir[1] * 1.85,
                    pivot[2] + dir[2] * 1.85,
                ];
                if !self.raycast_all_blocked_ignoring_vehicle(pivot, dir, 1.88, col, Some(vi)) {
                    let _ = self.spawn_projectile(
                        ProjectileKind::Rocket,
                        di as u16,
                        muzzle,
                        [dir[0] * 26.0, dir[1] * 26.0, dir[2] * 26.0],
                        240,
                    );
                }
                self.audio_queue.push_3d(pack_format::SoundId::ScorpionCannon, muzzle, 1.0);
                self.spawn_particle(muzzle, [dir[0] * 2.5, dir[1] * 2.5, 0.55], 0xF058_B8FF, 0.34, 8);
                self.spawn_particle(muzzle, [dir[0] * 1.2, dir[1] * 1.2, 0.95], 0xB898_A4B0, 0.42, 16);
                if di == self.player_index {
                    self.hs_vm.add_explosion_shake(0.32);
                }
                self.emit_sound(muzzle, 34.0, self.bipeds[di].team);
            }

            // Secondary Fire (`[L]` / `throw_grenade`): Coaxial 7.62mm Machine Gun (usable while reloading!)
            if cv.throw_grenade && v.fire_cooldown == 0 && self.ensure_vehicle_proj_capacity(proj_slot_cap, 1) {
                v.fire_cooldown = 4;
                v.fire_seq = v.fire_seq.wrapping_add(1) & 15;
                let (tsy, tcy) = sim_sin_cos(v.turret_yaw);
                let (tsp, tcp) = sim_sin_cos(v.turret_pitch);
                let dir = [tcy * tcp, tsy * tcp, tsp];
                let tright = [tsy, -tcy, 0.0];
                let pivot = v.local_to_world([-0.70, 0.0, 1.21]);
                let muzzle = [
                    pivot[0] + dir[0] * 1.15 + tright[0] * 0.22,
                    pivot[1] + dir[1] * 1.15 + tright[1] * 0.22,
                    pivot[2] + dir[2] * 1.15,
                ];
                if !self.raycast_all_blocked_ignoring_vehicle(pivot, dir, 1.18, col, Some(vi)) {
                    let _ = self.spawn_projectile(
                        ProjectileKind::Bullet,
                        di as u16,
                        muzzle,
                        [dir[0] * 18.5, dir[1] * 18.5, dir[2] * 18.5],
                        42,
                    );
                }
                self.audio_queue.push_3d(pack_format::SoundId::WarthogChaingun, muzzle, 0.88);
                self.spawn_particle(muzzle, [0.0, 0.0, 0.12], 0xE040_D0FF, 0.06, 2);
                self.emit_sound(muzzle, 16.0, self.bipeds[di].team);
            }
        } else {
            blam_speed_seek(
                &mut v.drive_speed,
                SCORPION_MAX_FWD_TICK,
                SCORPION_MAX_REV_TICK,
                SCORPION_ACCEL_TICK,
                SCORPION_DECEL_TICK,
                0.0,
                1.0,
            );
            blam_speed_seek(
                &mut v.tread_turn,
                SCORPION_MAX_FWD_TICK,
                SCORPION_MAX_FWD_TICK,
                SCORPION_ACCEL_TICK,
                SCORPION_DECEL_TICK,
                0.0,
                1.0,
            );
            v.ang_vel[2] *= 0.78;
            v.yaw = wrap_angle(v.yaw + v.ang_vel[2]);
            let drag = if v.on_ground || col.tris.is_empty() { 0.80 } else { 1.0 - SCORPION_AIR_FRICTION };
            lin_vel[0] *= drag;
            lin_vel[1] *= drag;
            v.engine_rpm = (v.engine_rpm - 0.05).max(0.0);
        }

        v.vel[0] = lin_vel[0] * 30.0;
        v.vel[1] = lin_vel[1] * 30.0;

        // 4-corner heavy tread terrain slope conforming & heavy suspension damping (never flips casually!)
        let (sy, cy) = sim_sin_cos(v.yaw);
        let fwd_xy = [cy, sy, 0.0];
        let left_xy = [-sy, cy, 0.0];
        let corners = [
            [1.05f32, 0.72f32],
            [1.05, -0.72],
            [-1.05, 0.72],
            [-1.05, -0.72],
        ];
        let mut hz = [v.pos[2]; 4];
        let mut hits = 0u8;
        let mut avg_n = [0.0f32, 0.0, 0.0];
        for (ci, [lx, ly]) in corners.iter().enumerate() {
            let px = v.pos[0] + fwd_xy[0] * lx + left_xy[0] * ly;
            let py = v.pos[1] + fwd_xy[1] * lx + left_xy[1] * ly;
            if let Some(gh) = raycast_world([px, py, v.pos[2] + 1.6], [0.0, 0.0, -1.0], 3.8, col) {
                hz[ci] = gh.point[2];
                avg_n[0] += gh.normal[0];
                avg_n[1] += gh.normal[1];
                avg_n[2] += gh.normal[2];
                hits += 1;
            }
        }
        if hits >= 2 {
            let target_z = (hz[0] + hz[1] + hz[2] + hz[3]) * 0.25;
            let dz = target_z - v.pos[2];
            if dz > -0.85 {
                v.pos[2] += dz.clamp(-0.16, 0.20);
                v.vel[2] = 0.0;
                v.on_ground = true;
            } else {
                v.vel[2] += GRAVITY * DT;
                v.on_ground = false;
            }
            let target_up = norm3(
                [avg_n[0] * 0.55, avg_n[1] * 0.55, avg_n[2].max(0.8)],
                [0.0, 0.0, 1.0],
            );
            // Heavier 20-ton suspension damping (`0.11`) so hull pitch/roll settles smoothly over terrain
            v.up = norm3(
                [
                    v.up[0] + (target_up[0] - v.up[0]) * 0.11,
                    v.up[1] + (target_up[1] - v.up[1]) * 0.11,
                    v.up[2] + (target_up[2] - v.up[2]) * 0.11,
                ],
                [0.0, 0.0, 1.0],
            );
        } else {
            v.vel[2] += GRAVITY * DT;
            v.on_ground = false;
            v.up = norm3([v.up[0] * 0.94, v.up[1] * 0.94, v.up[2] + 0.06], [0.0, 0.0, 1.0]);
        }
        let dot_fu = dot3(fwd_xy, v.up);
        v.forward = norm3(
            [
                fwd_xy[0] - v.up[0] * dot_fu,
                fwd_xy[1] - v.up[1] * dot_fu,
                fwd_xy[2] - v.up[2] * dot_fu,
            ],
            fwd_xy,
        );
        let left = cross3(v.up, v.forward);
        let f_xy = sqrtf_approx(v.forward[0] * v.forward[0] + v.forward[1] * v.forward[1]).max(1e-4);
        v.pitch = lib_atan2(v.forward[2], f_xy);
        v.roll = lib_atan2(-left[2], v.up[2]);

        let next_pos = [
            v.pos[0] + v.vel[0] * DT,
            v.pos[1] + v.vel[1] * DT,
            v.pos[2] + v.vel[2] * DT,
        ];
        if !col.tris.is_empty() {
            let res = resolve_biped_collision_world(next_pos, v.vel, 1.15, 1.15, 2, col);
            v.pos[0] = res.pos[0];
            v.pos[1] = res.pos[1];
            if !v.on_ground {
                v.pos[2] = res.pos[2];
                v.vel[2] = res.vel[2];
            }
            v.vel[0] = res.vel[0];
            v.vel[1] = res.vel[1];
        } else {
            v.pos = next_pos;
            if v.pos[2] < 0.0 {
                v.pos[2] = 0.0;
                v.vel[2] = 0.0;
                v.on_ground = true;
            }
        }

        // Heavy Scorpion tread crush splatter! (Crushes enemies even at slow rolling speeds > 1.35 wu/s)
        let spd = sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
        if spd > 1.35 {
            let drv = (v.seats[0] >= 0 && (v.seats[0] as usize) < MAX_BIPEDS)
                .then_some(v.seats[0] as usize);
            let drv_team = drv.map(|d| self.bipeds[d].team);
            for bi in 0..MAX_BIPEDS {
                if !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
                    continue;
                }
                if let Some(dt) = drv_team {
                    if self.bipeds[bi].team == dt && !self.allows_mp_friendly_fire() {
                        continue;
                    }
                }
                let dx = self.bipeds[bi].pos[0] - v.pos[0];
                let dy = self.bipeds[bi].pos[1] - v.pos[1];
                let dz = self.bipeds[bi].pos[2] - v.pos[2];
                if dx * dx + dy * dy + dz * dz < 1.55 * 1.55 {
                    let was_alive = self.bipeds[bi].health > 0.0;
                    self.bipeds[bi].apply_damage(200.0);
                    if was_alive && self.bipeds[bi].health <= 0.0 {
                        let killer = drv.unwrap_or(self.player_index);
                        self.bipeds[bi].last_hit_flags |= halo_net::play::KILL_FLAG_SPLATTER;
                        self.launch_explosive_death(bi, v.pos, 0.65, 0.90);
                        self.record_kill_and_blood(killer, bi, col);
                        self.audio_queue.push_3d(pack_format::SoundId::WarthogImpact, v.pos, 0.95);
                    }
                }
            }
        }
        self.vehicles[vi] = v;
    }

    /// Step 6.16: Scripted Pelican / Covenant Dropship waypoint flight & troop unload!
    fn step_dropship(&mut self, vi: usize) {
        let mut v = self.vehicles[vi];
        if !v.has_waypoint {
            return;
        }
        let dx = v.waypoint[0] - v.pos[0];
        let dy = v.waypoint[1] - v.pos[1];
        let dz = v.waypoint[2] - v.pos[2];
        let dist = sqrtf_approx(dx * dx + dy * dy + dz * dz);
        if dist > 0.6 {
            let spd = dist.min(3.5);
            v.vel = [(dx / dist) * spd, (dy / dist) * spd, (dz / dist) * spd];
            v.pos = [v.pos[0] + v.vel[0] * DT, v.pos[1] + v.vel[1] * DT, v.pos[2] + v.vel[2] * DT];
            v.yaw = lib_atan2(dy, dx);
        } else {
            v.vel = [0.0; 3];
            if !v.unloaded_troops {
                v.unloaded_troops = true;
                let (ak, tm, wk) = if v.kind == VehicleKind::Pelican {
                    (0, TEAM_HUMAN, 0)
                } else {
                    (2, TEAM_COVENANT, 2)
                };
                let _ = self.spawn_ai_actor(ak, tm, wk, [v.pos[0], v.pos[1], v.pos[2] - 1.5], v.yaw, 0, 0);
            }
        }
        self.vehicles[vi] = v;
    }
}
