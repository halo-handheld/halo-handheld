//! Phase 4 AI & Encounters (`#![no_std]`, zero `alloc`):
//! - Step 4.3: Sight (view cone + grid LOS raycast) & Hearing (gunfire/explosions)
//! - Step 4.4: Pathfinding over cooked `PackNavNode` walkable surfaces & firing positions
//! - Step 4.5: Combat behaviors (Shoot, TakeCover, Flee) for Elites, Grunts, and Marines
//! - Step 4.6: AI ballistic grenade throws via Phase 2 grenade physics
//! - Step 4.7: Distance/visibility tiered scheduler (<=16 @ 30 Hz, <=40 m @ 10 Hz, rest @ 2 Hz)

use crate::collision::{raycast_blocked_world, CollisionWorld};
use crate::{lib_atan2, sim_sin_cos, ProjectileKind, World, MAX_BIPEDS};
use pack_format::{cluster_visible, PackEncounter, PackFiringPos, PackNavNode, PackSpawnPoint, PackSquad};
use psp_math::sqrtf_approx;

/// 1 Halo world unit = 3.048 m.
pub const METERS_PER_WU: f32 = 3.048;
pub const RANGE_15M_WU_SQ: f32 = (15.0 / METERS_PER_WU) * (15.0 / METERS_PER_WU); // ~24.22 wu^2
pub const RANGE_40M_WU_SQ: f32 = (40.0 / METERS_PER_WU) * (40.0 / METERS_PER_WU); // ~172.22 wu^2
pub const MAX_30HZ_AI: usize = 16;
pub const MAX_SOUND_EVENTS: usize = 16;

pub const TEAM_HUMAN: u8 = 0;
pub const TEAM_COVENANT: u8 = 1;
pub const ACTOR_ELITE: u8 = 2;
pub const ACTOR_GRUNT: u8 = 3;
pub const ACTOR_JACKAL: u8 = 4;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiBehavior {
    Idle = 0,
    MoveToFiringPos = 1,
    Attack = 2,
    TakeCover = 3,
    Flee = 4,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiTier {
    Hz30 = 0,
    Hz10 = 1,
    Hz2 = 2,
}

#[derive(Clone, Copy, Debug)]
pub struct SoundEvent {
    pub active: bool,
    pub pos: [f32; 3],
    pub radius_wu: f32,
    pub team: u8,
}

impl SoundEvent {
    pub const EMPTY: Self = Self {
        active: false,
        pos: [0.0; 3],
        radius_wu: 0.0,
        team: 0,
    };
}

/// Per-biped AI brain (compact, fixed-size, zero `alloc`).
#[derive(Clone, Copy, Debug)]
pub struct AiState {
    pub enabled: bool,
    /// Actor archetype: 0=Marine, 1=Crewman, 2=Elite, 3=Grunt, 4=Jackal
    pub actor_kind: u8,
    /// Weapon archetype: 0=AR, 1=Pistol, 2=PlasmaRifle, 3=PlasmaPistol, 4=Needler
    pub weapon_kind: u8,
    pub behavior: AiBehavior,
    pub tier: AiTier,
    /// Fixed spread slot for 10 Hz (`0..3`) and 2 Hz (`0..15`) tiers.
    pub phase_10hz: u8,
    pub phase_2hz: u8,
    /// Biped index of current target (`-1` = none).
    pub target_idx: i16,
    pub last_known_pos: [f32; 3],
    pub seen_target: bool,
    pub heard_target: bool,
    pub alert_ticks: u16,
    /// Slice of `PackFiringPos` belonging to this actor's encounter.
    pub fp_slice_start: u16,
    pub fp_slice_count: u16,
    /// Chosen firing position index (`-1` = none).
    pub chosen_fp: i16,
    /// Current & next walkable nav node indices (`-1` = unset).
    pub nav_node: i16,
    pub next_waypoint: [f32; 3],
    pub has_waypoint: bool,
    pub burst_rem: u8,
    pub fire_cd: u8,
    pub grenade_cd: u16,
    pub strafe_dir: i8,
    pub strafe_ticks: u8,
    pub home_pos: [f32; 3],
    pub cluster_index: i16,
}

impl AiState {
    pub const EMPTY: Self = Self {
        enabled: false,
        actor_kind: 2,
        weapon_kind: 2,
        behavior: AiBehavior::Idle,
        tier: AiTier::Hz30,
        phase_10hz: 0,
        phase_2hz: 0,
        target_idx: -1,
        last_known_pos: [0.0; 3],
        seen_target: false,
        heard_target: false,
        alert_ticks: 0,
        fp_slice_start: 0,
        fp_slice_count: 0,
        chosen_fp: -1,
        nav_node: -1,
        next_waypoint: [0.0; 3],
        has_waypoint: false,
        burst_rem: 0,
        fire_cd: 0,
        grenade_cd: 180,
        strafe_dir: 1,
        strafe_ticks: 0,
        home_pos: [0.0; 3],
        cluster_index: -1,
    };
}

/// Camera / visibility info fed into the Step 4.7 tiered AI scheduler.
#[derive(Clone, Copy)]
pub struct AiViewParams<'a> {
    pub eye: [f32; 3],
    pub forward: [f32; 3],
    /// Cosine of camera half-FOV (~0.55 for 56-65 deg).
    pub cos_half_fov: f32,
    pub far_plane_wu: f32,
    pub camera_cluster: Option<usize>,
    pub cluster_count: usize,
    pub visibility_table: &'a [u8],
}

impl<'a> AiViewParams<'a> {
    pub fn from_player(world: &World) -> Self {
        let p = world.player();
        let (sy, cy) = sim_sin_cos(p.yaw);
        let (sp, cp) = sim_sin_cos(p.pitch);
        Self {
            eye: p.eye_pos(),
            forward: [cy * cp, sy * cp, sp],
            cos_half_fov: 0.55,
            far_plane_wu: 30.0,
            camera_cluster: None,
            cluster_count: 0,
            visibility_table: &[],
        }
    }
}

/// Summary statistics returned by `World::step_ai` (used for Step 4.7 CI tests & diagnostics).
#[derive(Clone, Copy, Debug, Default)]
pub struct AiStepStats {
    pub active_ai: usize,
    pub group_30hz_size: usize,
    pub updated_30hz: usize,
    pub updated_10hz: usize,
    pub updated_2hz: usize,
    pub shots_fired: usize,
    pub grenades_thrown: usize,
}

/// Step 4.4: Find nearest walkable surface node to `pos` (returns `-1` if `nav_nodes` is empty).
pub fn find_nearest_nav_node(pos: [f32; 3], nav_nodes: &[PackNavNode]) -> i16 {
    if nav_nodes.is_empty() {
        return -1;
    }
    let mut best_idx: i16 = -1;
    let mut best_d2 = f32::MAX;
    for (i, n) in nav_nodes.iter().enumerate() {
        let dx = n.centroid[0] - pos[0];
        let dy = n.centroid[1] - pos[1];
        let dz = (n.centroid[2] - pos[2]) * 2.5; // prefer same floor level
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 < best_d2 {
            best_d2 = d2;
            best_idx = i as i16;
        }
    }
    best_idx
}

/// Tier 1: Zero-alloc 96-sector stack A* pathfinder over the coarsened walkable sector graph
/// with dynamic locked-door avoidance (routes 50+ meters around Pillar of Autumn bulkheads & stairs).
pub fn compute_nav_waypoint(
    from_pos: [f32; 3],
    goal_pos: [f32; 3],
    nav_nodes: &[PackNavNode],
    cached_node: &mut i16,
) -> [f32; 3] {
    compute_nav_waypoint_with_doors(from_pos, goal_pos, nav_nodes, &[], cached_node)
}

pub fn compute_nav_waypoint_with_doors(
    from_pos: [f32; 3],
    goal_pos: [f32; 3],
    nav_nodes: &[PackNavNode],
    machines: &[crate::props::SimMachine],
    cached_node: &mut i16,
) -> [f32; 3] {
    if nav_nodes.is_empty() {
        return goal_pos;
    }
    let direct_d2 = dist_sq_3(from_pos, goal_pos);
    if direct_d2 < 2.25 && (from_pos[2] - goal_pos[2]).abs() < 1.2 {
        return goal_pos;
    }

    let start = if *cached_node >= 0 && (*cached_node as usize) < nav_nodes.len() {
        let c = nav_nodes[*cached_node as usize].centroid;
        if dist_sq_3(c, from_pos) < 6.25 {
            *cached_node as usize
        } else {
            let n = find_nearest_nav_node(from_pos, nav_nodes);
            *cached_node = n;
            if n < 0 { return goal_pos; }
            n as usize
        }
    } else {
        let n = find_nearest_nav_node(from_pos, nav_nodes);
        *cached_node = n;
        if n < 0 { return goal_pos; }
        n as usize
    };

    const MAX_ASTAR: usize = 96;
    let mut node_id = [u16::MAX; MAX_ASTAR];
    let mut g_cost = [f32::MAX; MAX_ASTAR];
    let mut f_cost = [f32::MAX; MAX_ASTAR];
    let mut parent = [0u8; MAX_ASTAR];
    let mut closed = [false; MAX_ASTAR];
    let mut count = 1usize;

    let h0 = sqrtf_approx(dist_sq_3(nav_nodes[start].centroid, goal_pos));
    node_id[0] = start as u16;
    g_cost[0] = 0.0;
    f_cost[0] = h0;
    parent[0] = 0;

    let mut best_slot = 0usize;
    let mut best_h = h0;

    for _iter in 0..MAX_ASTAR {
        let mut cur_slot = usize::MAX;
        let mut cur_f = f32::MAX;
        for s in 0..count {
            if !closed[s] && f_cost[s] < cur_f {
                cur_f = f_cost[s];
                cur_slot = s;
            }
        }
        if cur_slot == usize::MAX {
            break;
        }
        closed[cur_slot] = true;
        let cur_n = node_id[cur_slot] as usize;
        let cur_c = nav_nodes[cur_n].centroid;
        let cur_h = sqrtf_approx(dist_sq_3(cur_c, goal_pos));
        if cur_h < best_h {
            best_h = cur_h;
            best_slot = cur_slot;
        }
        if cur_h < 1.65 {
            best_slot = cur_slot;
            break;
        }

        let ncnt = (nav_nodes[cur_n].neighbor_count as usize).min(4);
        for k in 0..ncnt {
            let nb = nav_nodes[cur_n].neighbors[k];
            if nb == u16::MAX || (nb as usize) >= nav_nodes.len() {
                continue;
            }
            let nb_c = nav_nodes[nb as usize].centroid;
            let mut step_cost = sqrtf_approx(dist_sq_3(cur_c, nb_c)).max(0.2);
            for m in machines {
                if m.is_blocking() && m.is_locked() {
                    let dx = nb_c[0] - m.pos[0];
                    let dy = nb_c[1] - m.pos[1];
                    let dz = (nb_c[2] - m.pos[2]).abs();
                    if dx * dx + dy * dy < 2.25 && dz < 2.2 {
                        step_cost += 24.0;
                        break;
                    }
                }
            }
            let cand_g = g_cost[cur_slot] + step_cost;
            let mut existing = usize::MAX;
            for s in 0..count {
                if node_id[s] == nb {
                    existing = s;
                    break;
                }
            }
            if existing != usize::MAX {
                if !closed[existing] && cand_g < g_cost[existing] {
                    g_cost[existing] = cand_g;
                    f_cost[existing] = cand_g + sqrtf_approx(dist_sq_3(nb_c, goal_pos));
                    parent[existing] = cur_slot as u8;
                }
            } else if count < MAX_ASTAR {
                let s = count;
                count += 1;
                node_id[s] = nb;
                g_cost[s] = cand_g;
                f_cost[s] = cand_g + sqrtf_approx(dist_sq_3(nb_c, goal_pos));
                parent[s] = cur_slot as u8;
            }
        }
    }

    if best_slot == 0 {
        return goal_pos;
    }
    let mut step = best_slot;
    while parent[step] != 0 {
        step = parent[step] as usize;
    }
    let next_idx = node_id[step] as usize;
    if dist_sq_3(from_pos, nav_nodes[next_idx].centroid) < 0.36 {
        *cached_node = next_idx as i16;
    }
    nav_nodes[next_idx].centroid
}

#[inline]
fn dist_sq_3(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

fn actor_sight_range_wu(actor_kind: u8) -> f32 {
    match actor_kind {
        2 => 11.5, // Elite (~35 m)
        0 | 1 => 10.0, // Marine / Crewman (~30 m)
        _ => 8.5,  // Grunt / Jackal (~26 m)
    }
}

fn actor_move_speed_wu(actor_kind: u8, behavior: AiBehavior) -> f32 {
    let base = match actor_kind {
        2 => 1.55, // Elite
        0 | 1 => 1.35, // Marine
        _ => 1.15, // Grunt
    };
    match behavior {
        AiBehavior::Flee => base * 1.25,
        AiBehavior::TakeCover => base * 1.10,
        _ => base,
    }
}

impl World {
    /// Push a sound event (gunfire or explosion) for Step 4.3 AI hearing.
    pub fn emit_sound(&mut self, pos: [f32; 3], radius_wu: f32, team: u8) {
        let idx = self.sound_cursor % MAX_SOUND_EVENTS;
        self.sound_cursor = self.sound_cursor.wrapping_add(1);
        self.sounds[idx] = SoundEvent {
            active: true,
            pos,
            radius_wu,
            team,
        };
    }

    /// Deterministic xorshift32 PRNG stored inside `World` (included in `world_state_hash`).
    pub fn next_rand_u32(&mut self) -> u32 {
        let mut x = self.rng_state;
        if x == 0 {
            x = 0x9E37_79B9;
        }
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        x
    }

    pub fn next_rand_f32(&mut self) -> f32 {
        (self.next_rand_u32() & 0x00FF_FFFF) as f32 / 16_777_216.0
    }

    /// Spawn one AI actor with full archetype stats (Step 4.1).
    pub fn spawn_ai_actor(
        &mut self,
        actor_kind: u8,
        team: u8,
        weapon_kind: u8,
        pos: [f32; 3],
        yaw: f32,
        fp_slice_start: u16,
        fp_slice_count: u16,
    ) -> Result<usize, crate::PoolFull> {
        let idx = self.spawn_biped(pos, yaw)?;
        let b = &mut self.bipeds[idx];
        b.team = team;
        b.model_id = match actor_kind {
            1 => 10,        // Crewman (UNSC Cryo Tech / Sam / Bridge Crew)
            2 => 3,         // Elite
            3 => 4,         // Grunt
            4 => 11,        // Jackal
            5 => 12,        // Captain Keyes
            6 => 13,        // Unarmored Marine
            7 => 14,        // Spartan Bot (Cyborg MJOLNIR MP)
            _ => 5,         // Armored Marine
        };
        match actor_kind {
            2 | 7 => {
                b.health = 75.0;
                b.max_health = 75.0;
                b.shield = 75.0;
                b.max_shield = 75.0;
                b.grenades = 2;
            }
            3 | 4 => {
                b.health = 45.0;
                b.max_health = 45.0;
                b.shield = 0.0;
                b.max_shield = 0.0;
                b.grenades = 1;
            }
            _ => {
                b.health = 85.0;
                b.max_health = 85.0;
                b.shield = 0.0;
                b.max_shield = 0.0;
                b.grenades = 1;
            }
        }
        if team == TEAM_COVENANT {
            let vscale = self.difficulty.enemy_vitality_scale();
            b.health *= vscale;
            b.max_health *= vscale;
            b.shield *= vscale;
            b.max_shield *= vscale;
        }
        b.anim_phase = (idx as f32) * 0.7;

        let mut ai = AiState::EMPTY;
        ai.enabled = true;
        ai.actor_kind = actor_kind;
        ai.weapon_kind = weapon_kind;
        ai.phase_10hz = (idx % 3) as u8;
        ai.phase_2hz = (idx % 15) as u8;
        ai.fp_slice_start = fp_slice_start;
        ai.fp_slice_count = fp_slice_count;
        ai.home_pos = pos;
        ai.grenade_cd = 150 + ((idx as u16 * 37) % 120);
        ai.strafe_dir = if (idx & 1) == 0 { 1 } else { -1 };
        self.ai[idx] = ai;
        Ok(idx)
    }

    /// Step 4.1: Spawn every squad of a cooked `PackEncounter` into the simulation.
    pub fn spawn_encounter(
        &mut self,
        enc: &PackEncounter,
        squads: &[PackSquad],
        spawns: &[PackSpawnPoint],
        fps: &[PackFiringPos],
    ) -> usize {
        self.spawn_encounter_squad(-1, -1, enc, squads, spawns, fps)
    }

    pub fn spawn_encounter_squad(
        &mut self,
        enc_idx: i16,
        squad_idx: i16,
        enc: &PackEncounter,
        squads: &[PackSquad],
        spawns: &[PackSpawnPoint],
        fps: &[PackFiringPos],
    ) -> usize {
        let mut spawned = 0usize;
        let sq_start = enc.squad_offset as usize;
        let sq_end = (sq_start + enc.squad_count as usize).min(squads.len());
        let fp_start = enc.firing_pos_offset;
        let fp_count = enc.firing_pos_count;

        for (local_sq, sq) in squads[sq_start..sq_end].iter().enumerate() {
            if squad_idx >= 0 && local_sq as i16 != squad_idx {
                continue;
            }
            let want = sq.normal_count as usize;
            if want == 0 {
                continue;
            }
            let sp_start = sq.start_offset as usize;
            let sp_end = (sp_start + sq.start_count as usize).min(spawns.len());
            let sp_slice = &spawns[sp_start..sp_end];

            for k in 0..want {
                let (pos, yaw) = if !sp_slice.is_empty() {
                    let s = &sp_slice[k % sp_slice.len()];
                    let jitter = if k >= sp_slice.len() {
                        let ring = (k / sp_slice.len()) as f32 * 0.45;
                        [ring, -ring * 0.5, 0.0]
                    } else {
                        [0.0; 3]
                    };
                    ([s.pos[0] + jitter[0], s.pos[1] + jitter[1], s.pos[2] + 0.05], s.yaw)
                } else if (fp_start as usize) < fps.len() && fp_count > 0 {
                    let f = &fps[(fp_start as usize) + (k % fp_count as usize)];
                    ([f.pos[0], f.pos[1], f.pos[2] + 0.05], 0.0)
                } else {
                    continue;
                };

                if let Ok(bi) = self.spawn_ai_actor(sq.actor_kind, sq.team, sq.weapon_kind, pos, yaw, fp_start, fp_count) {
                    if enc_idx >= 0 {
                        self.bipeds[bi].encounter_idx = enc_idx;
                        self.bipeds[bi].squad_idx = local_sq as i16;
                    }
                    spawned += 1;
                }
            }
        }
        spawned
    }

    #[allow(dead_code)]
    fn _unused_spawn_encounter_placeholder(
        &mut self,
        enc: &PackEncounter,
        squads: &[PackSquad],
        spawns: &[PackSpawnPoint],
        fps: &[PackFiringPos],
    ) -> usize {
        let mut spawned = 0usize;
        let sq_start = enc.squad_offset as usize;
        let sq_end = (sq_start + enc.squad_count as usize).min(squads.len());
        let fp_start = enc.firing_pos_offset;
        let fp_count = enc.firing_pos_count;

        for sq in &squads[sq_start..sq_end] {
            let want = sq.normal_count as usize;
            if want == 0 {
                continue;
            }
            let sp_start = sq.start_offset as usize;
            let sp_end = (sp_start + sq.start_count as usize).min(spawns.len());
            let sp_slice = &spawns[sp_start..sp_end];

            for k in 0..want {
                let (pos, yaw) = if !sp_slice.is_empty() {
                    let s = &sp_slice[k % sp_slice.len()];
                    let jitter = if k >= sp_slice.len() {
                        let ring = (k / sp_slice.len()) as f32 * 0.45;
                        [ring, -ring * 0.5, 0.0]
                    } else {
                        [0.0; 3]
                    };
                    ([s.pos[0] + jitter[0], s.pos[1] + jitter[1], s.pos[2] + 0.05], s.yaw)
                } else if (fp_start as usize) < fps.len() && fp_count > 0 {
                    let f = &fps[(fp_start as usize) + (k % fp_count as usize)];
                    ([f.pos[0], f.pos[1], f.pos[2] + 0.05], 0.0)
                } else {
                    continue;
                };

                if self
                    .spawn_ai_actor(sq.actor_kind, sq.team, sq.weapon_kind, pos, yaw, fp_start, fp_count)
                    .is_ok()
                {
                    spawned += 1;
                }
            }
        }
        spawned
    }

    /// Step 4.9: Spawn the Large-Fight Scene in `a10a` (20 active combat AI: 16 Covenant + 4 Marines,
    /// with >= 17 within 15 m of the player so the Step 4.7 30 Hz 16-actor cap is actively exercised).
    pub fn spawn_a10_large_fight(&mut self) -> usize {
        let mut count = 0usize;
        // 4 Allied Marines near the Cryo Bay entrance facing forward toward the Covenant
        let marine_spots = [
            [-54.1, 1.5, 0.05],
            [-54.1, -0.5, 0.05],
            [-53.6, 2.0, 0.05],
            [-53.6, -1.2, 0.05],
        ];
        for (i, &pos) in marine_spots.iter().enumerate() {
            if self.spawn_ai_actor(0, TEAM_HUMAN, 0, pos, 0.0, 0, 0).is_ok() {
                self.ai[i + 1].alert_ticks = 300;
                count += 1;
            }
        }
        // 16 Covenant (8 Elites + 8 Grunts) distributed across Cryo Bay & hall (13+ within 15 m, 3 further)
        for i in 0..16usize {
            let row = (i / 4) as f32;
            let col = (i % 4) as f32;
            let x = -52.0 + row * 1.35;
            let y = -1.9 + col * 1.25;
            let is_elite = (i % 2) == 0;
            let actor_kind = if is_elite { 2 } else { 3 };
            let weapon_kind = if is_elite { 2 } else { 3 };
            if self
                .spawn_ai_actor(actor_kind, TEAM_COVENANT, weapon_kind, [x, y, 0.05], core::f32::consts::PI, 0, 0)
                .is_ok()
            {
                count += 1;
            }
        }
        count
    }

    /// Step 4.3 – 4.7: Advance AI perception, pathfinding, combat, grenades, and tiered scheduler.
    /// Timed separately from `tick_controls_world` so `cpu_ai_ms` measures AI cost directly.
    pub fn step_ai(
        &mut self,
        col: CollisionWorld<'_>,
        nav_nodes: &[PackNavNode],
        firing_positions: &[PackFiringPos],
        view: AiViewParams<'_>,
        scheduler_enabled: bool,
    ) -> AiStepStats {
        let mut stats = AiStepStats::default();
        let player_pos = self.bipeds[self.player_index].pos;

        // 1. Collect active, alive AI bipeds and rank by squared distance to player (Step 4.7).
        let mut ranked: [(usize, f32, bool); MAX_BIPEDS] = [(0, f32::MAX, false); MAX_BIPEDS];
        let mut n_active = 0usize;
        for i in 0..MAX_BIPEDS {
            if i == self.player_index {
                continue;
            }
            let b = &self.bipeds[i];
            if !b.active || b.health <= 0.0 || b.braindead || b.cmd_status >= 2 || !self.ai[i].enabled {
                continue;
            }
            let d2 = dist_sq_3(b.pos, player_pos);
            let in_view = is_in_camera_view(b.pos, self.ai[i].cluster_index, &view);
            ranked[n_active] = (i, d2, in_view);
            n_active += 1;
        }
        stats.active_ai = n_active;

        // Insertion sort by ascending distance to player (N <= 63, zero alloc).
        for i in 1..n_active {
            let key = ranked[i];
            let mut j = i;
            while j > 0 && ranked[j - 1].1 > key.1 {
                ranked[j] = ranked[j - 1];
                j -= 1;
            }
            ranked[j] = key;
        }

        // 2. Assign update tiers (Step 4.7):
        //    - If scheduler disabled (parity mode): ALL update at 30 Hz.
        //    - Otherwise: nearest <=16 within 15m OR in view -> 30 Hz;
        //                 others within 40m -> 10 Hz (spread evenly across 3 ticks);
        //                 others beyond 40m -> 2 Hz (spread evenly across 15 ticks).
        let mut count_30hz = 0usize;
        let mut run_list = [0usize; MAX_BIPEDS];
        let mut run_len = 0usize;
        let tick = self.tick_count;

        for r in 0..n_active {
            let (idx, d2, in_view) = ranked[r];
            let tier = if !scheduler_enabled {
                count_30hz += 1;
                AiTier::Hz30
            } else if count_30hz < MAX_30HZ_AI && (d2 <= RANGE_15M_WU_SQ || in_view) {
                count_30hz += 1;
                AiTier::Hz30
            } else if d2 <= RANGE_40M_WU_SQ {
                AiTier::Hz10
            } else {
                AiTier::Hz2
            };
            self.ai[idx].tier = tier;

            let should_update = match tier {
                AiTier::Hz30 => {
                    stats.updated_30hz += 1;
                    true
                }
                AiTier::Hz10 => {
                    if (tick % 3) as u8 == self.ai[idx].phase_10hz {
                        stats.updated_10hz += 1;
                        true
                    } else {
                        false
                    }
                }
                AiTier::Hz2 => {
                    if (tick % 15) as u8 == self.ai[idx].phase_2hz {
                        stats.updated_2hz += 1;
                        true
                    } else {
                        false
                    }
                }
            };
            if should_update {
                run_list[run_len] = idx;
                run_len += 1;
            }
        }
        stats.group_30hz_size = count_30hz;

        // 3. Run AI brain for each scheduled actor this tick.
        for k in 0..run_len {
            let idx = run_list[k];
            let dt_scale: u16 = match self.ai[idx].tier {
                AiTier::Hz30 => 1,
                AiTier::Hz10 => 3,
                AiTier::Hz2 => 15,
            };
            self.update_one_ai(idx, dt_scale, scheduler_enabled, col, nav_nodes, firing_positions, &mut stats);
        }

        // Clear per-tick sound events after AI have heard them.
        for s in self.sounds.iter_mut() {
            s.active = false;
        }

        stats
    }

    fn update_one_ai(
        &mut self,
        idx: usize,
        dt_scale: u16,
        scheduler_enabled: bool,
        col: CollisionWorld<'_>,
        nav_nodes: &[PackNavNode],
        firing_positions: &[PackFiringPos],
        stats: &mut AiStepStats,
    ) {
        let my_team = self.bipeds[idx].team;
        let my_pos = self.bipeds[idx].pos;
        let my_eye = self.bipeds[idx].eye_pos();
        let my_yaw = self.bipeds[idx].yaw;
        let my_health = self.bipeds[idx].health;
        let my_shield = self.bipeds[idx].shield;
        let my_max_shield = self.bipeds[idx].max_shield;
        let actor_kind = self.ai[idx].actor_kind;
        let weapon_kind = self.ai[idx].weapon_kind;

        // Tick down cooldowns scaled by update interval
        self.ai[idx].fire_cd = self.ai[idx].fire_cd.saturating_sub(dt_scale as u8);
        self.ai[idx].grenade_cd = self.ai[idx].grenade_cd.saturating_sub(dt_scale);
        self.ai[idx].alert_ticks = self.ai[idx].alert_ticks.saturating_sub(dt_scale);
        self.ai[idx].strafe_ticks = self.ai[idx].strafe_ticks.saturating_sub(dt_scale as u8);

        // --- Step 4.3: Perception (Sight + Hearing) ---
        let (sy, cy) = sim_sin_cos(my_yaw);
        let fwd_xy = [cy, sy];
        let sight_range = actor_sight_range_wu(actor_kind);
        let sight_range_sq = sight_range * sight_range;

        // Stagger expensive LOS raycasts every 4 ticks per actor when scheduler is on (~7.5 Hz LOS),
        // reusing cached `seen_target` in between; always check every tick in parity mode (`!scheduler_enabled`).
        let do_los_scan = !scheduler_enabled
            || ((self.tick_count as usize + idx) & 3) == 0
            || self.ai[idx].target_idx < 0;

        let mut best_seen: Option<(usize, f32, [f32; 3])> = None;
        if do_los_scan {
            // Collect up to 2 nearest in-cone opposing candidates before raycasting!
            let mut cands: [(usize, f32, [f32; 3]); 2] = [(usize::MAX, f32::MAX, [0.0; 3]); 2];
            for ti in 0..MAX_BIPEDS {
                if ti == idx {
                    continue;
                }
                let tb = &self.bipeds[ti];
                if !tb.active || tb.health <= 0.0 || tb.team == my_team {
                    continue;
                }
                let t_eye = tb.eye_pos();
                let dx = t_eye[0] - my_eye[0];
                let dy = t_eye[1] - my_eye[1];
                let dz = t_eye[2] - my_eye[2];
                let d2 = dx * dx + dy * dy + dz * dz;
                if d2 > sight_range_sq || d2 < 1e-6 || d2 >= cands[1].1 {
                    continue;
                }
                if d2 > 2.5 * 2.5 && self.ai[idx].alert_ticks == 0 {
                    let inv_xy = 1.0 / sqrtf_approx(dx * dx + dy * dy + 1e-6);
                    let dot_fwd = (dx * fwd_xy[0] + dy * fwd_xy[1]) * inv_xy;
                    if dot_fwd < 0.25 {
                        continue;
                    }
                }
                if d2 < cands[0].1 {
                    cands[1] = cands[0];
                    cands[0] = (ti, d2, t_eye);
                } else {
                    cands[1] = (ti, d2, t_eye);
                }
            }
            for &(ti, d2, t_eye) in &cands {
                if ti == usize::MAX {
                    break;
                }
                let dist = sqrtf_approx(d2);
                let dir = [(t_eye[0] - my_eye[0]) / dist, (t_eye[1] - my_eye[1]) / dist, (t_eye[2] - my_eye[2]) / dist];
                let blocked = if !col.tris.is_empty() {
                    raycast_blocked_world(my_eye, dir, dist - 0.25, col)
                } else {
                    false
                };
                if !blocked {
                    best_seen = Some((ti, dist, self.bipeds[ti].pos));
                    break; // nearest visible candidate wins!
                }
            }
        } else if self.ai[idx].seen_target && self.ai[idx].target_idx >= 0 {
            let ti = self.ai[idx].target_idx as usize;
            if ti < MAX_BIPEDS && self.bipeds[ti].active && self.bipeds[ti].health > 0.0 {
                let d = sqrtf_approx(dist_sq_3(my_pos, self.bipeds[ti].pos));
                if d <= sight_range {
                    best_seen = Some((ti, d, self.bipeds[ti].pos));
                }
            }
        }

        // Hearing check against this tick's gunfire / explosions
        let mut heard_pos: Option<[f32; 3]> = None;
        for s in &self.sounds {
            if !s.active || s.team == my_team {
                continue;
            }
            let d2 = dist_sq_3(my_pos, s.pos);
            if d2 <= s.radius_wu * s.radius_wu {
                heard_pos = Some(s.pos);
                break;
            }
        }

        self.ai[idx].seen_target = best_seen.is_some();
        self.ai[idx].heard_target = heard_pos.is_some();

        if let Some((ti, _dist, tpos)) = best_seen {
            self.ai[idx].target_idx = ti as i16;
            self.ai[idx].last_known_pos = tpos;
            self.ai[idx].alert_ticks = 210; // 7 seconds memory
        } else if let Some(hpos) = heard_pos {
            self.ai[idx].last_known_pos = hpos;
            if self.ai[idx].alert_ticks < 150 {
                self.ai[idx].alert_ticks = 150;
            }
            // Lock onto nearest opposing biped near the sound if we don't have a live target
            if self.ai[idx].target_idx < 0 {
                let mut near_t: Option<(usize, f32)> = None;
                for ti in 0..MAX_BIPEDS {
                    let tb = &self.bipeds[ti];
                    if !tb.active || tb.health <= 0.0 || tb.team == my_team {
                        continue;
                    }
                    let d2 = dist_sq_3(tb.pos, hpos);
                    if d2 < 9.0 && near_t.map_or(true, |(_, bd)| d2 < bd) {
                        near_t = Some((ti, d2));
                    }
                }
                if let Some((ti, _)) = near_t {
                    self.ai[idx].target_idx = ti as i16;
                }
            }
        }

        // Clear dead targets
        if self.ai[idx].target_idx >= 0 {
            let ti = self.ai[idx].target_idx as usize;
            if ti >= MAX_BIPEDS || !self.bipeds[ti].active || self.bipeds[ti].health <= 0.0 {
                self.ai[idx].target_idx = -1;
            }
        }

        // --- Step 4.5: Behavior Selection (Shoot, TakeCover, Flee, MoveToFiringPos, Idle) ---
        let mut nearby_dead_elite = false;
        if actor_kind == 3 {
            // Grunt panic check: nearby dead Elite within 4 wu
            for oi in 0..MAX_BIPEDS {
                if oi == idx || !self.bipeds[oi].active {
                    continue;
                }
                if self.bipeds[oi].team == TEAM_COVENANT
                    && self.ai[oi].actor_kind == 2
                    && self.bipeds[oi].health <= 0.0
                    && dist_sq_3(my_pos, self.bipeds[oi].pos) < 16.0
                {
                    nearby_dead_elite = true;
                    break;
                }
            }
        }

        let new_behavior = if self.bipeds[idx].retreating {
            AiBehavior::Flee
        } else if self.bipeds[idx].berserk && (best_seen.is_some() || self.ai[idx].target_idx >= 0) {
            AiBehavior::Attack
        } else if self.ai[idx].alert_ticks == 0 && self.ai[idx].target_idx < 0 {
            AiBehavior::Idle
        } else if actor_kind == 3 && (my_health < 20.0 || nearby_dead_elite) {
            // Grunt flees when wounded or Elite leader falls!
            AiBehavior::Flee
        } else if my_max_shield > 0.0 && my_shield < 18.0 {
            // Elite takes cover when shields are depleted!
            AiBehavior::TakeCover
        } else if self.ai[idx].behavior == AiBehavior::TakeCover
            && my_max_shield > 0.0
            && my_shield < 50.0
        {
            AiBehavior::TakeCover
        } else if best_seen.is_some() {
            AiBehavior::Attack
        } else {
            AiBehavior::MoveToFiringPos
        };
        self.ai[idx].behavior = new_behavior;

        // --- Step 4.4: Pick Firing Position / Navigation Goal ---
        let target_pos = if self.ai[idx].target_idx >= 0 {
            self.bipeds[self.ai[idx].target_idx as usize].pos
        } else {
            self.ai[idx].last_known_pos
        };

        let goal_pos: Option<[f32; 3]> = match new_behavior {
            AiBehavior::Idle => {
                if self.bipeds[idx].follow_player {
                    let pp = self.bipeds[self.player_index].pos;
                    if dist_sq_3(my_pos, pp) > 3.5 * 3.5 {
                        Some(pp)
                    } else {
                        self.bipeds[idx].vel[0] *= 0.5;
                        self.bipeds[idx].vel[1] *= 0.5;
                        return;
                    }
                } else {
                    self.bipeds[idx].vel[0] *= 0.5;
                    self.bipeds[idx].vel[1] *= 0.5;
                    return;
                }
            }
            AiBehavior::Flee => {
                // Run directly away from threat
                let dx = my_pos[0] - target_pos[0];
                let dy = my_pos[1] - target_pos[1];
                let d = sqrtf_approx(dx * dx + dy * dy + 1e-4);
                Some([my_pos[0] + (dx / d) * 4.0, my_pos[1] + (dy / d) * 4.0, my_pos[2]])
            }
            AiBehavior::TakeCover => {
                // Pick a firing position farther from target if available, else retreat back + sideways
                if let Some(fp_idx) = self.pick_firing_pos(idx, target_pos, firing_positions, true) {
                    self.ai[idx].chosen_fp = fp_idx as i16;
                    Some(firing_positions[fp_idx].pos)
                } else {
                    let dx = my_pos[0] - target_pos[0];
                    let dy = my_pos[1] - target_pos[1];
                    let d = sqrtf_approx(dx * dx + dy * dy + 1e-4);
                    let side = self.ai[idx].strafe_dir as f32;
                    Some([
                        my_pos[0] + (dx / d) * 2.5 + (-dy / d) * side * 1.5,
                        my_pos[1] + (dy / d) * 2.5 + (dx / d) * side * 1.5,
                        my_pos[2],
                    ])
                }
            }
            AiBehavior::MoveToFiringPos => {
                if let Some(fp_idx) = self.pick_firing_pos(idx, target_pos, firing_positions, false) {
                    self.ai[idx].chosen_fp = fp_idx as i16;
                    Some(firing_positions[fp_idx].pos)
                } else {
                    Some(self.ai[idx].last_known_pos)
                }
            }
            AiBehavior::Attack => {
                // Strafe around ideal combat distance (2.2..5.5 wu) or move to an offensive firing pos
                let dx = target_pos[0] - my_pos[0];
                let dy = target_pos[1] - my_pos[1];
                let dist = sqrtf_approx(dx * dx + dy * dy + 1e-4);
                if self.ai[idx].strafe_ticks == 0 {
                    self.ai[idx].strafe_dir = -self.ai[idx].strafe_dir;
                    self.ai[idx].strafe_ticks = 30 + (self.next_rand_u32() % 40) as u8;
                }
                let side = self.ai[idx].strafe_dir as f32;
                let nx = dx / dist;
                let ny = dy / dist;
                let push = if dist > 5.2 { 0.65 } else if dist < 2.0 { -0.55 } else { 0.0 };
                Some([
                    my_pos[0] + (nx * push - ny * side * 0.75) * 1.8,
                    my_pos[1] + (ny * push + nx * side * 0.75) * 1.8,
                    my_pos[2],
                ])
            }
        };

        // Route via cooked walkable navmesh (Step 4.4) when moving toward a distant goal
        if let Some(gp) = goal_pos {
            let mut nav_node = self.ai[idx].nav_node;
            let waypoint = if new_behavior != AiBehavior::Attack && dist_sq_3(my_pos, gp) > 2.5 * 2.5 && !nav_nodes.is_empty() {
                compute_nav_waypoint_with_doors(my_pos, gp, nav_nodes, &self.machines, &mut nav_node)
            } else {
                gp
            };
            self.ai[idx].nav_node = nav_node;
            self.ai[idx].next_waypoint = waypoint;
            self.ai[idx].has_waypoint = true;

            let dx = waypoint[0] - my_pos[0];
            let dy = waypoint[1] - my_pos[1];
            let d = sqrtf_approx(dx * dx + dy * dy);
            let spd = actor_move_speed_wu(actor_kind, new_behavior);
            if d > 0.2 {
                self.bipeds[idx].vel[0] = (dx / d) * spd;
                self.bipeds[idx].vel[1] = (dy / d) * spd;
                self.bipeds[idx].wake();
                
                if new_behavior == AiBehavior::Flee && self.ai[idx].behavior != AiBehavior::Flee {
            self.audio_queue.push_3d(pack_format::SoundId::GruntFlee, self.bipeds[idx].pos, 0.9);
        }
        if new_behavior == AiBehavior::Flee || new_behavior == AiBehavior::MoveToFiringPos || new_behavior == AiBehavior::TakeCover {
                    self.bipeds[idx].yaw = lib_atan2(dy, dx);
                }
            } else {
                self.bipeds[idx].vel[0] *= 0.4;
                self.bipeds[idx].vel[1] *= 0.4;
            }
        }

        // --- Step 4.5 & 4.6: Aim, Shoot, and Throw Grenades when attacking a visible target ---
        if let Some((ti, dist, _tpos)) = best_seen {
            let t_eye = self.bipeds[ti].eye_pos();
            let dx = t_eye[0] - my_eye[0];
            let dy = t_eye[1] - my_eye[1];
            let dz = (t_eye[2] - 0.12) - my_eye[2];
            self.bipeds[idx].yaw = lib_atan2(dy, dx);

            if new_behavior == AiBehavior::Attack {
                // Step 4.6: AI Grenade throw when target is at mid-range (2.4..8.0 wu)
                if self.bipeds[idx].grenades > 0
                    && self.ai[idx].grenade_cd == 0
                    && dist >= 2.4
                    && dist <= 8.0
                {
                    let roll = self.next_rand_u32() % 100;
                    if roll < 45 {
                        self.bipeds[idx].grenades -= 1;
                        self.ai[idx].grenade_cd = 270; // 9 seconds cooldown
                        let inv_d = 1.0 / dist.max(0.1);
                        let speed = (dist * 1.15).clamp(4.5, 7.8);
                        let gpos = [
                            my_eye[0] + dx * inv_d * 0.35,
                            my_eye[1] + dy * inv_d * 0.35,
                            my_eye[2] + 0.1,
                        ];
                        let gvel = [
                            dx * inv_d * speed,
                            dy * inv_d * speed,
                            (dz * inv_d * speed) + 1.85,
                        ];
                        let _ = self.spawn_projectile(
                            ProjectileKind::FragGrenade,
                            idx as u16,
                            gpos,
                            gvel,
                            70,
                        );
                        self.emit_sound(gpos, 8.0, my_team);
                        stats.grenades_thrown += 1;
                        return;
                    } else {
                        self.ai[idx].grenade_cd = 20;
                    }
                }

                // Step 4.5: Fire weapon burst!
                if self.ai[idx].fire_cd == 0 {
                    let (burst_len, shot_interval, pause_cd, bolt_speed) = match weapon_kind {
                        2 => (4u8, 4u8, 28u8, 9.5f32),  // Elite Plasma Rifle
                        3 => (2u8, 7u8, 34u8, 8.2f32),  // Grunt Plasma Pistol
                        0 => (5u8, 3u8, 24u8, 14.0f32), // Marine Assault Rifle
                        _ => (2u8, 8u8, 30u8, 13.0f32), // Pistol / Needler
                    };
                    if self.ai[idx].burst_rem == 0 {
                        self.ai[idx].burst_rem = burst_len;
                    }

                    // Slight deterministic inaccuracy spread so fights feel fair and authentic
                    let spread_x = (self.next_rand_f32() - 0.5) * 0.08;
                    let spread_y = (self.next_rand_f32() - 0.5) * 0.08;
                    let spread_z = (self.next_rand_f32() - 0.5) * 0.05;
                    let len = sqrtf_approx(dx * dx + dy * dy + dz * dz).max(0.01);
                    let dir = [
                        dx / len + spread_x,
                        dy / len + spread_y,
                        dz / len + spread_z,
                    ];

                    let muzzle = [
                        my_eye[0] + dir[0] * 0.35,
                        my_eye[1] + dir[1] * 0.35,
                        my_eye[2] + dir[2] * 0.35 - 0.08,
                    ];
                    let pkind = if my_team == TEAM_COVENANT {
                        ProjectileKind::PlasmaBolt
                    } else {
                        ProjectileKind::Bullet
                    };
                    let pvel = [dir[0] * bolt_speed, dir[1] * bolt_speed, dir[2] * bolt_speed];
                    let _ = self.spawn_projectile(pkind, idx as u16, muzzle, pvel, 45);
                    self.bipeds[idx].fire_anim_ticks = 9;
                    let asid = match self.ai[idx].weapon_kind {
                        2 => pack_format::SoundId::PlasmaRifleFire,
                        3 | 4 => pack_format::SoundId::PlasmaPistolFire,
                        1 => pack_format::SoundId::PistolFire,
                        _ => pack_format::SoundId::AssaultRifleFire,
                    };
                    self.audio_queue.push_3d(asid, muzzle, 0.8);

                    let flash_col = if my_team == TEAM_COVENANT { 0xFFFF_D040 } else { 0xE040_D0FF };
                    self.spawn_particle(muzzle, [0.0, 0.0, 0.15], flash_col, 0.045, 2);
                    self.emit_sound(muzzle, 10.0, my_team);
                    stats.shots_fired += 1;

                    self.ai[idx].burst_rem -= 1;
                    self.ai[idx].fire_cd = if self.ai[idx].burst_rem == 0 {
                        pause_cd
                    } else {
                        shot_interval
                    };
                }
            }
        }
    }

    fn pick_firing_pos(
        &self,
        idx: usize,
        target_pos: [f32; 3],
        fps: &[PackFiringPos],
        want_cover: bool,
    ) -> Option<usize> {
        let start = self.ai[idx].fp_slice_start as usize;
        let count = self.ai[idx].fp_slice_count as usize;
        if count == 0 || start >= fps.len() {
            return None;
        }
        let end = (start + count).min(fps.len());
        let my_pos = self.bipeds[idx].pos;
        let mut best: Option<(usize, f32)> = None;
        // Cap scan to 32 firing positions per query so worst-case stays tiny
        let step = ((end - start) / 32).max(1);
        let mut fi = start;
        while fi < end {
            // Skip firing positions already claimed by another active AI
            let mut claimed = false;
            for oi in 0..MAX_BIPEDS {
                if oi != idx && self.bipeds[oi].active && self.bipeds[oi].health > 0.0 && self.ai[oi].chosen_fp == fi as i16 {
                    claimed = true;
                    break;
                }
            }
            if !claimed {
                let p = fps[fi].pos;
                let d_me = dist_sq_3(my_pos, p);
                let d_tgt = dist_sq_3(target_pos, p);
                // Ideal offensive distance ~3.5 wu (12 wu^2); cover wants farther from target
                let score = if want_cover {
                    d_me * 0.5 - d_tgt * 0.8
                } else {
                    d_me * 0.4 + (d_tgt - 14.0).abs()
                };
                if best.map_or(true, |(_, bs)| score < bs) {
                    best = Some((fi, score));
                }
            }
            fi += step;
        }
        best.map(|(i, _)| i)
    }
}

fn is_in_camera_view(pos: [f32; 3], actor_cluster: i16, view: &AiViewParams<'_>) -> bool {
    let dx = pos[0] - view.eye[0];
    let dy = pos[1] - view.eye[1];
    let dz = (pos[2] + 0.4) - view.eye[2];
    let d2 = dx * dx + dy * dy + dz * dz;
    if d2 > view.far_plane_wu * view.far_plane_wu {
        return false;
    }
    let d = sqrtf_approx(d2);
    if d > 1e-4 {
        let dot = (dx * view.forward[0] + dy * view.forward[1] + dz * view.forward[2]) / d;
        if dot < view.cos_half_fov {
            return false;
        }
    }
    if let Some(cam_c) = view.camera_cluster {
        if actor_cluster >= 0
            && view.cluster_count > 0
            && !view.visibility_table.is_empty()
            && !cluster_visible(view.visibility_table, view.cluster_count as u32, cam_c as u32, actor_cluster as u32)
        {
            return false;
        }
    }
    true
}

impl World {
    /// Tier 1: Execute authored Halo CE `scnr.command_lists` (`OpenCE/source/ai/action_obey.c` +
    /// `ai_scenario_definitions.h` `_ai_atom_*` enum) on live AI bipeds at 30 Hz.
    pub fn step_command_lists(
        &mut self,
        script_bytes: &[u8],
        nav_nodes: &[PackNavNode],
    ) {
        use pack_format::script_pack::{
            parse_script_header, script_cmd_atoms, script_cmd_lists, script_cmd_points,
        };
        let Some(hdr) = parse_script_header(script_bytes) else {
            return;
        };
        let lists = script_cmd_lists(script_bytes, hdr);
        let atoms = script_cmd_atoms(script_bytes, hdr);
        let points = script_cmd_points(script_bytes, hdr);
        if lists.is_empty() {
            return;
        }
        let player_pos = self.bipeds[self.player_index].pos;

        for bi in 0..MAX_BIPEDS {
            if bi == self.player_index {
                continue;
            }
            if !self.bipeds[bi].active || self.bipeds[bi].health <= 0.0 {
                continue;
            }
            let cl_idx = self.bipeds[bi].cmd_list_idx;
            if cl_idx < 0 || (cl_idx as usize) >= lists.len() || self.bipeds[bi].cmd_status < 2 {
                continue;
            }
            // Wake sleeping NPCs so physics integrates their command-list walk (e.g. Cryo Bay Tech Officer & Sam)!
            self.bipeds[bi].wake();
            let cl = &lists[cl_idx as usize];
            let step = self.bipeds[bi].cmd_step as usize;
            if step >= cl.cmd_count as usize {
                self.bipeds[bi].cmd_status = 1; // finished
                self.bipeds[bi].vel[0] *= 0.4;
                self.bipeds[bi].vel[1] *= 0.4;
                continue;
            }
            let a_idx = (cl.cmd_start as usize) + step;
            let Some(atom) = atoms.get(a_idx) else {
                self.bipeds[bi].cmd_status = 1;
                continue;
            };
            let pt_at = |p_local: i16| -> Option<[f32; 3]> {
                if p_local < 0 || (p_local as u16) >= cl.pt_count {
                    return None;
                }
                points.get((cl.pt_start as usize) + (p_local as usize)).map(|p| p.pos)
            };
            let my_pos = self.bipeds[bi].pos;

            match atom.atom_type {
                0 => {
                    self.bipeds[bi].cmd_status = 3;
                    self.bipeds[bi].vel[0] *= 0.5;
                    self.bipeds[bi].vel[1] *= 0.5;
                    if self.bipeds[bi].cmd_wait_ticks == 0 {
                        let ticks = ((atom.param1.max(0.1)) * 30.0) as u16;
                        self.bipeds[bi].cmd_wait_ticks = ticks.max(1);
                    } else {
                        self.bipeds[bi].cmd_wait_ticks -= 1;
                        if self.bipeds[bi].cmd_wait_ticks == 0 {
                            self.bipeds[bi].cmd_step += 1;
                        }
                    }
                }
                1 | 2 => {
                    self.bipeds[bi].cmd_status = 3;
                    if let Some(goal) = pt_at(atom.p1) {
                        let dx = goal[0] - my_pos[0];
                        let dy = goal[1] - my_pos[1];
                        let d2 = dx * dx + dy * dy;
                        let tol = self.bipeds[bi].cmd_radius.min(0.22).max(0.14);
                        if d2 <= tol * tol {
                            if atom.atom_type == 2 {
                                if let Some(fp) = pt_at(atom.p2) {
                                    self.bipeds[bi].yaw = lib_atan2(fp[1] - my_pos[1], fp[0] - my_pos[0]);
                                }
                            }
                            self.bipeds[bi].vel[0] = 0.0;
                            self.bipeds[bi].vel[1] = 0.0;
                            self.bipeds[bi].cmd_step += 1;
                        } else {
                            let mut nav_node = self.ai[bi].nav_node;
                            let wp = compute_nav_waypoint_with_doors(
                                my_pos,
                                goal,
                                nav_nodes,
                                &self.machines,
                                &mut nav_node,
                            );
                            self.ai[bi].nav_node = nav_node;
                            let wdx = wp[0] - my_pos[0];
                            let wdy = wp[1] - my_pos[1];
                            let wd = sqrtf_approx(wdx * wdx + wdy * wdy + 1e-6);
                            let spd = 1.65f32;
                            self.bipeds[bi].vel[0] = (wdx / wd) * spd;
                            self.bipeds[bi].vel[1] = (wdy / wd) * spd;
                            self.bipeds[bi].yaw = lib_atan2(wdy, wdx);
                            self.bipeds[bi].anim_clip = 1;
                            self.bipeds[bi].anim_phase += 0.25;
                        }
                    } else {
                        self.bipeds[bi].cmd_step += 1;
                    }
                }
                4 | 23 | 24 | 25 => {
                    self.bipeds[bi].cmd_status = 3;
                    self.bipeds[bi].vel[0] *= 0.4;
                    self.bipeds[bi].vel[1] *= 0.4;
                    let target = if atom.atom_type == 24 {
                        Some(player_pos)
                    } else {
                        pt_at(atom.p1)
                    };
                    if let Some(tp) = target {
                        self.bipeds[bi].yaw = lib_atan2(tp[1] - my_pos[1], tp[0] - my_pos[0]);
                    }
                    if self.bipeds[bi].cmd_wait_ticks == 0 {
                        let ticks = ((atom.param1.max(0.15)) * 30.0) as u16;
                        self.bipeds[bi].cmd_wait_ticks = ticks.min(90).max(2);
                    } else {
                        self.bipeds[bi].cmd_wait_ticks -= 1;
                        if self.bipeds[bi].cmd_wait_ticks == 0 {
                            self.bipeds[bi].cmd_step += 1;
                        }
                    }
                }
                6 => {
                    self.bipeds[bi].crouching = atom.modifier != 0;
                    self.bipeds[bi].cmd_step += 1;
                }
                19 => {
                    self.bipeds[bi].cmd_status = 2;
                    self.bipeds[bi].vel[0] *= 0.4;
                    self.bipeds[bi].vel[1] *= 0.4;
                    let dx = player_pos[0] - my_pos[0];
                    let dy = player_pos[1] - my_pos[1];
                    if dx * dx + dy * dy < 64.0 {
                        self.bipeds[bi].yaw = lib_atan2(dy, dx);
                    }
                }
                20 => {
                    let target_step = (atom.modifier.max(0) as u16).min(cl.cmd_count.saturating_sub(1));
                    self.bipeds[bi].cmd_step = target_step;
                    self.bipeds[bi].cmd_status = 2;
                }
                21 => {
                    self.bipeds[bi].invulnerable = false;
                    self.bipeds[bi].shield = 0.0;
                    self.bipeds[bi].health = 0.0;
                    self.bipeds[bi].death_ticks = 1;
                    self.bipeds[bi].cmd_status = 1;
                }
                22 | 27 => {
                    if let Some(tp) = pt_at(atom.p1) {
                        self.bipeds[bi].pos = tp;
                        self.bipeds[bi].vel = [0.0; 3];
                    }
                    self.bipeds[bi].cmd_step += 1;
                }
                26 => {
                    self.bipeds[bi].cmd_radius = atom.param1.clamp(0.35, 3.0);
                    self.bipeds[bi].cmd_step += 1;
                }
                _ => {
                    self.bipeds[bi].cmd_step += 1;
                }
            }
        }
    }
}
