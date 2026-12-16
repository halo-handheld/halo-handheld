//! Phase 6 Vehicles (`#![no_std]`, zero `alloc`, zero `f64` in hot loops):
//! - Warthog (4-wheel suspension ground clamp, camera-steered driving, handbrake slide, roadkill,
//!   3 seats: Driver / Gunner LAAG Chaingun / Passenger, AI Marine gunner auto-board & shoot)
//! - Banshee (3D flight, thrust, boost, twin plasma cannons, AI patrol flight)
//! - Pelican & Covenant Spirit Dropships (scripted flight waypoints & troop unload)

use crate::ai::{TEAM_COVENANT, TEAM_HUMAN};
use crate::collision::{raycast_world, resolve_biped_collision_world, CollisionWorld};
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
    };

    pub fn model_id(&self) -> u8 {
        match self.kind {
            VehicleKind::Warthog => 6,
            VehicleKind::Banshee => 7,
            VehicleKind::Pelican => 8,
            VehicleKind::CovenantDropship => 9,
            VehicleKind::Ghost => 16,
        }
    }

    pub fn max_seats(&self) -> usize {
        match self.kind {
            VehicleKind::Warthog => 3,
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
            VehicleKind::Pelican => ([-0.28, 0.0, 1.57], [5.30, 3.84, 1.67]),
            VehicleKind::CovenantDropship => ([0.07, 0.0, 1.94], [4.57, 2.95, 1.73]),
        }
    }

    pub fn speed_wu(&self) -> f32 {
        sqrtf_approx(self.vel[0] * self.vel[0] + self.vel[1] * self.vel[1] + self.vel[2] * self.vel[2])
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
                    VehicleKind::Warthog | VehicleKind::Pelican => TEAM_HUMAN,
                    VehicleKind::Banshee | VehicleKind::CovenantDropship | VehicleKind::Ghost => TEAM_COVENANT,
                };
                nv.pos = pos;
                nv.yaw = yaw;
                nv.turret_yaw = yaw;
                nv.hover_center = pos;
                nv.health = match kind {
                    VehicleKind::Warthog => 350.0,
                    VehicleKind::Banshee => 220.0,
                    _ => 600.0,
                };
                *v = nv;
                return Ok(i);
            }
        }
        Err(crate::PoolFull)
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

    /// True if biped `bi` is on foot within enter radius (`2.4 wu`) of a drivable vehicle (Warthog/Ghost/Banshee).
    pub fn near_enterable_vehicle(&self, bi: usize) -> bool {
        if bi >= MAX_BIPEDS || !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
            return false;
        }
        let bpos = self.bipeds[bi].pos;
        for v in &self.vehicles {
            if !v.active || v.kind == VehicleKind::Pelican || v.kind == VehicleKind::CovenantDropship {
                continue;
            }
            let dx = v.pos[0] - bpos[0];
            let dy = v.pos[1] - bpos[1];
            let dz = v.pos[2] - bpos[2];
            if dx * dx + dy * dy + dz * dz <= 2.4 * 2.4 {
                return true;
            }
        }
        false
    }

    /// Enter the nearest active vehicle within `2.4 wu` (~7.3 m) into the first open seat.
    pub fn enter_nearest_vehicle(&mut self, bi: usize) -> bool {
        if self.biped_vehicle(bi).is_some() {
            return false;
        }
        let bpos = self.bipeds[bi].pos;
        let mut best: Option<(usize, f32)> = None;
        for (vi, v) in self.vehicles.iter().enumerate() {
            if !v.active || v.kind == VehicleKind::Pelican || v.kind == VehicleKind::CovenantDropship {
                continue;
            }
            let dx = v.pos[0] - bpos[0];
            let dy = v.pos[1] - bpos[1];
            let dz = v.pos[2] - bpos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 <= 2.4 * 2.4 && best.map_or(true, |(_, bd)| d2 < bd) {
                best = Some((vi, d2));
            }
        }
        if let Some((vi, _)) = best {
            let max_s = self.vehicles[vi].max_seats();
            let pref: [usize; 3] = if self.vehicles[vi].kind == VehicleKind::Warthog {
                let v = self.vehicles[vi];
                let (sy, cy) = sim_sin_cos(v.yaw);
                let rx = bpos[0] - v.pos[0];
                let ry = bpos[1] - v.pos[1];
                let fwd_d = rx * cy + ry * sy;
                let right_d = rx * sy - ry * cy;
                if v.seats[0] >= 0 && fwd_d < -0.55 {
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

    /// Exit current vehicle cleanly to its left side (`1.4 wu` offset).
    pub fn exit_vehicle(&mut self, bi: usize) -> bool {
        let Some((vi, seat)) = self.biped_vehicle(bi) else {
            return false;
        };
        let (vpos, vyaw, vvel, vkind) = {
            let v = &mut self.vehicles[vi];
            v.seats[seat as usize] = -1;
            (v.pos, v.yaw, v.vel, v.kind)
        };
        if seat == SeatRole::Driver && vkind == VehicleKind::Warthog {
            self.audio_queue.push_3d(pack_format::SoundId::WarthogExit, vpos, 0.85);
        }
        let (sy, cy) = sim_sin_cos(vyaw);
        self.bipeds[bi].pos = [vpos[0] - sy * 1.35, vpos[1] + cy * 1.35, vpos[2] + 0.25];
        self.bipeds[bi].vel = [vvel[0] * 0.3, vvel[1] * 0.3, 0.5];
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

        // Handle player enter/exit (Reload/Use tap) and Warthog seat cycling (Switch Weapon tap)
        let in_veh = self.biped_vehicle(pi);
        if cv.use_action || cv.reload {
            if in_veh.is_some() {
                self.exit_vehicle(pi);
            } else if self.enter_nearest_vehicle(pi) {
                // Entered vehicle!
            }
        } else if cv.change_weapon && in_veh.is_some() {
            self.cycle_vehicle_seat(pi);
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
            // Check dead/invalid occupants in any seat and eject immediately!
            for s in 0..3 {
                let occ = self.vehicles[vi].seats[s];
                if occ >= 0 {
                    let oi = occ as usize;
                    if oi >= MAX_BIPEDS || !self.bipeds[oi].active || self.bipeds[oi].health <= 0.0 {
                        self.vehicles[vi].seats[s] = -1;
                    }
                }
            }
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
            if is_mp && self.script_vm.mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID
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
                self.exit_vehicle(pass as usize);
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
                    self.exit_vehicle(gi);
                }
            }
        }

        for vi in 0..MAX_VEHICLES {
            if !self.vehicles[vi].active {
                continue;
            }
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

            // Update player look angles while inside vehicle
            if player_driving || player_gunning || self.vehicles[vi].seats[2] == pi as i16 {
                let pb = &mut self.bipeds[pi];
                pb.yaw += cv.look_yaw * 0.068;
                pb.pitch = (pb.pitch + cv.look_pitch * 0.055).clamp(-1.05, 1.05);
            }

            match kind {
                VehicleKind::Warthog => {
                    self.step_warthog(vi, player_driving, cv, col);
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
                                let dx = tb.pos[0] - vpos[0];
                                let dy = tb.pos[1] - vpos[1];
                                let dz = tb.pos[2] - vpos[2];
                                let d2 = dx * dx + dy * dy + dz * dz;
                                if d2 < gun_r * gun_r && best_t.map_or(true, |(_, bd)| d2 < bd) {
                                    best_t = Some((ti, d2));
                                }
                            }
                            if let Some((ti, d2)) = best_t {
                                let tpos = self.bipeds[ti].eye_pos();
                                let muzzle_z = vpos[2] + 0.85;
                                let dx = tpos[0] - vpos[0];
                                let dy = tpos[1] - vpos[1];
                                let dz = tpos[2] - muzzle_z;
                                let dist = sqrtf_approx(d2).max(0.1);
                                let want_ty = lib_atan2(dy, dx);
                                let want_tp = (dz / dist).clamp(-0.6, 0.7);
                                let max_slew = if is_mp { 0.085f32 } else { 0.14f32 };
                                let dyaw = wrap_angle(want_ty - self.vehicles[vi].turret_yaw);
                                let cur_ty = wrap_angle(self.vehicles[vi].turret_yaw + dyaw.clamp(-max_slew, max_slew));
                                let dpitch = want_tp - self.vehicles[vi].turret_pitch;
                                let cur_tp = (self.vehicles[vi].turret_pitch + dpitch.clamp(-0.07, 0.07)).clamp(-0.6, 0.7);
                                self.vehicles[vi].turret_yaw = cur_ty;
                                self.vehicles[vi].turret_pitch = cur_tp;
                                let g_orig = [vpos[0], vpos[1], muzzle_z];
                                let g_len = sqrtf_approx(dx * dx + dy * dy + dz * dz).max(0.1);
                                let g_dir = [dx / g_len, dy / g_len, dz / g_len];
                                let g_blocked = self.raycast_all_blocked_ignoring_vehicle(
                                    g_orig,
                                    g_dir,
                                    (g_len - 0.35).max(0.1),
                                    col,
                                    Some(vi),
                                );
                                if !g_blocked && dyaw.abs() < 0.22 && self.vehicles[vi].fire_cooldown == 0 {
                                    let spread = if is_mp {
                                        if self.vehicles[vi].seats[0] == pi as i16 { 0.075f32 } else { 0.125f32 }
                                    } else {
                                        0.045f32
                                    };
                                    let jx = (self.next_rand_f32() * 2.0 - 1.0) * spread;
                                    let jy = (self.next_rand_f32() * 2.0 - 1.0) * (spread * 0.65);
                                    self.fire_warthog_chaingun(vi, gi, cur_ty + jx, (cur_tp + jy).clamp(-0.6, 0.7), col);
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
                    self.step_banshee(vi, player_driving, cv, col);
                }
                VehicleKind::Ghost => {
                    self.step_ghost(vi, player_driving, cv, col);
                }
                VehicleKind::Pelican | VehicleKind::CovenantDropship => {
                    self.step_dropship(vi);
                }
            }

            // Lock seated bipeds to exact Halo CE vehicle seat anchors!
            let vpos = self.vehicles[vi].pos;
            let vyaw = self.vehicles[vi].yaw;
            let (sy, cy) = sim_sin_cos(vyaw);
            let seat_offsets: [[f32; 3]; 3] = match kind {
                VehicleKind::Ghost => [
                    [-0.28 * cy, -0.28 * sy, 0.28],
                    [0.0, 0.0, 0.28],
                    [0.0, 0.0, 0.28],
                ],
                _ => [
                    // Warthog Driver (front-left), Gunner (rear turret), Passenger (front-right)
                    [0.18 * cy - 0.30 * sy, 0.18 * sy + 0.30 * cy, 0.28],
                    [-0.68 * cy, -0.68 * sy, 0.52],
                    [0.18 * cy + 0.30 * sy, 0.18 * sy - 0.30 * cy, 0.28],
                ],
            };
            for s in 0..3 {
                let bi = self.vehicles[vi].seats[s];
                if bi >= 0 && (bi as usize) < MAX_BIPEDS {
                    let b = &mut self.bipeds[bi as usize];
                    b.pos = [
                        vpos[0] + seat_offsets[s][0],
                        vpos[1] + seat_offsets[s][1],
                        vpos[2] + seat_offsets[s][2],
                    ];
                    b.vel = self.vehicles[vi].vel;
                    b.on_ground = true;
                    if s == 0 && bi as usize != pi {
                        b.yaw = vyaw;
                    }
                }
            }
        }
    }

    fn step_warthog(
        &mut self,
        vi: usize,
        player_driving: bool,
        cv: ControlValues,
        col: CollisionWorld<'_>,
    ) {
        let mut v = self.vehicles[vi];
        v.skid_sound_cd = v.skid_sound_cd.saturating_sub(1);
        v.impact_sound_cd = v.impact_sound_cd.saturating_sub(1);
        let was_on_ground = v.on_ground;
        let prev_vz = v.vel[2];

        let (sy, cy) = sim_sin_cos(v.yaw);
        let fwd = [cy, sy];
        let right = [sy, -cy];

        let ai_drv = if !player_driving && v.seats[0] >= 0 && (v.seats[0] as usize) < MAX_BIPEDS {
            Some(v.seats[0] as usize)
        } else {
            None
        };
        let mut throttle = 0.0f32;
        let mut handbrake = false;
        let mut steer_turn = 0.0f32;
        let mut ai_wants_exit = false;

        if player_driving {
            throttle = cv.move_forward;
            handbrake = cv.jump;
            // Classic Halo CE Warthog steering: steers smoothly toward camera look yaw!
            let want_yaw = self.bipeds[self.player_index].yaw;
            let diff = wrap_angle(want_yaw - v.yaw);
            let steer_rate = if handbrake { 0.115 } else { 0.068 };
            let fwd_speed = v.vel[0] * fwd[0] + v.vel[1] * fwd[1];
            let steer_dir = if fwd_speed < -0.3 { -1.0 } else { 1.0 };
            if throttle.abs() > 0.05 || fwd_speed.abs() > 0.25 {
                let d_yaw = diff.clamp(-steer_rate, steer_rate) * steer_dir;
                v.yaw = wrap_angle(v.yaw + d_yaw);
                steer_turn = d_yaw;
            }
        } else if let Some(di) = ai_drv {
            // Autonomous MP AI Warthog driver: orbits/rushes enemies, dodges rocks/walls via 3 feelers, reverses if stuck!
            let dteam = self.bipeds[di].team;
            let has_gunner = v.seats[1] >= 0;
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
                    // Circle-strafe around enemy so the turret gunner gets clean broadside shots!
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
            // Keep AI Blood Gulch Warthogs safely inside the valley floor (never wander off finite floors/cliffs!)
            let goal = if self.script_vm.mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
                [goal[0].clamp(36.0, 106.0), goal[1].clamp(-164.0, -74.0), goal[2]]
            } else {
                goal
            };
            let mut want_yaw = lib_atan2(goal[1] - v.pos[1], goal[0] - v.pos[0]);
            if self.script_vm.mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID
                && (v.pos[0] < 36.0 || v.pos[0] > 106.0 || v.pos[1] < -164.0 || v.pos[1] > -74.0)
            {
                want_yaw = lib_atan2(-120.0 - v.pos[1], 68.0 - v.pos[0]);
            }
            if !col.tris.is_empty() {
                let orig = [v.pos[0], v.pos[1], v.pos[2] + 0.55];
                let hit_c = raycast_world(orig, [cy, sy, 0.0], 5.2, col);
                // Cliff / edge-of-world guard: probe ground 4.2 wu ahead!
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
                throttle = -0.80;
                let d_yaw = 0.065 * if (di & 1) == 0 { 1.0 } else { -1.0 };
                v.yaw = wrap_angle(v.yaw + d_yaw);
                steer_turn = d_yaw;
            } else {
                let diff = wrap_angle(want_yaw - v.yaw);
                let d_yaw = diff.clamp(-0.062, 0.062);
                v.yaw = wrap_angle(v.yaw + d_yaw);
                steer_turn = d_yaw;
                throttle = if diff.abs() > 1.35 { 0.45 } else { 0.88 };
            }
            v.ai_drive_ticks = v.ai_drive_ticks.saturating_add(1);
            let cur_spd = sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
            if cur_spd < 0.75 {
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
            // AI drivers hop off cleanly after a brief ~9s skirmish pass, when shields break,
            // when arriving near an enemy without a gunner, or when the Warthog takes damage!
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

        let is_driven = player_driving || ai_drv.is_some();
        let mut lat = 0.0f32;
        if is_driven {
            let (sy2, cy2) = sim_sin_cos(v.yaw);
            let fwd2 = [cy2, sy2];
            let right2 = [sy2, -cy2];
            let max_speed = if player_driving { 7.1f32 } else { 4.6f32 }; // Player full 48 mph; AI moderate & dodgeable!
            let accel = if handbrake { 0.0 } else { 11.2 * DT };
            v.vel[0] += fwd2[0] * throttle * accel;
            v.vel[1] += fwd2[1] * throttle * accel;

            // Authentic Halo CE rear-wheel power-slide grip (low lateral damp on handbrake!)
            lat = v.vel[0] * right2[0] + v.vel[1] * right2[1];
            let lat_damp = if handbrake { 0.07 } else { 0.29 };
            v.vel[0] -= right2[0] * lat * lat_damp;
            v.vel[1] -= right2[1] * lat * lat_damp;

            let drag = if handbrake { 0.945 } else { 0.984 };
            v.vel[0] *= drag;
            v.vel[1] *= drag;
            let spd = sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
            if spd > max_speed {
                let s = max_speed / spd;
                v.vel[0] *= s;
                v.vel[1] *= s;
            }

            // Authentic 3-gear Halo CE Warthog RPM curve (`0.18` idle -> `1.0` redline + subtle gear shift sawtooth!)
            let norm_spd = (spd / 7.1).clamp(0.0, 1.0);
            let gear_rpm = if norm_spd < 0.34 {
                0.24 + (norm_spd / 0.34) * 0.56
            } else if norm_spd < 0.68 {
                0.42 + ((norm_spd - 0.34) / 0.34) * 0.46
            } else {
                0.56 + ((norm_spd - 0.68) / 0.32) * 0.44
            };
            let air_rev = if !v.on_ground && throttle.abs() > 0.2 { 0.16 } else { 0.0 };
            let target_rpm = (0.18 + (gear_rpm - 0.18) * (0.45 + 0.55 * throttle.abs()) + air_rev).clamp(0.18, 1.0);
            v.engine_rpm += (target_rpm - v.engine_rpm) * 0.18;
        } else {
            // Parked friction & engine spool-down
            v.vel[0] *= 0.85;
            v.vel[1] *= 0.85;
            v.engine_rpm = (v.engine_rpm - 0.06).max(0.0);
            let _ = right;
        }

        if !v.on_ground {
            v.vel[2] += GRAVITY * DT;
        }

        let pre_spd = sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
        let next_pos = [
            v.pos[0] + v.vel[0] * DT,
            v.pos[1] + v.vel[1] * DT,
            v.pos[2] + v.vel[2] * DT,
        ];
        let mut slope_pitch = 0.0f32;
        let mut slope_roll = 0.0f32;
        if !col.tris.is_empty() {
            let res = resolve_biped_collision_world(next_pos, v.vel, 0.65, 0.85, 2, col);
            v.pos = res.pos;
            v.vel = res.vel;
            v.on_ground = res.on_ground;

            // 4-corner wheel terrain sampling for natural Halo CE hillside pitch AND roll!
            let (sy3, cy3) = sim_sin_cos(v.yaw);
            let f_orig = [v.pos[0] + cy3 * 0.80, v.pos[1] + sy3 * 0.80, v.pos[2] + 0.85];
            let r_orig = [v.pos[0] - cy3 * 0.80, v.pos[1] - sy3 * 0.80, v.pos[2] + 0.85];
            let l_orig = [v.pos[0] - sy3 * 0.56, v.pos[1] + cy3 * 0.56, v.pos[2] + 0.85];
            let ri_orig = [v.pos[0] + sy3 * 0.56, v.pos[1] - cy3 * 0.56, v.pos[2] + 0.85];
            let bsp_only = col.without_props();
            if let (Some(fh), Some(rh)) = (
                raycast_world(f_orig, [0.0, 0.0, -1.0], 2.2, bsp_only),
                raycast_world(r_orig, [0.0, 0.0, -1.0], 2.2, bsp_only),
            ) {
                slope_pitch = ((fh.point[2] - rh.point[2]) / 1.60).clamp(-0.48, 0.48);
            }
            if let (Some(lh), Some(rih)) = (
                raycast_world(l_orig, [0.0, 0.0, -1.0], 2.2, bsp_only),
                raycast_world(ri_orig, [0.0, 0.0, -1.0], 2.2, bsp_only),
            ) {
                slope_roll = ((rih.point[2] - lh.point[2]) / 1.12).clamp(-0.38, 0.38);
            }
        } else {
            v.pos = next_pos;
            if v.pos[2] <= 0.0 {
                v.pos[2] = 0.0;
                if v.vel[2] < 0.0 { v.vel[2] = 0.0; }
                v.on_ground = true;
            }
        }

        // Dynamic car suspension pitch (acceleration squat / braking nose-dive) & cornering body roll lean!
        let accel_squat = if is_driven && v.on_ground { throttle * 0.055 } else { 0.0 };
        let drift_roll = if is_driven && v.on_ground {
            (lat * 0.042 + steer_turn * 1.15).clamp(-0.18, 0.18)
        } else {
            0.0
        };
        v.pitch += ((slope_pitch + accel_squat).clamp(-0.52, 0.52) - v.pitch) * 0.24;
        v.roll += ((slope_roll + drift_roll).clamp(-0.42, 0.42) - v.roll) * 0.22;

        // Car Effect 1: Jump-landing heavy suspension clunk + camera jolt + tire dust!
        if !was_on_ground && v.on_ground && prev_vz < -1.15 {
            let vol = ((-prev_vz - 0.8) * 0.28).clamp(0.42, 0.95);
            self.audio_queue.push_3d(pack_format::SoundId::WarthogSuspension, v.pos, vol);
            v.pitch = (v.pitch - 0.07).clamp(-0.52, 0.52);
            if player_driving || v.seats[1] == self.player_index as i16 || v.seats[2] == self.player_index as i16 {
                self.hs_vm.add_explosion_shake(((-prev_vz) * 0.05).clamp(0.08, 0.26));
            }
            let (sy4, cy4) = sim_sin_cos(v.yaw);
            for side in [-0.56f32, 0.56f32] {
                let dp = [v.pos[0] - cy4 * 0.72 + sy4 * side, v.pos[1] - sy4 * 0.72 - cy4 * side, v.pos[2] + 0.08];
                self.spawn_particle(dp, [sy4 * side * 1.2, -cy4 * side * 1.2, 0.95], 0xB878_B0CC, 0.14, 14);
            }
        }

        // Car Effect 2: Wall / rock collision metallic crash + sparks + camera shake!
        let post_spd = sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
        if pre_spd > 2.6 && (pre_spd - post_spd) > 1.85 && v.impact_sound_cd == 0 {
            v.impact_sound_cd = 14;
            let ivol = ((pre_spd - post_spd) * 0.24).clamp(0.50, 0.96);
            self.audio_queue.push_3d(pack_format::SoundId::WarthogImpact, v.pos, ivol);
            if player_driving || v.seats[1] == self.player_index as i16 || v.seats[2] == self.player_index as i16 {
                self.hs_vm.add_explosion_shake(0.24);
            }
            let (sy4, cy4) = sim_sin_cos(v.yaw);
            let fp = [v.pos[0] + cy4 * 0.95, v.pos[1] + sy4 * 0.95, v.pos[2] + 0.35];
            for k in 0..3 {
                let sgn = (k as f32) - 1.0;
                self.spawn_particle(fp, [-cy4 * 1.6 + sy4 * sgn * 1.2, -sy4 * 1.6 - cy4 * sgn * 1.2, 1.4], 0xF040_B8FF, 0.065, 8);
            }
        }

        // Car Effect 3: Handbrake powerslide / sharp-drift tire skid sound + rear-tire gravel rooster tails!
        let drifting = is_driven && v.on_ground && (lat.abs() > 1.55 || (handbrake && post_spd > 2.2));
        if drifting {
            if v.skid_sound_cd == 0 {
                v.skid_sound_cd = 16;
                let svol = (lat.abs() * 0.22 + 0.35).clamp(0.45, 0.88);
                self.audio_queue.push_3d(pack_format::SoundId::WarthogSkid, v.pos, svol);
            }
            if (self.tick_count & 1) == 0 {
                let (sy4, cy4) = sim_sin_cos(v.yaw);
                for side in [-0.58f32, 0.58f32] {
                    let wp = [v.pos[0] - cy4 * 0.85 + sy4 * side, v.pos[1] - sy4 * 0.85 - cy4 * side, v.pos[2] + 0.06];
                    self.spawn_particle(wp, [-v.vel[0] * 0.28, -v.vel[1] * 0.28, 0.85], 0xC076_AEC8, 0.13, 14);
                }
            }
        } else if is_driven && v.on_ground && post_spd > 2.1 && (self.tick_count & 3) == 0 {
            // Subtle trailing dirt dust behind rear wheels at cruising speed!
            let (sy4, cy4) = sim_sin_cos(v.yaw);
            let side = if (self.tick_count & 4) == 0 { -0.56f32 } else { 0.56f32 };
            let wp = [v.pos[0] - cy4 * 0.88 + sy4 * side, v.pos[1] - sy4 * 0.88 - cy4 * side, v.pos[2] + 0.06];
            self.spawn_particle(wp, [-v.vel[0] * 0.18, -v.vel[1] * 0.18, 0.52], 0x9078_AEC8, 0.105, 11);
        }

        // Roadkill splatter when moving fast (player > 2.8 wu/s, AI > 3.6 wu/s) — never splatters teammates!
        let splat_min_spd = if player_driving { 2.8f32 } else { 3.6f32 };
        if post_spd > splat_min_spd {
            let drv = if v.seats[0] >= 0 && (v.seats[0] as usize) < MAX_BIPEDS {
                Some(v.seats[0] as usize)
            } else {
                None
            };
            let drv_team = drv.map(|d| self.bipeds[d].team);
            for bi in 0..MAX_BIPEDS {
                if !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
                    continue;
                }
                if let Some(dt) = drv_team {
                    if self.bipeds[bi].team == dt {
                        continue; // Don't teamkill teammates!
                    }
                }
                let dx = self.bipeds[bi].pos[0] - v.pos[0];
                let dy = self.bipeds[bi].pos[1] - v.pos[1];
                let dz = self.bipeds[bi].pos[2] - v.pos[2];
                if dx * dx + dy * dy + dz * dz < 1.15 * 1.15 {
                    let was_alive = self.bipeds[bi].health > 0.0;
                    self.bipeds[bi].apply_damage(160.0);
                    if was_alive && self.bipeds[bi].health <= 0.0 {
                        let killer = drv.unwrap_or(self.player_index);
                        self.launch_explosive_death(bi, v.pos, 0.85, 1.15);
                        self.record_kill_and_blood(killer, bi, col);
                        self.audio_queue.push_3d(pack_format::SoundId::WarthogImpact, v.pos, 0.90);
                    }
                    self.spawn_particle(self.bipeds[bi].pos, [0.0, 0.0, 1.5], 0xFF40_40FF, 0.09, 9);
                }
            }
        }

        self.vehicles[vi] = v;
        if ai_wants_exit {
            if let Some(di) = ai_drv {
                self.exit_vehicle(di);
                self.vehicles[vi].ai_drive_ticks = 0;
                self.vehicles[vi].ai_board_cd = 600; // 20s before any AI considers driving this Warthog again!
            }
        }
    }

    fn fire_warthog_chaingun(&mut self, vi: usize, shooter_idx: usize, ty: f32, tp: f32, col: CollisionWorld<'_>) {
        self.vehicles[vi].fire_cooldown = 3; // 600 rpm continuous LAAG bursts
        let (sy, cy) = sim_sin_cos(ty);
        let (sp, cp) = sim_sin_cos(tp);
        let dir = [cy * cp, sy * cp, sp];
        let vpos = self.vehicles[vi].pos;
        let pivot = [vpos[0], vpos[1], vpos[2] + 0.85];
        let muzzle = [pivot[0] + dir[0] * 0.65, pivot[1] + dir[1] * 0.65, pivot[2] + dir[2] * 0.4];
        let vel = [dir[0] * 16.0, dir[1] * 16.0, dir[2] * 16.0];
        if !self.raycast_all_blocked_ignoring_vehicle(pivot, dir, 0.68, col, Some(vi)) {
            let _ = self.spawn_projectile(ProjectileKind::Bullet, shooter_idx as u16, muzzle, vel, 40);
        }
        self.audio_queue.push_3d(pack_format::SoundId::WarthogChaingun, muzzle, 0.95);
        self.spawn_particle(muzzle, [0.0, 0.0, 0.15], 0xE040_D0FF, 0.055, 2);
        self.emit_sound(muzzle, 14.0, TEAM_HUMAN);
    }

    fn step_ghost(
        &mut self,
        vi: usize,
        player_driving: bool,
        cv: ControlValues,
        col: CollisionWorld<'_>,
    ) {
        let mut v = self.vehicles[vi];
        let mut target_pitch = 0.0f32;
        let mut target_roll = 0.0f32;
        if player_driving {
            // Halo CE Ghost: fast omnidirectional hover craft steering smoothly toward camera look yaw!
            let want_yaw = self.bipeds[self.player_index].yaw;
            let diff = wrap_angle(want_yaw - v.yaw);
            v.yaw = wrap_angle(v.yaw + diff.clamp(-0.11, 0.11));
            let (sy, cy) = sim_sin_cos(v.yaw);
            let fwd = [cy, sy];
            let right = [sy, -cy];
            let max_spd = 6.4f32;
            let accel = 13.0 * DT;
            v.vel[0] += (fwd[0] * cv.move_forward + right[0] * cv.move_right * 0.85) * accel;
            v.vel[1] += (fwd[1] * cv.move_forward + right[1] * cv.move_right * 0.85) * accel;
            v.vel[0] *= 0.93;
            v.vel[1] *= 0.93;
            let spd = sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
            if spd > max_spd {
                let s = max_spd / spd;
                v.vel[0] *= s;
                v.vel[1] *= s;
            }
            let target_rpm = (0.24 + (spd / max_spd).clamp(0.0, 1.0) * 0.72).clamp(0.22, 1.0);
            v.engine_rpm += (target_rpm - v.engine_rpm) * 0.20;
            target_pitch = (cv.move_forward * 0.09).clamp(-0.12, 0.12);
            target_roll = (-cv.move_right * 0.18 - diff.clamp(-0.5, 0.5) * 0.35).clamp(-0.28, 0.28);

            // Twin rapid-fire Ghost Plasma Cannons!
            if cv.fire && v.fire_cooldown == 0 {
                v.fire_cooldown = 5;
                let (sp, cp) = sim_sin_cos(self.bipeds[self.player_index].pitch.clamp(-0.45, 0.45));
                let dir = [cy * cp, sy * cp, sp];
                for side in [-0.36f32, 0.36f32] {
                    let m = [
                        v.pos[0] + fwd[0] * 0.78 + right[0] * side,
                        v.pos[1] + fwd[1] * 0.78 + right[1] * side,
                        v.pos[2] + 0.36,
                    ];
                    let gpivot = [v.pos[0] + right[0] * side, v.pos[1] + right[1] * side, v.pos[2] + 0.36];
                    if !self.raycast_all_blocked_ignoring_vehicle(gpivot, dir, 0.80, col, Some(vi)) {
                        let _ = self.spawn_projectile(
                            ProjectileKind::PlasmaBolt,
                            self.player_index as u16,
                            m,
                            [dir[0] * 14.5, dir[1] * 14.5, dir[2] * 14.5],
                            45,
                        );
                    }
                    self.spawn_particle(m, [0.0, 0.0, 0.12], 0xFFFF_E850, 0.06, 2);
                }
                self.audio_queue.push_3d(pack_format::SoundId::PlasmaRifleFire, v.pos, 0.90);
                self.emit_sound(v.pos, 14.0, self.bipeds[self.player_index].team);
            }
        } else {
            v.vel[0] *= 0.86;
            v.vel[1] *= 0.86;
            v.engine_rpm = (v.engine_rpm - 0.05).max(0.0);
        }
        v.pitch += (target_pitch - v.pitch) * 0.18;
        v.roll += (target_roll - v.roll) * 0.18;

        // Smooth hover cushion above terrain (`~0.36 wu` hover height)
        let probe = [v.pos[0], v.pos[1], v.pos[2] + 1.2];
        if let Some(gh) = self.raycast_all(probe, [0.0, 0.0, -1.0], 4.5, col) {
            let want_z = gh.point[2] + 0.36;
            let dz = want_z - v.pos[2];
            v.vel[2] = (v.vel[2] + dz * 24.0 * DT) * 0.78;
            v.on_ground = dz.abs() < 0.55;
        } else {
            v.vel[2] += GRAVITY * DT;
            v.on_ground = false;
        }

        let next_pos = [
            v.pos[0] + v.vel[0] * DT,
            v.pos[1] + v.vel[1] * DT,
            v.pos[2] + v.vel[2] * DT,
        ];
        if !col.tris.is_empty() {
            let res = resolve_biped_collision_world(next_pos, v.vel, 0.72, 0.75, 2, col);
            v.pos[0] = res.pos[0];
            v.pos[1] = res.pos[1];
            v.pos[2] = res.pos[2].max(next_pos[2] - 0.15);
            v.vel[0] = res.vel[0];
            v.vel[1] = res.vel[1];
        } else {
            v.pos = next_pos;
            if v.pos[2] < 0.36 {
                v.pos[2] = 0.36;
                v.vel[2] = 0.0;
                v.on_ground = true;
            }
        }

        // Ghost splatter at high speed!
        let spd = sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
        if spd > 3.6 {
            for bi in 0..MAX_BIPEDS {
                if !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 || self.biped_vehicle(bi).is_some() {
                    continue;
                }
                let dx = self.bipeds[bi].pos[0] - v.pos[0];
                let dy = self.bipeds[bi].pos[1] - v.pos[1];
                let dz = self.bipeds[bi].pos[2] - v.pos[2];
                if dx * dx + dy * dy + dz * dz < 0.95 * 0.95 {
                    let was_alive = self.bipeds[bi].health > 0.0;
                    self.bipeds[bi].apply_damage(150.0);
                    if was_alive && self.bipeds[bi].health <= 0.0 {
                        let drv = if v.seats[0] >= 0 { v.seats[0] as usize } else { self.player_index };
                        self.record_kill_and_blood(drv, bi, col);
                    }
                    self.spawn_particle(self.bipeds[bi].pos, [0.0, 0.0, 1.4], 0xFF40_40FF, 0.08, 8);
                }
            }
        }
        self.vehicles[vi] = v;
    }

    fn step_banshee(
        &mut self,
        vi: usize,
        player_driving: bool,
        cv: ControlValues,
        col: CollisionWorld<'_>,
    ) {
        let mut v = self.vehicles[vi];
        if player_driving {
            let want_yaw = self.bipeds[self.player_index].yaw;
            let want_pitch = self.bipeds[self.player_index].pitch;
            v.yaw = wrap_angle(v.yaw + wrap_angle(want_yaw - v.yaw).clamp(-0.08, 0.08));
            v.pitch += (want_pitch - v.pitch) * 0.15;

            let (sy, cy) = sim_sin_cos(v.yaw);
            let (sp, cp) = sim_sin_cos(v.pitch);
            let dir = [cy * cp, sy * cp, sp];

            let boost = if cv.throw_grenade { 1.45 } else { 1.0 };
            let thrust = (0.35 + cv.move_forward.max(0.0) * 0.65) * 6.5 * boost;
            v.vel[0] += (dir[0] * thrust - v.vel[0]) * 0.15;
            v.vel[1] += (dir[1] * thrust - v.vel[1]) * 0.15;
            v.vel[2] += (dir[2] * thrust - v.vel[2]) * 0.15;

            // Twin Plasma Cannons on fire!
            if cv.fire && v.fire_cooldown == 0 {
                v.fire_cooldown = 5;
                let m = [v.pos[0] + dir[0] * 0.9, v.pos[1] + dir[1] * 0.9, v.pos[2] + dir[2] * 0.9];
                if !self.raycast_all_blocked_ignoring_vehicle(v.pos, dir, 0.92, col, Some(vi)) {
                    let _ = self.spawn_projectile(
                        ProjectileKind::PlasmaBolt,
                        self.player_index as u16,
                        m,
                        [dir[0] * 14.0, dir[1] * 14.0, dir[2] * 14.0],
                        45,
                    );
                }
                self.spawn_particle(m, [0.0, 0.0, 0.1], 0xFFFF_E040, 0.055, 2);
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
            // Parked Banshee rests on ground
            v.vel[0] *= 0.85;
            v.vel[1] *= 0.85;
            if !v.on_ground {
                v.vel[2] += GRAVITY * DT;
            }
        }

        let next_pos = [
            v.pos[0] + v.vel[0] * DT,
            v.pos[1] + v.vel[1] * DT,
            v.pos[2] + v.vel[2] * DT,
        ];
        if !col.tris.is_empty() {
            let res = resolve_biped_collision_world(next_pos, v.vel, 0.75, 0.75, 1, col);
            v.pos = res.pos;
            v.vel = res.vel;
            v.on_ground = res.on_ground;
        } else {
            v.pos = next_pos;
            if v.pos[2] < 0.0 {
                v.pos[2] = 0.0;
                v.on_ground = true;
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
