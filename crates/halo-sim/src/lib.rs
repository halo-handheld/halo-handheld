//! `no_std` Halo CE simulation crate (ZERO `alloc` crate — fixed-size pools only!).
//! Builds identically for both PC (host tests & parity runs) and `mipsel-sony-psp`.
#![no_std]

pub mod collision;
pub mod controls;

use collision::{raycast, resolve_biped_collision_world, CollisionWorld};
use controls::{BindingTable, ControlValues};
use pack_format::{InputTick, PackCollisionTri};
use psp_math::sqrtf_approx;

pub const TICK_HZ: f32 = 30.0;
pub const DT: f32 = 1.0 / TICK_HZ;

// Fixed object pool capacities (total World size stays well under 4 MB budget — Step 2.2)
pub const MAX_BIPEDS: usize = 64;
pub const MAX_PROJECTILES: usize = 128;
pub const MAX_PARTICLES: usize = 256; // PLAN.md particle budget
pub const MAX_DECALS: usize = 32;     // PLAN.md bullet-hole decal budget (Step 3.11)

// Halo CE biped dimensions in Halo world units (1 wu = 3.048 m)
pub const PLAYER_RADIUS: f32 = 0.24;
pub const PLAYER_HEIGHT_STAND: f32 = 0.70;
pub const PLAYER_HEIGHT_CROUCH: f32 = 0.48;
pub const PLAYER_EYE_STAND: f32 = 0.62;
pub const PLAYER_EYE_CROUCH: f32 = 0.38;
pub const PLAYER_WALK_SPEED: f32 = 2.25;
pub const PLAYER_CROUCH_SPEED: f32 = 1.15;
pub const PLAYER_JUMP_VEL: f32 = 2.85;
pub const GRAVITY: f32 = -8.8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolFull;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeaponKind {
    AssaultRifle = 0,
    Pistol = 1,
}

#[derive(Clone, Copy, Debug)]
pub struct WeaponSpec {
    pub kind: WeaponKind,
    pub mag_size: u16,
    pub fire_cooldown_ticks: u8,
    pub reload_ticks: u8,
    pub damage: f32,
    pub range_wu: f32,
    /// Original Halo weapon tag aim-assist cone half-angle (radians).
    pub tag_aim_assist_rad: f32,
    /// Raised PSP single-stick aim-assist cone half-angle (radians, Step 2.9).
    pub psp_aim_assist_rad: f32,
}

pub const WEAPON_AR: WeaponSpec = WeaponSpec {
    kind: WeaponKind::AssaultRifle,
    mag_size: 60,
    fire_cooldown_ticks: 2, // 15 rounds/sec at 30 Hz
    reload_ticks: 45,
    damage: 11.0,
    range_wu: 35.0,
    tag_aim_assist_rad: 0.052, // ~3.0 deg
    psp_aim_assist_rad: 0.095, // ~5.4 deg (Step 2.9 PSP override)
};

pub const WEAPON_PISTOL: WeaponSpec = WeaponSpec {
    kind: WeaponKind::Pistol,
    mag_size: 12,
    fire_cooldown_ticks: 8, // ~3.75 rounds/sec
    reload_ticks: 38,
    damage: 25.0,
    range_wu: 60.0,
    tag_aim_assist_rad: 0.044, // ~2.5 deg
    psp_aim_assist_rad: 0.087, // ~5.0 deg (Step 2.9 PSP override)
};

#[derive(Clone, Copy, Debug)]
pub struct WeaponSlot {
    pub kind: WeaponKind,
    pub mag_ammo: u16,
    pub reserve_ammo: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct Biped {
    pub active: bool,
    pub sleeping: bool,
    pub is_player: bool,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    pub crouching: bool,
    pub health: f32,
    pub shield: f32,
    pub shield_delay_ticks: u16,
    pub grenades: u8,
    pub active_weapon: u8, // 0 or 1
    pub weapons: [WeaponSlot; 2],
    pub fire_cooldown: u8,
    pub reload_timer: u8,
    pub melee_cooldown: u8,
    pub scoped: bool,
    pub flashlight: bool,
    /// ModelId for rendering (`3 = Elite`, `4 = Grunt`, `5 = Marine`).
    pub model_id: u8,
    /// Animation cycle timer (radians) for idle/walk/fire blending (Steps 3.5-3.6).
    pub anim_phase: f32,
    /// Fixed waypoint patrol path (Step 3.7): walks between `patrol_a` and `patrol_b` when `has_patrol`.
    pub has_patrol: bool,
    pub patrol_to_b: bool,
    pub patrol_a: [f32; 3],
    pub patrol_b: [f32; 3],
}

impl Biped {
    pub const EMPTY: Self = Self {
        active: false,
        sleeping: true,
        is_player: false,
        pos: [0.0; 3],
        vel: [0.0; 3],
        yaw: 0.0,
        pitch: 0.0,
        on_ground: false,
        crouching: false,
        health: 75.0,
        shield: 75.0,
        shield_delay_ticks: 0,
        grenades: 4,
        active_weapon: 0,
        weapons: [
            WeaponSlot { kind: WeaponKind::AssaultRifle, mag_ammo: 60, reserve_ammo: 600 },
            WeaponSlot { kind: WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 120 },
        ],
        fire_cooldown: 0,
        reload_timer: 0,
        melee_cooldown: 0,
        scoped: false,
        flashlight: false,
        model_id: 3,
        anim_phase: 0.0,
        has_patrol: false,
        patrol_to_b: true,
        patrol_a: [0.0; 3],
        patrol_b: [0.0; 3],
    };

    pub fn wake(&mut self) {
        self.sleeping = false;
    }

    pub fn current_weapon_spec(&self) -> &'static WeaponSpec {
        match self.weapons[self.active_weapon as usize].kind {
            WeaponKind::AssaultRifle => &WEAPON_AR,
            WeaponKind::Pistol => &WEAPON_PISTOL,
        }
    }

    pub fn eye_pos(&self) -> [f32; 3] {
        let h = if self.crouching { PLAYER_EYE_CROUCH } else { PLAYER_EYE_STAND };
        [self.pos[0], self.pos[1], self.pos[2] + h]
    }

    pub fn apply_damage(&mut self, amount: f32) {
        self.wake();
        self.shield_delay_ticks = 120; // 4s shield recharge delay
        let mut rem = amount;
        if self.shield > 0.0 {
            let absorbed = rem.min(self.shield);
            self.shield -= absorbed;
            rem -= absorbed;
        }
        if rem > 0.0 {
            self.health = (self.health - rem).max(0.0);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectileKind {
    FragGrenade = 0,
    Bullet = 1,
}

#[derive(Clone, Copy, Debug)]
pub struct Projectile {
    pub active: bool,
    pub sleeping: bool,
    pub kind: ProjectileKind,
    pub owner_biped: u16,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub fuse_ticks: u16,
}

impl Projectile {
    pub const EMPTY: Self = Self {
        active: false,
        sleeping: true,
        kind: ProjectileKind::FragGrenade,
        owner_biped: 0,
        pos: [0.0; 3],
        vel: [0.0; 3],
        fuse_ticks: 0,
    };
}

/// Fast `no_std` sin/cos for simulation yaw/pitch.

/// Fast `no_std` atan2 approximation for patrol facing.
fn lib_atan2(y: f32, x: f32) -> f32 {
    if x == 0.0 {
        return if y > 0.0 { core::f32::consts::FRAC_PI_2 } else if y < 0.0 { -core::f32::consts::FRAC_PI_2 } else { 0.0 };
    }
    let abs_y = y.abs() + 1e-10;
    let angle = if x >= 0.0 {
        let r = (x - abs_y) / (x + abs_y);
        0.7853982 - 0.7853982 * r
    } else {
        let r = (x + abs_y) / (abs_y - x);
        2.3561945 - 0.7853982 * r
    };
    if y < 0.0 { -angle } else { angle }
}

pub fn sim_sin_cos(mut x: f32) -> (f32, f32) {
    const PI: f32 = core::f32::consts::PI;
    const TWO_PI: f32 = core::f32::consts::TAU;
    while x > PI {
        x -= TWO_PI;
    }
    while x < -PI {
        x += TWO_PI;
    }
    let b = 4.0 / PI;
    let c = -4.0 / (PI * PI);
    let y = b * x + c * x * x.abs();
    let s = 0.225 * (y * y.abs() - y) + y;
    let mut cx = x + core::f32::consts::FRAC_PI_2;
    if cx > PI {
        cx -= TWO_PI;
    }
    let yc = b * cx + c * cx * cx.abs();
    let co = 0.225 * (yc * yc.abs() - yc) + yc;
    (s, co)
}


#[derive(Clone, Copy, Debug)]
pub struct Particle {
    pub active: bool,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub color_abgr: u32,
    pub size: f32,
    pub ttl_ticks: u8,
}

impl Particle {
    pub const EMPTY: Self = Self {
        active: false,
        pos: [0.0; 3],
        vel: [0.0; 3],
        color_abgr: 0xFFFF_FFFF,
        size: 0.12,
        ttl_ticks: 0,
    };
}


#[derive(Clone, Copy, Debug)]
pub struct Decal {
    pub active: bool,
    pub id: u32,
    pub pos: [f32; 3],
    pub normal: [f32; 3],
}

impl Decal {
    pub const EMPTY: Self = Self {
        active: false,
        id: 0,
        pos: [0.0; 3],
        normal: [0.0, 0.0, 1.0],
    };
}

pub struct World {
    pub tick_count: u32,
    pub sleeping_enabled: bool,
    pub psp_aim_assist_override: bool,
    pub controls: BindingTable,
    pub player_index: usize,
    pub bipeds: [Biped; MAX_BIPEDS],
    pub projectiles: [Projectile; MAX_PROJECTILES],
    pub particles: [Particle; MAX_PARTICLES],
    pub particle_cursor: usize,
    pub decals: [Decal; MAX_DECALS],
    pub decal_cursor: usize,
    pub next_decal_id: u32,
    pub last_shot_hit: bool,
    pub aim_assist_active: bool,
}

impl World {
    pub fn new(spawn_pos: [f32; 3], spawn_facing: f32) -> Self {
        let mut w = Self {
            tick_count: 0,
            sleeping_enabled: true,
            psp_aim_assist_override: true,
            controls: BindingTable::stick_aims_preset(),
            player_index: 0,
            bipeds: [Biped::EMPTY; MAX_BIPEDS],
            projectiles: [Projectile::EMPTY; MAX_PROJECTILES],
            particles: [Particle::EMPTY; MAX_PARTICLES],
            particle_cursor: 0,
            decals: [Decal::EMPTY; MAX_DECALS],
            decal_cursor: 0,
            next_decal_id: 1,
            last_shot_hit: false,
            aim_assist_active: false,
        };
        let mut player = Biped::EMPTY;
        player.active = true;
        player.sleeping = false;
        player.is_player = true;
        player.pos = spawn_pos;
        player.yaw = spawn_facing;
        w.bipeds[0] = player;
        w
    }

    pub fn spawn_biped(&mut self, pos: [f32; 3], facing: f32) -> Result<usize, PoolFull> {
        for (i, b) in self.bipeds.iter_mut().enumerate() {
            if !b.active {
                let mut nb = Biped::EMPTY;
                nb.active = true;
                nb.sleeping = false;
                nb.pos = pos;
                nb.yaw = facing;
                *b = nb;
                return Ok(i);
            }
        }
        Err(PoolFull)
    }

    pub fn spawn_projectile(
        &mut self,
        kind: ProjectileKind,
        owner_biped: u16,
        pos: [f32; 3],
        vel: [f32; 3],
        fuse_ticks: u16,
    ) -> Result<usize, PoolFull> {
        for (i, p) in self.projectiles.iter_mut().enumerate() {
            if !p.active {
                *p = Projectile {
                    active: true,
                    sleeping: false,
                    kind,
                    owner_biped,
                    pos,
                    vel,
                    fuse_ticks,
                };
                return Ok(i);
            }
        }
        Err(PoolFull)
    }



    /// Add a bullet-hole decal into the 32-slot ring buffer (Step 3.11: evicts oldest when full).
    pub fn add_decal(&mut self, pos: [f32; 3], normal: [f32; 3]) -> u32 {
        let idx = self.decal_cursor % MAX_DECALS;
        self.decal_cursor = self.decal_cursor.wrapping_add(1);
        let id = self.next_decal_id;
        self.next_decal_id = self.next_decal_id.wrapping_add(1);
        self.decals[idx] = Decal { active: true, id, pos, normal };
        id
    }

    pub fn active_decal_count(&self) -> usize {
        self.decals.iter().filter(|d| d.active).count()
    }

    /// Spawn a particle into the fixed 256-slot ring buffer (Step 3.10, never exceeds 256).
    pub fn spawn_particle(&mut self, pos: [f32; 3], vel: [f32; 3], color_abgr: u32, size: f32, ttl_ticks: u8) {
        let idx = self.particle_cursor % MAX_PARTICLES;
        self.particle_cursor = self.particle_cursor.wrapping_add(1);
        self.particles[idx] = Particle {
            active: true,
            pos,
            vel,
            color_abgr,
            size,
            ttl_ticks,
        };
    }

    /// Spawn a patrolling Covenant character (Step 3.4 & 3.7).
    pub fn spawn_enemy(
        &mut self,
        model_id: u8,
        pos: [f32; 3],
        facing: f32,
        patrol_b: Option<[f32; 3]>,
    ) -> Result<usize, PoolFull> {
        let idx = self.spawn_biped(pos, facing)?;
        let b = &mut self.bipeds[idx];
        b.model_id = model_id;
        b.anim_phase = (idx as f32) * 0.7;
        if let Some(pb) = patrol_b {
            b.has_patrol = true;
            b.patrol_a = pos;
            b.patrol_b = pb;
            b.patrol_to_b = true;
        }
        Ok(idx)
    }

    /// Phase 3 Step 3.4/3.12: Place 20 animated Covenant enemies (10 Elites + 10 Grunts)
    /// across Cryo Bay & connecting corridors of *The Pillar of Autumn* (`a10a`).
    pub fn spawn_pillar_of_autumn_20_enemies(&mut self) {
        // Coordinates inside `a10a` Cryo Bay & adjacent hallway (`x in [-53..-48], y in [-4..4], z = 0.0`)
        for i in 0..20usize {
            let row = (i / 5) as f32;
            let col = (i % 5) as f32;
            let x = -52.8 + row * 1.15;
            let y = -2.4 + col * 1.20;
            let pos = [x, y, 0.05];
            let pb = if (i % 2) == 0 {
                Some([x + 0.85, y + 0.55, 0.05])
            } else {
                None
            };
            let model_id = if (i % 2) == 0 { 3 } else { 4 }; // 3=Elite, 4=Grunt
            let _ = self.spawn_enemy(model_id, pos, core::f32::consts::PI, pb);
        }
    }

    pub fn player(&self) -> &Biped {
        &self.bipeds[self.player_index]
    }

    /// Deterministic 64-bit FNV-1a world state hash over every active biped and projectile (Steps 2.2, 2.5, 2.8).
    pub fn world_state_hash(&self) -> u64 {
        #[inline]
        fn mix(h: &mut u64, bytes: &[u8]) {
            for &b in bytes {
                *h ^= b as u64;
                *h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        #[inline]
        fn mix_f32(h: &mut u64, v: f32) {
            let bits = if v == 0.0 { 0u32 } else { v.to_bits() };
            mix(h, &bits.to_le_bytes());
        }

        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for (i, b) in self.bipeds.iter().enumerate() {
            if !b.active {
                continue;
            }
            mix(&mut h, &(i as u32).to_le_bytes());
            for k in 0..3 { mix_f32(&mut h, b.pos[k]); }
            for k in 0..3 { mix_f32(&mut h, b.vel[k]); }
            mix_f32(&mut h, b.yaw);
            mix_f32(&mut h, b.pitch);
            mix_f32(&mut h, b.health);
            mix_f32(&mut h, b.shield);
            mix(&mut h, &[b.grenades, b.active_weapon, b.on_ground as u8, b.crouching as u8]);
            mix(&mut h, &b.weapons[0].mag_ammo.to_le_bytes());
            mix(&mut h, &b.weapons[1].mag_ammo.to_le_bytes());
        }
        for (i, p) in self.projectiles.iter().enumerate() {
            if !p.active {
                continue;
            }
            mix(&mut h, &(i as u32).to_le_bytes());
            for k in 0..3 { mix_f32(&mut h, p.pos[k]); }
            for k in 0..3 { mix_f32(&mut h, p.vel[k]); }
            mix(&mut h, &p.fuse_ticks.to_le_bytes());
        }
        h
    }

    /// Step the simulation by one 30 Hz tick using raw PSP pad input.
    pub fn tick_pad(&mut self, pad: InputTick, col: CollisionWorld<'_>) {
        let cv = self.controls.update(pad);
        self.tick_controls_world(cv, col);
    }

    /// Convenience wrapper for flat triangle slices (used in unit tests).
    pub fn tick_controls(&mut self, cv: ControlValues, collision_tris: &[PackCollisionTri]) {
        self.tick_controls_world(cv, CollisionWorld::from_flat(collision_tris));
    }

    /// Step the simulation by one 30 Hz tick using normalized `ControlValues` and spatial collision.
    pub fn tick_controls_world(&mut self, cv: ControlValues, col: CollisionWorld<'_>) {
        let collision_tris = col.tris;
        self.last_shot_hit = false;
        self.aim_assist_active = false;

        // 1. Apply player controls to player biped
        let pi = self.player_index;
        if self.bipeds[pi].active {
            let b = &mut self.bipeds[pi];
            b.wake();

            let look_scale = if b.scoped { 0.032 } else { 0.068 };
            b.yaw += cv.look_yaw * look_scale;
            b.pitch = (b.pitch + cv.look_pitch * look_scale * 0.85).clamp(-1.38, 1.38);
            b.crouching = cv.crouch;

            if cv.scope_zoom {
                b.scoped = !b.scoped;
            }
            if cv.flashlight {
                b.flashlight = !b.flashlight;
            }
            if cv.change_weapon {
                b.active_weapon ^= 1;
                b.reload_timer = 0;
            }

            let (sy, cy) = sim_sin_cos(b.yaw);
            let fwd = [cy, sy];
            let right = [sy, -cy];
            let max_speed = if b.crouching { PLAYER_CROUCH_SPEED } else { PLAYER_WALK_SPEED };

            let mut wish_x = fwd[0] * cv.move_forward + right[0] * cv.move_right;
            let mut wish_y = fwd[1] * cv.move_forward + right[1] * cv.move_right;
            let wish_len = sqrtf_approx(wish_x * wish_x + wish_y * wish_y);
            if wish_len > 1.0 {
                wish_x /= wish_len;
                wish_y /= wish_len;
            }

            let accel = if b.on_ground { 0.35 } else { 0.08 };
            let target_vx = wish_x * max_speed;
            let target_vy = wish_y * max_speed;
            b.vel[0] += (target_vx - b.vel[0]) * accel;
            b.vel[1] += (target_vy - b.vel[1]) * accel;

            if cv.jump && b.on_ground {
                b.vel[2] = PLAYER_JUMP_VEL;
                b.on_ground = false;
            }

            // Reload handling
            let spec = b.current_weapon_spec();
            let wslot = &mut b.weapons[b.active_weapon as usize];
            if cv.reload && b.reload_timer == 0 && wslot.mag_ammo < spec.mag_size && wslot.reserve_ammo > 0 {
                b.reload_timer = spec.reload_ticks;
            }
            if b.reload_timer > 0 {
                b.reload_timer -= 1;
                if b.reload_timer == 0 {
                    let needed = spec.mag_size.saturating_sub(wslot.mag_ammo);
                    let take = needed.min(wslot.reserve_ammo);
                    wslot.mag_ammo += take;
                    wslot.reserve_ammo -= take;
                }
            }
            if b.fire_cooldown > 0 {
                b.fire_cooldown -= 1;
            }
            if b.melee_cooldown > 0 {
                b.melee_cooldown -= 1;
            }

            // Step 2.9: Aim assist pull toward nearest non-player biped inside weapon cone
            let eye = b.eye_pos();
            let (sp, cp) = sim_sin_cos(b.pitch);
            let mut aim_dir = [cy * cp, sy * cp, sp];
            let max_angle = if self.psp_aim_assist_override {
                spec.psp_aim_assist_rad
            } else {
                spec.tag_aim_assist_rad
            };
            // cos(angle) ~ 1 - angle^2 / 2
            let min_cos = 1.0 - 0.5 * max_angle * max_angle;
            let mut best_target: Option<(usize, [f32; 3], f32)> = None;
            for (ti, tb) in self.bipeds.iter().enumerate() {
                if ti == pi || !tb.active || tb.health <= 0.0 {
                    continue;
                }
                let tcenter = [tb.pos[0], tb.pos[1], tb.pos[2] + 0.42];
                let dx = tcenter[0] - eye[0];
                let dy = tcenter[1] - eye[1];
                let dz = tcenter[2] - eye[2];
                let dist = sqrtf_approx(dx * dx + dy * dy + dz * dz);
                if dist < 0.1 || dist > spec.range_wu {
                    continue;
                }
                let dir = [dx / dist, dy / dist, dz / dist];
                let d = dir[0] * aim_dir[0] + dir[1] * aim_dir[1] + dir[2] * aim_dir[2];
                if d >= min_cos && best_target.map_or(true, |(_, _, bd)| d > bd) {
                    best_target = Some((ti, dir, d));
                }
            }
            if let Some((_ti, target_dir, _)) = best_target {
                self.aim_assist_active = true;
                // Magnetism pulls shot ray directly onto target inside cone
                aim_dir = target_dir;
            }

            // Step 2.8: Weapon Fire (hitscan raycast against world + bipeds)
            let can_fire = {
                let b = &self.bipeds[pi];
                cv.fire && b.fire_cooldown == 0 && b.reload_timer == 0 && b.weapons[b.active_weapon as usize].mag_ammo > 0
            };
            if can_fire {
                let spec = self.bipeds[pi].current_weapon_spec();
                self.bipeds[pi].weapons[self.bipeds[pi].active_weapon as usize].mag_ammo -= 1;
                self.bipeds[pi].fire_cooldown = spec.fire_cooldown_ticks;

                let world_hit = raycast(eye, aim_dir, spec.range_wu, collision_tris);
                let world_hit_t = world_hit.map(|h| h.t).unwrap_or(spec.range_wu);

                // Check intersection against non-player bipeds (sphere approx radius 0.35 wu)
                let mut hit_biped: Option<(usize, f32)> = None;
                for (ti, tb) in self.bipeds.iter().enumerate() {
                    if ti == pi || !tb.active || tb.health <= 0.0 {
                        continue;
                    }
                    let tc = [tb.pos[0], tb.pos[1], tb.pos[2] + 0.42];
                    let oc = [tc[0] - eye[0], tc[1] - eye[1], tc[2] - eye[2]];
                    let proj = oc[0] * aim_dir[0] + oc[1] * aim_dir[1] + oc[2] * aim_dir[2];
                    if proj <= 0.0 || proj >= world_hit_t {
                        continue;
                    }
                    let perp_sq = (oc[0] * oc[0] + oc[1] * oc[1] + oc[2] * oc[2]) - proj * proj;
                    if perp_sq <= 0.35 * 0.35 && hit_biped.map_or(true, |(_, bt)| proj < bt) {
                        hit_biped = Some((ti, proj));
                    }
                }
                // Muzzle flash particle
                let mpos = [eye[0] + aim_dir[0] * 0.55, eye[1] + aim_dir[1] * 0.55, eye[2] + aim_dir[2] * 0.55 - 0.1];
                self.spawn_particle(mpos, [0.0, 0.0, 0.2], 0xE040_D0FF, 0.12, 3);
                if let Some((ti, hit_t)) = hit_biped {
                    self.bipeds[ti].apply_damage(spec.damage);
                    self.last_shot_hit = true;
                    let hp = [eye[0] + aim_dir[0] * hit_t, eye[1] + aim_dir[1] * hit_t, eye[2] + aim_dir[2] * hit_t];
                    self.spawn_particle(hp, [0.0, 0.0, 0.8], 0xFF80_FF40, 0.14, 8);
                } else if let Some(wh) = world_hit {
                    self.add_decal(wh.point, wh.normal);
                }
            }

            // Step 2.8: Frag Grenade throw (L tap)
            if cv.throw_grenade && self.bipeds[pi].grenades > 0 {
                self.bipeds[pi].grenades -= 1;
                let gpos = [eye[0] + aim_dir[0] * 0.35, eye[1] + aim_dir[1] * 0.35, eye[2] + aim_dir[2] * 0.35];
                let gvel = [
                    aim_dir[0] * 7.5 + self.bipeds[pi].vel[0] * 0.3,
                    aim_dir[1] * 7.5 + self.bipeds[pi].vel[1] * 0.3,
                    aim_dir[2] * 7.5 + 1.5,
                ];
                let _ = self.spawn_projectile(ProjectileKind::FragGrenade, pi as u16, gpos, gvel, 75);
            }

            // Melee hit check (L + R)
            if cv.melee && self.bipeds[pi].melee_cooldown == 0 {
                self.bipeds[pi].melee_cooldown = 18;
                for (ti, tb) in self.bipeds.iter_mut().enumerate() {
                    if ti == pi || !tb.active || tb.health <= 0.0 {
                        continue;
                    }
                    let dx = tb.pos[0] - eye[0];
                    let dy = tb.pos[1] - eye[1];
                    let dz = (tb.pos[2] + 0.42) - eye[2];
                    if dx * dx + dy * dy + dz * dz <= 1.2 * 1.2 {
                        tb.apply_damage(45.0);
                        self.last_shot_hit = true;
                        break;
                    }
                }
            }
        }

        // 2. Integrate active bipeds (respecting Sierra-III sleeping optimization)
        for b in self.bipeds.iter_mut() {
            if !b.active {
                continue;
            }
            if self.sleeping_enabled && b.sleeping {
                continue;
            }
            // Shield recharge
            if b.shield_delay_ticks > 0 {
                b.shield_delay_ticks -= 1;
            } else if b.shield < 75.0 && b.health > 0.0 {
                b.shield = (b.shield + 25.0 * DT).min(75.0);
            }

            let prev_pos = b.pos;
            // Step 3.5-3.7: Patrol waypoint walking & animation phase update for non-player bipeds
            if !b.is_player && b.health > 0.0 {
                if b.has_patrol {
                    let target = if b.patrol_to_b { b.patrol_b } else { b.patrol_a };
                    let dx = target[0] - b.pos[0];
                    let dy = target[1] - b.pos[1];
                    let dist = sqrtf_approx(dx * dx + dy * dy);
                    if dist < 0.25 {
                        b.patrol_to_b = !b.patrol_to_b;
                    } else if dist > 1e-4 {
                        let spd = 1.05f32;
                        b.vel[0] = (dx / dist) * spd;
                        b.vel[1] = (dy / dist) * spd;
                        // Face movement direction (approx atan2 via unit vector)
                        b.yaw = lib_atan2(dy, dx);
                    }
                    b.anim_phase += 0.22;
                } else if !self.sleeping_enabled {
                    b.anim_phase += 0.08;
                }
            }
            if !b.on_ground {
                b.vel[2] += GRAVITY * DT;
            }
            let next_pos = [
                b.pos[0] + b.vel[0] * DT,
                b.pos[1] + b.vel[1] * DT,
                b.pos[2] + b.vel[2] * DT,
            ];
            let h = if b.crouching { PLAYER_HEIGHT_CROUCH } else { PLAYER_HEIGHT_STAND };
            if !collision_tris.is_empty() {
                let passes = if b.is_player { 2 } else { 1 };
                let res = resolve_biped_collision_world(next_pos, b.vel, PLAYER_RADIUS, h, passes, col);
                b.pos = res.pos;
                b.vel = res.vel;
                b.on_ground = res.on_ground;
            } else {
                b.pos = next_pos;
                if b.pos[2] <= 0.0 {
                    b.pos[2] = 0.0;
                    if b.vel[2] < 0.0 { b.vel[2] = 0.0; }
                    b.on_ground = true;
                }
            }

            // Put non-player biped to sleep ONLY when it reached an exact bit-for-bit fixed point
            if self.sleeping_enabled
                && !b.is_player
                && b.on_ground
                && b.shield >= 75.0
                && b.shield_delay_ticks == 0
                && b.pos == prev_pos
                && b.vel == [0.0; 3]
            {
                b.sleeping = true;
            }
        }

        // 3. Integrate active projectiles (grenades bounce off collision geometry & detonate)
        for i in 0..MAX_PROJECTILES {
            if !self.projectiles[i].active {
                continue;
            }
            let mut p = self.projectiles[i];
            p.vel[2] += GRAVITY * DT;
            let step = [p.vel[0] * DT, p.vel[1] * DT, p.vel[2] * DT];
            let step_len = sqrtf_approx(step[0] * step[0] + step[1] * step[1] + step[2] * step[2]);
            if step_len > 1e-5 && !collision_tris.is_empty() {
                let dir = [step[0] / step_len, step[1] / step_len, step[2] / step_len];
                if let Some(hit) = raycast(p.pos, dir, step_len + 0.05, collision_tris) {
                    // Reflect velocity with restitution 0.45
                    let vn = p.vel[0] * hit.normal[0] + p.vel[1] * hit.normal[1] + p.vel[2] * hit.normal[2];
                    p.pos = [
                        hit.point[0] + hit.normal[0] * 0.04,
                        hit.point[1] + hit.normal[1] * 0.04,
                        hit.point[2] + hit.normal[2] * 0.04,
                    ];
                    p.vel[0] = (p.vel[0] - 1.45 * vn * hit.normal[0]) * 0.7;
                    p.vel[1] = (p.vel[1] - 1.45 * vn * hit.normal[1]) * 0.7;
                    p.vel[2] = (p.vel[2] - 1.45 * vn * hit.normal[2]) * 0.7;
                } else {
                    p.pos = [p.pos[0] + step[0], p.pos[1] + step[1], p.pos[2] + step[2]];
                }
            } else {
                p.pos = [p.pos[0] + step[0], p.pos[1] + step[1], p.pos[2] + step[2]];
            }

            if p.fuse_ticks > 0 {
                p.fuse_ticks -= 1;
                self.projectiles[i] = p;
            } else {
                // Detonate: splash damage within 2.5 wu (~7.6 m)
                let blast_r = 2.5f32;
                for b in self.bipeds.iter_mut() {
                    if !b.active || b.health <= 0.0 {
                        continue;
                    }
                    let dx = b.pos[0] - p.pos[0];
                    let dy = b.pos[1] - p.pos[1];
                    let dz = (b.pos[2] + 0.35) - p.pos[2];
                    let d = sqrtf_approx(dx * dx + dy * dy + dz * dz);
                    if d < blast_r {
                        let dmg = 120.0 * (1.0 - d / blast_r);
                        b.apply_damage(dmg);
                    }
                }
                // Grenade detonation particle burst (8 sprites)
                for k in 0..8 {
                    let ang = (k as f32) * (core::f32::consts::TAU / 8.0);
                    let (sa, ca) = sim_sin_cos(ang);
                    self.spawn_particle(p.pos, [ca * 2.5, sa * 2.5, 2.2], 0xFF30_90FF, 0.28, 16);
                }
                self.projectiles[i].active = false;
            }
        }

        // Step 3.10: Update active particles
        for pt in self.particles.iter_mut() {
            if !pt.active { continue; }
            pt.pos[0] += pt.vel[0] * DT;
            pt.pos[1] += pt.vel[1] * DT;
            pt.pos[2] += pt.vel[2] * DT;
            if pt.ttl_ticks > 0 {
                pt.ttl_ticks -= 1;
            } else {
                pt.active = false;
            }
        }
        self.tick_count = self.tick_count.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collision::make_collision_tri;

    #[test]
    fn step_2_2_900_ticks_pool_full_and_sleeping_parity() {
        // Pool size must stay well below 4 MB
        assert!(core::mem::size_of::<World>() < 4 * 1024 * 1024);

        // Pool full returns Err without crash
        let mut w_full = World::new([0.0, 0.0, 0.0], 0.0);
        for i in 1..MAX_BIPEDS {
            assert_eq!(w_full.spawn_biped([i as f32, 0.0, 0.0], 0.0), Ok(i));
        }
        assert_eq!(w_full.spawn_biped([99.0, 0.0, 0.0], 0.0), Err(PoolFull));

        // Sleeping ON vs Sleeping OFF must match world_state_hash at every 30th tick for 900 ticks!
        let floor = [
            make_collision_tri([-50.0, -50.0, 0.0], [50.0, -50.0, 0.0], [50.0, 50.0, 0.0]),
            make_collision_tri([-50.0, -50.0, 0.0], [50.0, 50.0, 0.0], [-50.0, 50.0, 0.0]),
        ];
        let mut w_on = World::new([0.0, 0.0, 0.0], 0.0);
        w_on.sleeping_enabled = true;
        w_on.spawn_biped([5.0, 0.0, 0.0], 0.0).unwrap();

        let mut w_off = World::new([0.0, 0.0, 0.0], 0.0);
        w_off.sleeping_enabled = false;
        w_off.spawn_biped([5.0, 0.0, 0.0], 0.0).unwrap();

        for t in 1..=900 {
            let mut cv = ControlValues::default();
            if t % 60 < 20 { cv.move_forward = 1.0; }
            if t == 120 { cv.jump = true; }
            w_on.tick_controls(cv, &floor);
            w_off.tick_controls(cv, &floor);
            if t % 30 == 0 {
                assert_eq!(
                    w_on.world_state_hash(),
                    w_off.world_state_hash(),
                    "sleeping mismatch at tick {}",
                    t
                );
            }
        }
        assert_eq!(w_on.tick_count, 900);
    }



    #[test]
    fn step_3_11_decal_ring_buffer_caps_at_32_and_evicts_first() {
        let mut w = World::new([0.0; 3], 0.0);
        for i in 0..33u32 {
            w.add_decal([i as f32, 0.0, 0.0], [0.0, 0.0, 1.0]);
        }
        assert_eq!(w.active_decal_count(), 32);
        // Decal id 1 was overwritten by decal id 33
        assert!(!w.decals.iter().any(|d| d.active && d.id == 1));
        assert!(w.decals.iter().any(|d| d.active && d.id == 33));
    }

    #[test]
    fn step_3_7_patrol_biped_reaches_waypoint_without_passing_wall() {
        let geom = [
            make_collision_tri([-20.0, -20.0, 0.0], [20.0, -20.0, 0.0], [20.0, 20.0, 0.0]),
            make_collision_tri([-20.0, -20.0, 0.0], [20.0, 20.0, 0.0], [-20.0, 20.0, 0.0]),
            // Wall at x = 3.0
            make_collision_tri([3.0, -10.0, 0.0], [3.0, -10.0, 4.0], [3.0, 10.0, 4.0]),
            make_collision_tri([3.0, -10.0, 0.0], [3.0, 10.0, 4.0], [3.0, 10.0, 0.0]),
        ];
        let mut w = World::new([-5.0, 0.0, 0.0], 0.0);
        let ei = w.spawn_enemy(3, [0.0, 0.0, 0.0], 0.0, Some([2.0, 0.0, 0.0])).unwrap();
        let mut reached = false;
        for _ in 0..120 {
            w.tick_controls(ControlValues::default(), &geom);
            if (w.bipeds[ei].pos[0] - 2.0).abs() < 0.3 {
                reached = true;
            }
            assert!(w.bipeds[ei].pos[0] <= 3.0 - 0.2, "enemy passed wall!");
        }
        assert!(reached, "patrol enemy never reached waypoint");
    }

    #[test]
    fn step_2_8_and_2_9_firing_damage_and_aim_assist_override() {
        let floor = [
            make_collision_tri([-50.0, -50.0, 0.0], [50.0, -50.0, 0.0], [50.0, 50.0, 0.0]),
            make_collision_tri([-50.0, -50.0, 0.0], [50.0, 50.0, 0.0], [-50.0, 50.0, 0.0]),
        ];

        // Place target 10 wu ahead, offset by 4.0 degrees (0.07 rad):
        // outside AR tag_aim_assist_rad (0.052 rad), inside psp_aim_assist_rad (0.095 rad)!
        let target_pos = [10.0, 0.70, 0.0]; // atan2(0.70, 10.0) = 0.070 rad

        let mut w_orig = World::new([0.0, 0.0, 0.0], 0.0);
        w_orig.psp_aim_assist_override = false;
        let t_orig = w_orig.spawn_biped(target_pos, 0.0).unwrap();

        let mut w_psp = World::new([0.0, 0.0, 0.0], 0.0);
        w_psp.psp_aim_assist_override = true;
        let t_psp = w_psp.spawn_biped(target_pos, 0.0).unwrap();

        let fire_cv = ControlValues { fire: true, ..Default::default() };
        w_orig.tick_controls(fire_cv, &floor);
        w_psp.tick_controls(fire_cv, &floor);

        // Original tag angle does NOT pull onto target at 4 deg; PSP override DOES and deals AR damage!
        assert!(!w_orig.aim_assist_active);
        assert_eq!(w_orig.bipeds[t_orig].shield, 75.0);

        assert!(w_psp.aim_assist_active);
        assert!(w_psp.last_shot_hit);
        assert!((w_psp.bipeds[t_psp].shield - (75.0 - WEAPON_AR.damage)).abs() < 1e-3);
        assert_eq!(w_psp.player().weapons[0].mag_ammo, 59);
    }
}
