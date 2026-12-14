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
pub const ACTOR_HUNTER: u8 = 8;
pub const ACTOR_JOHNSON: u8 = 9;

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
    /// Weapon archetype: 0=AR, 1=Pistol, 2=PlasmaRifle, 3=PlasmaPistol, 4=Sniper, 5=Needler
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
    /// Elite / Spartan combat evade side-lunge timer (`actor_type_elite.c`).
    pub evade_ticks: u8,
    /// Close-quarters melee lunge cooldown (`action_charge.c`).
    pub melee_cd: u8,
    /// Consecutive ticks blocked against a rock/wall/vehicle (`actor_moving.c`).
    pub stuck_ticks: u8,
    /// Map-control waypoint cursor for multiplayer bot roaming (Blood Gulch / Battle Creek).
    pub patrol_wp: u8,
    /// Human-like target acquisition delay before opening fire on a newly spotted target.
    pub react_ticks: u8,
    /// Tactical strafe-jump cooldown so bots jump naturally during duels without bunny-hop spam.
    pub jump_cd: u8,
    pub prev_pos: [f32; 3],
    /// OpenCE `ai_script.c:3650` (`ai_magically_see_players`): live awareness of player across the valley.
    pub magic_sight_player_ticks: u16,
    /// OpenCE `ai_script.c:3690` (`ai_magically_see_encounter`): target encounter index (`-1` = none).
    pub magic_sight_enc: i16,
    pub magic_sight_enc_ticks: u16,
    /// OpenCE `actor_type_elite.c` / `actor_type_grunt.c` / `actor_type_jackal.c`:
    /// Cooldown between Elite combat evade rolls & Grunt panic-flee persistence timer.
    pub evade_cd: u8,
    pub flee_ticks: u8,
    pub blind_panic: bool,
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
        evade_ticks: 0,
        melee_cd: 0,
        stuck_ticks: 0,
        patrol_wp: 0,
        react_ticks: 0,
        jump_cd: 45,
        prev_pos: [0.0; 3],
        magic_sight_player_ticks: 0,
        magic_sight_enc: -1,
        magic_sight_enc_ticks: 0,
        evade_cd: 0,
        flee_ticks: 0,
        blind_panic: false,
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
    pub player_shots_fired: usize,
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
    compute_nav_waypoint_with_doors_col(from_pos, goal_pos, nav_nodes, machines, cached_node, CollisionWorld::EMPTY)
}

pub fn compute_nav_waypoint_with_doors_col(
    from_pos: [f32; 3],
    goal_pos: [f32; 3],
    nav_nodes: &[PackNavNode],
    machines: &[crate::props::SimMachine],
    cached_node: &mut i16,
    col: CollisionWorld<'_>,
) -> [f32; 3] {
    if nav_nodes.is_empty() {
        return goal_pos;
    }
    let direct_d2 = dist_sq_3(from_pos, goal_pos);
    // Only take the direct straight-line shortcut if NO solid BSP wall separates from_pos and goal_pos!
    if direct_d2 < 2.25
        && (from_pos[2] - goal_pos[2]).abs() < 1.2
        && crate::collision::check_wall_segment(from_pos, goal_pos, col.without_props()).is_none()
    {
        return goal_pos;
    }

    let start = if *cached_node >= 0 && (*cached_node as usize) < nav_nodes.len() {
        let c = nav_nodes[*cached_node as usize].centroid;
        if dist_sq_3(c, from_pos) < 1.96 && (c[2] - from_pos[2]).abs() < 0.6 {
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
            let step_dz = nb_c[2] - cur_c[2];
            // Never route walking AI up vertical ledges/cryo-pedestals (>0.65 wu climb or >1.2 wu drop).
            if step_dz > 0.65 || step_dz < -1.20 {
                continue;
            }
            let mut step_cost = sqrtf_approx(dist_sq_3(cur_c, nb_c)).max(0.2);
            if step_dz > 0.35 {
                step_cost += 6.0;
            }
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
    if dist_sq_3(from_pos, nav_nodes[next_idx].centroid) < 0.81 {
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

/// Exact retail Halo CE `a30.map` `actr.maximum_vision_distance` (`40.0 wu` = ~122 m outdoors across
/// Marines, Crewmen, Elites, Grunts, Jackals, and Spartans; `55.0 wu` for Sniper marksmen).
fn actor_sight_range_wu(actor_kind: u8, weapon_kind: u8) -> f32 {
    if weapon_kind == 4 {
        return 55.0; // Sniper Rifle marksman (~168 m)
    }
    match actor_kind {
        7 => 42.0,             // Spartan Bot (~128 m — full Blood Gulch / Battle Creek canyon vision)
        2 => 40.0,             // Elite (exact `a30.map` actr max_vision = 40.0 wu)
        0 | 1 | 5 | 6 => 40.0, // Marine / Crewman / Captain (exact `a30.map` max_vision = 40.0 wu)
        _ => 36.0,             // Grunt / Jackal (`a30.map` max_vision = 40.0 wu, slight outdoor dropoff)
    }
}

fn actor_move_speed_wu(actor_kind: u8, behavior: AiBehavior, evading: bool) -> f32 {
    let base = match actor_kind {
        7 => 1.85,     // Spartan Bot (agile tactical stride, not hyper-sprint tanking)
        2 => 1.80,     // Elite (agile Covenant warrior)
        0 | 1 | 5 | 6 => 1.55, // Marine
        _ => 1.25,     // Grunt / Jackal
    };
    let mult = if evading {
        1.55
    } else {
        match behavior {
            AiBehavior::Flee => 1.30,
            AiBehavior::TakeCover => 1.20,
            AiBehavior::MoveToFiringPos => 1.08,
            _ => 1.0,
        }
    };
    base * mult
}

#[inline]
fn wrap_angle_pi(mut a: f32) -> f32 {
    while a > core::f32::consts::PI {
        a -= core::f32::consts::TAU;
    }
    while a < -core::f32::consts::PI {
        a += core::f32::consts::TAU;
    }
    a
}

fn mp_control_point(mission_id: u8, wp: u8) -> Option<[f32; 3]> {
    if mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
        const PTS: [[f32; 3]; 8] = [
            [86.5, -142.0, 0.50], // Red Base front
            [74.0, -130.0, 0.70], // Red side hill
            [68.0, -118.0, 0.60], // Mid-canyon ridge
            [81.0, -112.0, 1.30], // East cliff overlook
            [56.0, -124.0, 0.70], // West cliff cave path
            [60.0, -104.0, 0.55], // Blue mid-field
            [49.5, -93.0, 0.50],  // Blue Base front
            [43.5, -82.0, 1.75],  // Blue Base roof
        ];
        Some(PTS[(wp as usize) % PTS.len()])
    } else if mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
        const PTS: [[f32; 3]; 8] = [
            [22.5, 13.7, -0.18], // Red Base courtyard
            [17.0, 17.5, -0.18], // Red north flank
            [17.0, 10.0, -0.18], // Red south flank
            [13.5, 13.7, -0.35], // Creek center bridge
            [11.3, 18.5, -0.18], // North boulder overlook
            [11.3, 8.6, -0.18],  // South boulder overlook
            [6.7, 15.4, -0.18],  // Blue Base front
            [3.0, 10.6, -0.15],  // Blue Base flank
        ];
        Some(PTS[(wp as usize) % PTS.len()])
    } else {
        None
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
    /// Exact Bungie Blam! LCG (`source/math/random_math.c:198`: `*seed = *seed * 1664525 + 1013904223`).
    pub fn next_rand_u32(&mut self) -> u32 {
        crate::blam_seed_random(&mut self.rng_state) as u32
    }

    /// Exact Bungie Blam! `real_seed_random` (`(*seed >> 16) / 65535.0f`).
    pub fn next_rand_f32(&mut self) -> f32 {
        crate::blam_real_seed_random(&mut self.rng_state)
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
            8 => 15,        // Hunter (Mgalekgolo heavy armored unit)
            9 => 17,        // Sergeant Avery Johnson (`sgt_johnson-100`)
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
            8 => {
                b.health = 350.0;
                b.max_health = 350.0;
                b.shield = 0.0;
                b.max_shield = 0.0;
            }
            4 => {
                // 1:1 Halo CE Jackal (`actor_type_jackal.c`): physical frontal energy gauntlet shield (80 SP) + 45 HP!
                b.health = 45.0;
                b.max_health = 45.0;
                b.shield = 80.0;
                b.max_shield = 80.0;
                b.grenades = 0;
            }
            3 => {
                b.health = 45.0;
                b.max_health = 45.0;
                b.shield = 0.0;
                b.max_shield = 0.0;
                b.grenades = 2;
            }
            9 => {
                // Sergeant Avery Johnson: iconic Marine squad leader (extra vitality & Assault Rifle)
                b.health = 165.0;
                b.max_health = 165.0;
                b.shield = 0.0;
                b.max_shield = 0.0;
                b.grenades = 2;
            }
            _ => {
                b.health = 85.0;
                b.max_health = 85.0;
                b.shield = 0.0;
                b.max_shield = 0.0;
                b.grenades = 1;
            }
        }
        if team == TEAM_COVENANT && actor_kind != 7 {
            let difficulty = self.difficulty as usize;
            let vscale = self.gameplay.diff_enemy_vitality[difficulty];
            let shield_scale = self.gameplay.diff_enemy_shield[difficulty];
            b.health *= vscale;
            b.max_health *= vscale;
            b.shield *= shield_scale;
            b.max_shield *= shield_scale;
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
        ai.last_known_pos = pos;
        ai.prev_pos = pos;
        ai.patrol_wp = (1 + (idx % 6)) as u8;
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

        let Some(members) = squads.get(sq_start..sq_end) else { return 0 };
        for (local_sq, sq) in members.iter().enumerate() {
            if !crate::groups::selected(squad_idx, local_sq, sq) {
                continue;
            }
            let want = sq.population(self.difficulty);
            if want == 0 {
                continue;
            }
            let sp_start = sq.start_offset as usize;
            let sp_end = (sp_start + sq.start_count as usize).min(spawns.len());
            let Some(sp_slice) = spawns.get(sp_start..sp_end) else { continue };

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
                    let Some(f) = fps.get(fp_start as usize + k % fp_count as usize) else { continue };
                    ([f.pos[0], f.pos[1], f.pos[2] + 0.05], 0.0)
                } else {
                    continue;
                };

                let mut eff_ak = sq.actor_kind;
                let mut eff_wk = sq.weapon_kind;
                if k == 0 && sq.team == TEAM_HUMAN && (sq.actor_kind == 0 || sq.actor_kind == 6) {
                    let johnson_alive = self
                        .bipeds
                        .iter()
                        .enumerate()
                        .any(|(bi, b)| b.active && b.health > 0.0 && self.ai[bi].actor_kind == ACTOR_JOHNSON);
                    if !johnson_alive {
                        eff_ak = ACTOR_JOHNSON;
                        eff_wk = 0; // Iconic UNSC Assault Rifle
                    }
                }
                if eff_ak == 3 && eff_wk == 3 && (k == 1 || (local_sq % 3) == 1) && self.needler_model_idx != u16::MAX {
                    eff_wk = 5; // WPN_NEEDLER
                }
                if let Ok(bi) = self.spawn_ai_actor(eff_ak, sq.team, eff_wk, pos, yaw, fp_start, fp_count) {
                    if enc_idx >= 0 {
                        self.bipeds[bi].encounter_idx = enc_idx;
                        self.bipeds[bi].squad_idx = local_sq as i16;
                        if let Some(n) = self.script_vm.original_counts.get_mut(sq_start + local_sq) {
                            *n = n.saturating_add(1);
                        }
                    }
                    spawned += 1;
                }
            }
        }
        spawned
    }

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
            if !b.active || b.health <= 0.0 || b.braindead || b.riding_obj_name_idx >= 0 || b.cmd_status >= 2 || !self.ai[i].enabled {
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
        let is_mp_map = pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id);

        for r in 0..n_active {
            let (idx, d2, in_view) = ranked[r];
            let tier = if !scheduler_enabled {
                count_30hz += 1;
                AiTier::Hz30
            } else if count_30hz < MAX_30HZ_AI && (is_mp_map || d2 <= RANGE_15M_WU_SQ || in_view) {
                count_30hz += 1;
                AiTier::Hz30
            } else if is_mp_map || d2 <= RANGE_40M_WU_SQ
                || ((self.ai[idx].alert_ticks > 0
                    || self.ai[idx].magic_sight_player_ticks > 0
                    || self.ai[idx].magic_sight_enc_ticks > 0)
                    && d2 <= 42.0 * 42.0)
            {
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
        let is_mp_bot = self.script_vm.mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID
            || self.script_vm.mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID;

        self.ai[idx].fire_cd = self.ai[idx].fire_cd.saturating_sub(dt_scale as u8);
        self.ai[idx].grenade_cd = self.ai[idx].grenade_cd.saturating_sub(dt_scale);
        self.ai[idx].alert_ticks = self.ai[idx].alert_ticks.saturating_sub(dt_scale);
        self.ai[idx].strafe_ticks = self.ai[idx].strafe_ticks.saturating_sub(dt_scale as u8);
        self.ai[idx].evade_ticks = self.ai[idx].evade_ticks.saturating_sub(dt_scale as u8);
        self.ai[idx].melee_cd = self.ai[idx].melee_cd.saturating_sub(dt_scale as u8);
        self.ai[idx].react_ticks = self.ai[idx].react_ticks.saturating_sub(dt_scale as u8);
        self.ai[idx].jump_cd = self.ai[idx].jump_cd.saturating_sub(dt_scale as u8);
        self.ai[idx].magic_sight_player_ticks = self.ai[idx].magic_sight_player_ticks.saturating_sub(dt_scale);
        self.ai[idx].magic_sight_enc_ticks = self.ai[idx].magic_sight_enc_ticks.saturating_sub(dt_scale);
        self.ai[idx].evade_cd = self.ai[idx].evade_cd.saturating_sub(dt_scale as u8);
        self.ai[idx].flee_ticks = self.ai[idx].flee_ticks.saturating_sub(dt_scale as u8);
        if self.ai[idx].flee_ticks == 0 {
            self.ai[idx].blind_panic = false;
        }
        if self.ai[idx].magic_sight_enc_ticks == 0 {
            self.ai[idx].magic_sight_enc = -1;
        }

        let (sy, cy) = sim_sin_cos(my_yaw);
        let fwd_xy = [cy, sy];
        let has_magic_player = self.ai[idx].magic_sight_player_ticks > 0;
        let has_magic_enc = self.ai[idx].magic_sight_enc_ticks > 0 && self.ai[idx].magic_sight_enc >= 0;
        let sight_range = actor_sight_range_wu(actor_kind, weapon_kind);
        let eff_sight = if has_magic_player || has_magic_enc { sight_range.max(60.0) } else { sight_range };
        let sight_range_sq = eff_sight * eff_sight;

        // OpenCE `actor_perception.c`: run LOS every tick when alerted/magic-sighted or seeking target,
        // and every 2nd tick otherwise so outdoor valley ambushes engage immediately!
        let do_los_scan = !scheduler_enabled
            || self.ai[idx].alert_ticks > 0
            || has_magic_player
            || has_magic_enc
            || ((self.tick_count as usize + idx) & 1) == 0
            || self.ai[idx].target_idx < 0;

        // AI vision raycasts against BSP terrain/walls + closed doors (`col.without_props()`),
        // NEVER trees/bushes/scenery foliage props (which blinded Covenant across `a30`!).
        let los_col = col.without_props();

        let mut best_seen: Option<(usize, f32, [f32; 3])> = None;
        if do_los_scan {
            // Utility-scored top-4 target selection (modern FPS squad director):
            // balances distance, CQB threat urgency, wounded/shield-broken finishing, and anti-dogpile spreading!
            let mut cands: [(usize, f32, f32, [f32; 3]); 4] = [(usize::MAX, f32::MAX, f32::MAX, [0.0; 3]); 4];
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
                if d2 > sight_range_sq || d2 < 1e-6 {
                    continue;
                }
                let is_magic_tgt = (has_magic_player && ti == self.player_index)
                    || (has_magic_enc && tb.encounter_idx == self.ai[idx].magic_sight_enc);
                // 1:1 OpenCE `actor_perception.c::actor_get_vision_distances` (`a30.map` actr cones):
                // - Central ±50° (`dot >= 0.64`): full `sight_range` (40 wu)
                // - Outer   ±70° (`dot >= 0.34`): 0.75 * `sight_range` (30 wu)
                // - Periph ±120° (`dot >= -0.50`): 6.5 wu
                // - Alerted, MP combat bot, or magic-sighted: full 360° awareness!
                if !is_magic_tgt && !is_mp_bot && self.ai[idx].alert_ticks == 0 && d2 > 4.5 * 4.5 {
                    let inv_xy = 1.0 / sqrtf_approx(dx * dx + dy * dy + 1e-6);
                    let dot_fwd = (dx * fwd_xy[0] + dy * fwd_xy[1]) * inv_xy;
                    let cone_max = if dot_fwd >= 0.64 {
                        sight_range
                    } else if dot_fwd >= 0.34 {
                        sight_range * 0.75
                    } else if dot_fwd >= -0.50 {
                        6.5
                    } else {
                        0.0
                    };
                    if d2 > cone_max * cone_max {
                        continue;
                    }
                }
                let dist = sqrtf_approx(d2);
                let mut score = dist;
                // Prioritize immediate close-quarters threats & wounded/shield-broken opponents!
                if dist < 5.5 {
                    score -= 4.0;
                }
                if (tb.max_shield > 0.0 && tb.shield <= 8.0) || tb.health < tb.max_health * 0.55 {
                    score -= 6.5;
                }
                // Sticky hysteresis for current target so bots finish kills cleanly
                if self.ai[idx].target_idx == ti as i16 {
                    score -= 3.2;
                }
                // Anti-dogpile squad distribution: spread fire across opposing bots instead of 5v1 tunneling the player!
                if is_mp_bot {
                    let mut ally_attackers = 0u32;
                    for oi in 0..MAX_BIPEDS {
                        if oi != idx && self.bipeds[oi].active && self.bipeds[oi].health > 0.0
                            && self.bipeds[oi].team == my_team && self.ai[oi].target_idx == ti as i16
                        {
                            ally_attackers += 1;
                        }
                    }
                    if ti == self.player_index {
                        score += (ally_attackers as f32) * 6.5;
                    } else {
                        score += (ally_attackers as f32) * 2.4;
                    }
                }
                if score >= cands[3].1 {
                    continue;
                }
                for slot in 0..4 {
                    if score < cands[slot].1 {
                        let mut k = 3;
                        while k > slot {
                            cands[k] = cands[k - 1];
                            k -= 1;
                        }
                        cands[slot] = (ti, score, dist, t_eye);
                        break;
                    }
                }
            }
            for &(ti, _score, dist, t_eye) in &cands {
                if ti == usize::MAX {
                    break;
                }
                let dir = [(t_eye[0] - my_eye[0]) / dist, (t_eye[1] - my_eye[1]) / dist, (t_eye[2] - my_eye[2]) / dist];
                let blocked = if !los_col.tris.is_empty() {
                    raycast_blocked_world(my_eye, dir, (dist - 0.25).max(0.1), los_col)
                } else {
                    false
                };
                if !blocked {
                    best_seen = Some((ti, dist, self.bipeds[ti].pos));
                    break;
                }
            }
        } else if self.ai[idx].seen_target && self.ai[idx].target_idx >= 0 {
            let ti = self.ai[idx].target_idx as usize;
            if ti < MAX_BIPEDS && self.bipeds[ti].active && self.bipeds[ti].health > 0.0 {
                let d = sqrtf_approx(dist_sq_3(my_pos, self.bipeds[ti].pos));
                if d <= eff_sight {
                    best_seen = Some((ti, d, self.bipeds[ti].pos));
                }
            }
        }

        // OpenCE `ai_magically_see_players` / `ai_magically_see_encounter`: even when terrain momentarily
        // occludes LOS, actor retains live target position and actively maneuvers into firing position!
        if best_seen.is_none() {
            if has_magic_player && self.bipeds[self.player_index].active && self.bipeds[self.player_index].health > 0.0 && self.bipeds[self.player_index].team != my_team {
                let pp = self.bipeds[self.player_index].pos;
                if dist_sq_3(my_pos, pp) <= 65.0 * 65.0 {
                    self.ai[idx].target_idx = self.player_index as i16;
                    self.ai[idx].last_known_pos = pp;
                    if self.ai[idx].alert_ticks < 180 {
                        self.ai[idx].alert_ticks = 180;
                    }
                }
            } else if has_magic_enc {
                let tenc = self.ai[idx].magic_sight_enc;
                let mut near_e: Option<(usize, f32, [f32; 3])> = None;
                for ti in 0..MAX_BIPEDS {
                    let tb = &self.bipeds[ti];
                    if tb.active && tb.health > 0.0 && tb.team != my_team && tb.encounter_idx == tenc {
                        let d2 = dist_sq_3(my_pos, tb.pos);
                        if d2 <= 65.0 * 65.0 && near_e.map_or(true, |(_, bd, _)| d2 < bd) {
                            near_e = Some((ti, d2, tb.pos));
                        }
                    }
                }
                if let Some((ti, _, tpos)) = near_e {
                    self.ai[idx].target_idx = ti as i16;
                    self.ai[idx].last_known_pos = tpos;
                    if self.ai[idx].alert_ticks < 180 {
                        self.ai[idx].alert_ticks = 180;
                    }
                }
            }
        }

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
            let switched_tgt = self.ai[idx].target_idx != ti as i16;
            if switched_tgt && !self.ai[idx].seen_target {
                // Human-like target acquisition reaction delay (prevents 0-frame aimbot snapping!)
                let base_react = match self.difficulty {
                    pack_format::campaign::Difficulty::Easy => 18u8,
                    pack_format::campaign::Difficulty::Normal => 13u8,
                    pack_format::campaign::Difficulty::Heroic => 7u8,
                    pack_format::campaign::Difficulty::Legendary => 3u8,
                };
                self.ai[idx].react_ticks = base_react + ((self.next_rand_u32() % 8) as u8);
            }
            self.ai[idx].target_idx = ti as i16;
            self.ai[idx].last_known_pos = tpos;
            self.ai[idx].alert_ticks = 240;
            // Squad alert (only notify nearby UNENGAGED allies within 8 wu so MP teams don't 5v1 dogpile the player!)
            let comm_r2 = if is_mp_bot { 7.5 * 7.5 } else { 18.0 * 18.0 };
            for ai_i in 0..MAX_BIPEDS {
                if ai_i == idx || ai_i == self.player_index {
                    continue;
                }
                if self.bipeds[ai_i].active
                    && self.bipeds[ai_i].health > 0.0
                    && self.bipeds[ai_i].team == my_team
                    && self.ai[ai_i].enabled
                    && !self.ai[ai_i].seen_target
                    && self.ai[ai_i].target_idx < 0
                    && dist_sq_3(my_pos, self.bipeds[ai_i].pos) <= comm_r2
                {
                    self.ai[ai_i].last_known_pos = tpos;
                    if self.ai[ai_i].alert_ticks < 150 {
                        self.ai[ai_i].alert_ticks = 150;
                    }
                    self.ai[ai_i].target_idx = ti as i16;
                }
            }
        } else if let Some(hpos) = heard_pos {
            self.ai[idx].last_known_pos = hpos;
            if self.ai[idx].alert_ticks < 180 {
                self.ai[idx].alert_ticks = 180;
            }
            if self.ai[idx].target_idx < 0 {
                let mut near_t: Option<(usize, f32)> = None;
                for ti in 0..MAX_BIPEDS {
                    let tb = &self.bipeds[ti];
                    if !tb.active || tb.health <= 0.0 || tb.team == my_team {
                        continue;
                    }
                    let d2 = dist_sq_3(tb.pos, hpos);
                    if d2 < 16.0 && near_t.map_or(true, |(_, bd)| d2 < bd) {
                        near_t = Some((ti, d2));
                    }
                }
                if let Some((ti, _)) = near_t {
                    self.ai[idx].target_idx = ti as i16;
                }
            }
        }

        if self.ai[idx].target_idx >= 0 {
            let ti = self.ai[idx].target_idx as usize;
            if ti >= MAX_BIPEDS || !self.bipeds[ti].active || self.bipeds[ti].health <= 0.0 {
                self.ai[idx].target_idx = -1;
            }
        }

        let mut danger_grenade: Option<[f32; 3]> = None;
        for p in &self.projectiles {
            if p.active
                && matches!(p.kind, ProjectileKind::FragGrenade | ProjectileKind::PlasmaGrenade)
                && p.stuck_biped != idx as i16
            {
                let gd2 = dist_sq_3(my_pos, p.pos);
                if gd2 <= 4.8 * 4.8 {
                    danger_grenade = Some(p.pos);
                    break;
                }
            }
        }
        if danger_grenade.is_some() && self.ai[idx].evade_ticks == 0 {
            self.ai[idx].evade_ticks = 16;
            self.ai[idx].strafe_dir = if (self.next_rand_u32() & 1) == 0 { 1 } else { -1 };
        }

        // OpenCE `actor_type_grunt.c:58-59`: Grunt bravery & rally depend directly on living nearby Elites!
        let mut nearby_elite = false;
        let mut nearby_elite_close = false;
        let mut recent_dead_elite = false;
        if actor_kind == 3 {
            for oi in 0..MAX_BIPEDS {
                if oi == idx || !self.bipeds[oi].active {
                    continue;
                }
                if self.bipeds[oi].team == TEAM_COVENANT && self.ai[oi].actor_kind == 2 {
                    let ed2 = dist_sq_3(my_pos, self.bipeds[oi].pos);
                    if self.bipeds[oi].health > 0.0 {
                        let elite_rallying = self.ai[oi].behavior != AiBehavior::TakeCover
                            && self.ai[oi].behavior != AiBehavior::Flee;
                        if ed2 < 14.0 * 14.0 && elite_rallying {
                            nearby_elite = true;
                        }
                        if ed2 < 6.5 * 6.5 && elite_rallying {
                            nearby_elite_close = true;
                        }
                    } else if ed2 < 14.0 * 14.0 && self.bipeds[oi].death_ticks < 240 {
                        recent_dead_elite = true;
                    }
                }
            }
        }

        // OpenCE `actor_type_elite.c:66-70`: Elite berserk charge on close-range shield pop or stuck needles/grenade!
        let stuck_proj = self.bipeds[idx].stuck_needles >= 3
            || self.projectiles.iter().any(|p| p.active && p.stuck_biped == idx as i16);
        if actor_kind == 2 && !self.bipeds[idx].berserk {
            let close_enemy = best_seen.map_or(false, |(_, d, _)| d < 6.5);
            if stuck_proj || (my_max_shield > 0.0 && my_shield <= 0.0 && close_enemy && self.bipeds[idx].shield_depleted_ticks > 36) {
                self.bipeds[idx].berserk = true;
                self.audio_queue.push_3d(pack_format::SoundId::ElitePain, my_pos, 0.95);
            }
        }
        // OpenCE `actor_type_grunt.c:66-71, 99-103`: Grunt panic on Elite death / stuck needles / heavy wounds,
        // rallying back to combat if a living Elite closes within 6.5 wu (unless in blind panic)!
        if actor_kind == 3 {
            if stuck_proj {
                self.ai[idx].flee_ticks = 150;
                self.ai[idx].blind_panic = true;
            } else if recent_dead_elite && !nearby_elite_close && self.ai[idx].flee_ticks == 0 {
                self.ai[idx].flee_ticks = 165;
                self.ai[idx].blind_panic = false;
            } else if my_health < 18.0 {
                self.ai[idx].flee_ticks = 120;
                self.ai[idx].blind_panic = true;
            } else if my_health < self.bipeds[idx].max_health * 0.45 && !nearby_elite && self.ai[idx].flee_ticks == 0 {
                self.ai[idx].flee_ticks = 120;
                self.ai[idx].blind_panic = false;
            }
            if nearby_elite_close && !self.ai[idx].blind_panic && self.ai[idx].flee_ticks > 0 {
                self.ai[idx].flee_ticks = 0; // Rallied by nearby living Elite!
            }
        }

        // OpenCE `actor_type_elite.c:92`: Elites combat-roll/evade when hit or aimed directly at!
        if actor_kind == 2 && !self.bipeds[idx].berserk && self.ai[idx].evade_ticks == 0 && self.ai[idx].evade_cd == 0 {
            if self.bipeds[idx].hit_flash_ticks >= 12 || (best_seen.map_or(false, |(_, d, _)| d > 3.5 && d < 14.0) && (self.next_rand_u32() % 100) < 4) {
                self.ai[idx].evade_ticks = 18;
                self.ai[idx].evade_cd = 78;
                self.ai[idx].strafe_dir = -self.ai[idx].strafe_dir;
            }
        }

        let prev_behavior = self.ai[idx].behavior;
        // OpenCE `actor_type_elite.c:104` & `actor_type_jackal.c:99`:
        // Elites duck-and-cover at <42% shield and STAY cowering behind cover until >=90% recharged!
        // Jackals cover/cower at <30% gauntlet shield until >=85% recharged (or flee if shattered at close range)!
        let cover_enter_frac = if actor_kind == 2 { 0.42f32 } else if actor_kind == 4 { 0.30f32 } else { 0.26f32 };
        let cover_emerge_frac = if actor_kind == 2 { 0.90f32 } else if actor_kind == 4 { 0.85f32 } else { 0.70f32 };
        // Modern Utility AI finish-check: MP Spartans in close CQB (<4.5 wu) or facing a shield-broken enemy
        // press the kill / melee finish instead of retreating into mutual shield-recharge stalemates!
        let press_cqb_finish = actor_kind == 7
            && best_seen.map_or(false, |(ti, d, _)| {
                d < 4.5 || (self.bipeds[ti].shield <= 8.0 && self.bipeds[ti].health < 55.0)
            });
        let new_behavior = if self.bipeds[idx].retreating {
            AiBehavior::Flee
        } else if self.bipeds[idx].berserk && (best_seen.is_some() || self.ai[idx].target_idx >= 0) {
            AiBehavior::Attack
        } else if self.ai[idx].alert_ticks == 0 && self.ai[idx].target_idx < 0 && !is_mp_bot {
            AiBehavior::Idle
        } else if actor_kind == 3 && self.ai[idx].flee_ticks > 0 {
            AiBehavior::Flee
        } else if actor_kind == 4 && my_shield <= 0.0 && best_seen.map_or(false, |(_, d, _)| d < 7.0) {
            AiBehavior::Flee
        } else if my_max_shield > 0.0 && !press_cqb_finish && my_shield < (my_max_shield * cover_enter_frac) {
            if prev_behavior != AiBehavior::TakeCover && (actor_kind == 2 || actor_kind == 7) {
                self.ai[idx].evade_ticks = 18;
                self.ai[idx].evade_cd = 65;
                self.ai[idx].strafe_dir = -self.ai[idx].strafe_dir;
            }
            AiBehavior::TakeCover
        } else if prev_behavior == AiBehavior::TakeCover
            && my_max_shield > 0.0
            && !press_cqb_finish
            && my_shield < (my_max_shield * cover_emerge_frac)
        {
            AiBehavior::TakeCover
        } else if best_seen.is_some() {
            AiBehavior::Attack
        } else {
            AiBehavior::MoveToFiringPos
        };
        self.ai[idx].behavior = new_behavior;

        // OpenCE crouch postures:
        // - Elites & Jackals crouch/cower during `TakeCover` (duck & cover until shields regenerate!)
        // - Jackals crouch behind their physical energy gauntlet shield while defending/advancing (`shield > 0`, not firing/flinching)
        // - Grunts crouch intermittently during steady mid-range bursts
        self.bipeds[idx].crouching = if new_behavior == AiBehavior::TakeCover {
            self.ai[idx].evade_ticks == 0
        } else if actor_kind == 4 && new_behavior == AiBehavior::Attack && my_shield > 0.0 && self.bipeds[idx].flinch_ticks == 0 {
            self.bipeds[idx].fire_anim_ticks == 0
        } else if actor_kind == 3 && new_behavior == AiBehavior::Attack {
            self.ai[idx].strafe_ticks > 16
        } else {
            false
        };

        let target_pos = if self.ai[idx].target_idx >= 0 {
            self.bipeds[self.ai[idx].target_idx as usize].pos
        } else {
            self.ai[idx].last_known_pos
        };

        let goal_pos: Option<[f32; 3]> = if let Some(gpos) = danger_grenade {
            let dx = my_pos[0] - gpos[0];
            let dy = my_pos[1] - gpos[1];
            let d = sqrtf_approx(dx * dx + dy * dy + 1e-4);
            let side = self.ai[idx].strafe_dir as f32;
            Some([
                my_pos[0] + (dx / d) * 4.5 + (-dy / d) * side * 2.0,
                my_pos[1] + (dy / d) * 4.5 + (dx / d) * side * 2.0,
                my_pos[2],
            ])
        } else {
            match new_behavior {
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
                    } else if self.ai[idx].fp_slice_count > 0 && my_team == TEAM_COVENANT {
                        // Halo CE encounter patrol/search: squads with firing positions (e.g. `lz_search`, `first_wave`)
                        // advance toward their assigned encounter positions rather than freezing at dropship LZ!
                        let ref_pt = self.bipeds[self.player_index].pos;
                        if dist_sq_3(my_pos, ref_pt) <= 45.0 * 45.0 {
                            if let Some(fp_idx) = self.pick_firing_pos(idx, ref_pt, firing_positions, false) {
                                let fpos = firing_positions[fp_idx].pos;
                                if dist_sq_3(my_pos, fpos) > 2.2 * 2.2 {
                                    Some(fpos)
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
                    let dx = my_pos[0] - target_pos[0];
                    let dy = my_pos[1] - target_pos[1];
                    let d = sqrtf_approx(dx * dx + dy * dy + 1e-4);
                    Some([my_pos[0] + (dx / d) * 4.5, my_pos[1] + (dy / d) * 4.5, my_pos[2]])
                }
                AiBehavior::TakeCover => {
                    if let Some(fp_idx) = self.pick_firing_pos(idx, target_pos, firing_positions, true) {
                        self.ai[idx].chosen_fp = fp_idx as i16;
                        Some(firing_positions[fp_idx].pos)
                    } else if best_seen.is_none() {
                        self.bipeds[idx].vel[0] *= 0.35;
                        self.bipeds[idx].vel[1] *= 0.35;
                        None
                    } else {
                        let dx = my_pos[0] - target_pos[0];
                        let dy = my_pos[1] - target_pos[1];
                        let base_ang = lib_atan2(dy, dx);
                        let t_eye = [target_pos[0], target_pos[1], target_pos[2] + 0.62];
                        let offsets: [f32; 6] = [0.0, 0.9, -0.9, 1.65, -1.65, 2.3];
                        let mut best_cov = [my_pos[0] + cy * 3.0, my_pos[1] + sy * 3.0, my_pos[2]];
                        let mut found_los_break = false;
                        for &ang_off in &offsets {
                            let (sa, ca) = sim_sin_cos(base_ang + ang_off);
                            let cand = [my_pos[0] + ca * 4.0, my_pos[1] + sa * 4.0, my_pos[2]];
                            let c_eye = [cand[0], cand[1], cand[2] + 0.50];
                            let cdx = t_eye[0] - c_eye[0];
                            let cdy = t_eye[1] - c_eye[1];
                            let cdz = t_eye[2] - c_eye[2];
                            let cd = sqrtf_approx(cdx * cdx + cdy * cdy + cdz * cdz).max(0.1);
                            if !col.tris.is_empty()
                                && raycast_blocked_world(c_eye, [cdx / cd, cdy / cd, cdz / cd], (cd - 0.3).max(0.1), col)
                            {
                                best_cov = cand;
                                found_los_break = true;
                                break;
                            }
                        }
                        if !found_los_break {
                            let (sa, ca) = sim_sin_cos(base_ang + (self.ai[idx].strafe_dir as f32) * 0.7);
                            best_cov = [my_pos[0] + ca * 3.8, my_pos[1] + sa * 3.8, my_pos[2]];
                        }
                        Some(best_cov)
                    }
                }
                AiBehavior::MoveToFiringPos => {
                    if let Some(fp_idx) = self.pick_firing_pos(idx, target_pos, firing_positions, false) {
                        self.ai[idx].chosen_fp = fp_idx as i16;
                        Some(firing_positions[fp_idx].pos)
                    } else if is_mp_bot {
                        let lkp = self.ai[idx].last_known_pos;
                        let lkp_valid = self.ai[idx].alert_ticks > 0
                            && dist_sq_3(my_pos, lkp) > 2.5 * 2.5
                            && dist_sq_3(lkp, self.ai[idx].home_pos) > 1.5 * 1.5
                            && (lkp[0].abs() + lkp[1].abs()) > 0.5;
                        if lkp_valid {
                            Some(lkp)
                        } else {
                            self.ai[idx].alert_ticks = 0;
                            // Dynamic squad map-control + active skirmish convergence:
                            // Find the nearest live opposing combatant (preferring opposing bots or active fights)
                            // and route either to a flanking point near the fight or a contested mid-map waypoint!
                            let role = idx % 3;
                            let mut hunt_pt: Option<[f32; 3]> = None;
                            if role != 2 || (self.ai[idx].patrol_wp & 1) == 1 {
                                let mut best_ed2 = f32::MAX;
                                for oi in 0..MAX_BIPEDS {
                                    let ob = &self.bipeds[oi];
                                    if !ob.active || ob.health <= 0.0 || ob.team == my_team {
                                        continue;
                                    }
                                    let mut score_d2 = dist_sq_3(my_pos, ob.pos);
                                    // Slightly prefer hunting other bots for dynamic teamfights across the map
                                    if oi == self.player_index {
                                        score_d2 *= 1.35;
                                    }
                                    if score_d2 < best_ed2 {
                                        best_ed2 = score_d2;
                                        // Add subtle lateral flank offset so bots sweep around ridges rather than single-file conga lines!
                                        let flank = if role == 1 { (self.ai[idx].strafe_dir as f32) * 4.0 } else { 0.0 };
                                        hunt_pt = Some([ob.pos[0] + flank, ob.pos[1] - flank * 0.6, ob.pos[2]]);
                                    }
                                }
                            }
                            if let Some(hp) = hunt_pt {
                                Some(hp)
                            } else if let Some(cp) = mp_control_point(self.script_vm.mission_id, self.ai[idx].patrol_wp) {
                                if dist_sq_3(my_pos, cp) < 3.5 * 3.5 {
                                    self.ai[idx].patrol_wp = self.ai[idx].patrol_wp.wrapping_add(1 + (self.next_rand_u32() % 3) as u8);
                                }
                                mp_control_point(self.script_vm.mission_id, self.ai[idx].patrol_wp)
                            } else {
                                Some(my_pos)
                            }
                        }
                    } else {
                        Some(self.ai[idx].last_known_pos)
                    }
                }
                AiBehavior::Attack => {
                    let dx = target_pos[0] - my_pos[0];
                    let dy = target_pos[1] - my_pos[1];
                    let dist = sqrtf_approx(dx * dx + dy * dy + 1e-4);
                    // Real Halo CE `actor_firing_position.c`: at long range (>8 wu), advance toward best encounter firing position!
                    let long_fp = if dist > 8.0 && self.ai[idx].fp_slice_count > 0 {
                        self.pick_firing_pos(idx, target_pos, firing_positions, false)
                    } else {
                        None
                    };
                    if let Some(fp_idx) = long_fp {
                        self.ai[idx].chosen_fp = fp_idx as i16;
                        Some(firing_positions[fp_idx].pos)
                    } else {
                        if self.ai[idx].strafe_ticks == 0 {
                            self.ai[idx].strafe_dir = -self.ai[idx].strafe_dir;
                            self.ai[idx].strafe_ticks = 18 + (self.next_rand_u32() % 32) as u8;
                        }
                        let side = self.ai[idx].strafe_dir as f32;
                        let nx = dx / dist;
                        let ny = dy / dist;
                        // Modern FPS Utility-AI spacing with squad roles, wounded-target push, & CQB melee rush!
                        let role = idx % 3; // 0 = Assault/Bruiser, 1 = Flanker, 2 = Suppressor/Marksman
                        let can_melee = actor_kind != 3 && actor_kind != 4; // Spartans, Elites, Marines, Hunters melee up close!
                        let tgt_low_shield = best_seen.map_or(false, |(ti, _, _)| {
                            (self.bipeds[ti].max_shield > 0.0 && self.bipeds[ti].shield <= 10.0)
                                || self.bipeds[ti].health < 45.0
                        });
                        let (ideal_min, ideal_max) = match weapon_kind {
                            4 => (12.0f32, 34.0f32), // Sniper: mid-long overwatch
                            1 => (5.5f32, 13.0f32),  // M6D Pistol: crisp mid-range duelist
                            _ => match role {
                                0 => (3.0f32, 7.5f32),  // Assault/Bruiser: closes aggressively into CQB!
                                1 => (4.0f32, 9.2f32),  // Flanker: active wide diagonal angles
                                _ => (4.8f32, 10.5f32), // Suppressor: mid-range crossfire anchor
                            },
                        };
                        let wants_melee_rush = can_melee
                            && self.ai[idx].melee_cd == 0
                            && ((weapon_kind != 4 && (dist < 3.5 || (dist < 4.6 && tgt_low_shield)))
                                || (weapon_kind == 4 && dist < 2.6));
                        let (push, strafe_w) = if self.bipeds[idx].berserk {
                            (1.25, 0.20)
                        } else if wants_melee_rush {
                            // Weaving CQB melee rush: closes right into <= 2.05 wu melee range instead of backing away!
                            (1.18, 0.30)
                        } else if actor_kind == 4 && my_shield > 0.0 {
                            if dist > 12.0 { (0.35, 0.75) } else if dist < 5.0 { (-0.30, 0.80) } else { (0.05, 0.72) }
                        } else if self.ai[idx].evade_ticks > 0 {
                            (-0.25, 1.15)
                        } else if tgt_low_shield && weapon_kind != 4 && dist < 22.0 && (my_max_shield == 0.0 || my_shield >= my_max_shield * 0.20) {
                            // Press the advantage hard to finish a shield-broken enemy before their shields recharge!
                            (0.95, 0.42)
                        } else if dist > ideal_max + 6.0 {
                            // Close distance briskly at a flanking diagonal
                            (0.85, if role == 1 { 0.72 } else { 0.52 })
                        } else if dist > ideal_max {
                            (0.58, if role == 1 { 0.88 } else { 0.72 })
                        } else if dist < ideal_min {
                            // Backpedal & strafe to preserve weapon range (outside CQB melee threshold)
                            (-0.45, 0.92)
                        } else {
                            // Inside optimal range: crisp lateral strafe & crossfire weaving
                            (if role == 0 { 0.16 } else { 0.0 }, if role == 1 { 1.05 } else { 0.95 })
                        };
                        // Occasional natural Halo CE combat strafe-jump for Spartan bots in open duels
                        if actor_kind == 7
                            && weapon_kind != 4
                            && self.bipeds[idx].on_ground
                            && self.ai[idx].jump_cd == 0
                            && dist > 3.5
                            && dist < 16.0
                            && (self.next_rand_u32() % 100) < 6
                        {
                            self.bipeds[idx].vel[2] = 2.95;
                            self.bipeds[idx].on_ground = false;
                            self.ai[idx].jump_cd = 95 + ((self.next_rand_u32() % 75) as u8);
                        }
                        Some([
                            my_pos[0] + (nx * push - ny * side * strafe_w) * 2.4,
                            my_pos[1] + (ny * push + nx * side * strafe_w) * 2.4,
                            my_pos[2],
                        ])
                    }
                }
            }
        };

        if let Some(gp) = goal_pos {
            let mut nav_node = self.ai[idx].nav_node;
            let waypoint = if new_behavior != AiBehavior::Attack
                && danger_grenade.is_none()
                && dist_sq_3(my_pos, gp) > 2.5 * 2.5
                && !nav_nodes.is_empty()
            {
                compute_nav_waypoint_with_doors_col(my_pos, gp, nav_nodes, &self.machines, &mut nav_node, col)
            } else {
                gp
            };
            self.ai[idx].nav_node = nav_node;
            self.ai[idx].next_waypoint = waypoint;
            self.ai[idx].has_waypoint = true;

            let mut dx = waypoint[0] - my_pos[0];
            let mut dy = waypoint[1] - my_pos[1];
            let d = sqrtf_approx(dx * dx + dy * dy);
            let spd = actor_move_speed_wu(actor_kind, new_behavior, self.ai[idx].evade_ticks > 0);

            if d > 0.2 {
                let mut sep_x = 0.0f32;
                let mut sep_y = 0.0f32;
                for v in &self.vehicles {
                    if !v.active {
                        continue;
                    }
                    let vx = my_pos[0] - v.pos[0];
                    let vy = my_pos[1] - v.pos[1];
                    let vd2 = vx * vx + vy * vy;
                    if vd2 > 1e-4 && vd2 < 2.4 * 2.4 {
                        let vd = sqrtf_approx(vd2);
                        let push = (2.4 - vd) / 2.4;
                        sep_x += (vx / vd) * push * 2.2;
                        sep_y += (vy / vd) * push * 2.2;
                    }
                }
                for oi in 0..MAX_BIPEDS {
                    if oi == idx || !self.bipeds[oi].active || self.bipeds[oi].health <= 0.0 {
                        continue;
                    }
                    let ox = my_pos[0] - self.bipeds[oi].pos[0];
                    let oy = my_pos[1] - self.bipeds[oi].pos[1];
                    let od2 = ox * ox + oy * oy;
                    let sep_r = if self.bipeds[oi].team == my_team && is_mp_bot { 2.25f32 } else { 0.95f32 };
                    if od2 > 1e-4 && od2 < sep_r * sep_r {
                        let od = sqrtf_approx(od2);
                        let push = (sep_r - od) / sep_r;
                        sep_x += (ox / od) * push * 1.35;
                        sep_y += (oy / od) * push * 1.35;
                    }
                }
                dx = dx / d + sep_x;
                dy = dy / d + sep_y;

                let moved_sq = dist_sq_3(my_pos, self.ai[idx].prev_pos);
                if moved_sq < 0.0018 {
                    self.ai[idx].stuck_ticks = self.ai[idx].stuck_ticks.saturating_add(dt_scale as u8);
                } else {
                    self.ai[idx].stuck_ticks = 0;
                }
                if self.ai[idx].stuck_ticks >= 6 {
                    if self.ai[idx].stuck_ticks == 6 || self.ai[idx].stuck_ticks == 18 {
                        self.ai[idx].strafe_dir = -self.ai[idx].strafe_dir;
                        if is_mp_bot && self.ai[idx].stuck_ticks >= 18 {
                            self.ai[idx].patrol_wp = self.ai[idx].patrol_wp.wrapping_add(1);
                        }
                    }
                    let side = self.ai[idx].strafe_dir as f32;
                    let tx = -dy * side;
                    let ty = dx * side;
                    dx = dx * 0.25 + tx * 1.35;
                    dy = dy * 0.25 + ty * 1.35;
                    if self.bipeds[idx].on_ground && self.ai[idx].stuck_ticks >= 9 {
                        self.bipeds[idx].vel[2] = 2.65;
                        self.bipeds[idx].on_ground = false;
                        self.ai[idx].stuck_ticks = 0;
                    }
                }

                let fl = sqrtf_approx(dx * dx + dy * dy).max(1e-4);
                let nx = dx / fl;
                let ny = dy / fl;
                self.bipeds[idx].vel[0] = nx * spd;
                self.bipeds[idx].vel[1] = ny * spd;
                self.bipeds[idx].wake();

                if new_behavior == AiBehavior::Flee && prev_behavior != AiBehavior::Flee {
                    self.audio_queue.push_3d(pack_format::SoundId::GruntFlee, self.bipeds[idx].pos, 0.9);
                }
                if new_behavior != AiBehavior::Attack && best_seen.is_none() {
                    let want_yaw = lib_atan2(ny, nx);
                    let dyaw = wrap_angle_pi(want_yaw - self.bipeds[idx].yaw);
                    let max_turn = 0.28 * (dt_scale as f32);
                    self.bipeds[idx].yaw = wrap_angle_pi(self.bipeds[idx].yaw + dyaw.clamp(-max_turn, max_turn));
                }
            } else {
                self.bipeds[idx].vel[0] *= 0.4;
                self.bipeds[idx].vel[1] *= 0.4;
                self.ai[idx].stuck_ticks = 0;
            }
        }
        self.ai[idx].prev_pos = my_pos;

        if let Some((ti, dist, _tpos)) = best_seen {
            let t_eye = self.bipeds[ti].eye_pos();
            let t_vel = self.bipeds[ti].vel;
            let vs_player = ti == self.player_index;
            let (burst_len, shot_interval, base_pause_cd, bolt_speed, base_spread) = match weapon_kind {
                4 => (1u8, 22u8, 78u8, 46.0f32, 0.105f32), // Sniper Rifle: deliberate high-velocity single shots
                5 => (3u8, 6u8, 74u8, 12.0f32, 0.200f32),  // Covenant Needler: 3-needle bursts
                2 => (3u8, 6u8, 58u8, if vs_player { 10.5f32 } else { 14.5f32 }, 0.210f32), // Plasma Rifle
                3 => (2u8, 9u8, 64u8, if vs_player { 9.0f32 } else { 13.0f32 }, 0.220f32),  // Plasma Pistol
                0 => (3u8, 5u8, 56u8, if vs_player { 18.0f32 } else { 26.0f32 }, 0.210f32), // Assault Rifle
                1 => (2u8, 10u8, 58u8, if vs_player { 21.0f32 } else { 30.0f32 }, 0.165f32), // M6D Pistol
                _ => (3u8, 7u8, 56u8, if vs_player { 16.0f32 } else { 24.0f32 }, 0.200f32),
            };
            let diff_lead = if vs_player {
                match self.difficulty {
                    pack_format::campaign::Difficulty::Easy => 0.12f32,
                    pack_format::campaign::Difficulty::Normal => 0.28f32,
                    pack_format::campaign::Difficulty::Heroic => 0.65f32,
                    pack_format::campaign::Difficulty::Legendary => 0.92f32,
                }
            } else {
                // Bot-vs-Bot / AI-vs-AI: accurately lead strafing targets so firefights resolve cleanly!
                0.92f32
            };
            let lead_skill = if !vs_player {
                0.90 * diff_lead
            } else {
                match actor_kind {
                    7 => 0.78 * diff_lead,
                    2 => 0.72 * diff_lead,
                    0 | 5 | 6 | 9 => 0.62 * diff_lead,
                    _ => 0.38 * diff_lead,
                }
            };
            let lead_t = (dist / bolt_speed).clamp(0.0, 0.75) * lead_skill;
            let aim_x = t_eye[0] + t_vel[0] * lead_t;
            let aim_y = t_eye[1] + t_vel[1] * lead_t;
            let aim_z = (t_eye[2] - 0.10) + t_vel[2] * lead_t * 0.5;
            let dx = aim_x - my_eye[0];
            let dy = aim_y - my_eye[1];
            let dz = aim_z - my_eye[2];

            let want_yaw = lib_atan2(dy, dx);
            let dyaw = wrap_angle_pi(want_yaw - self.bipeds[idx].yaw);
            let max_turn = 0.42 * (dt_scale as f32);
            self.bipeds[idx].yaw = wrap_angle_pi(self.bipeds[idx].yaw + dyaw.clamp(-max_turn, max_turn));

            if new_behavior == AiBehavior::Attack {
                let can_melee = actor_kind != 3 && actor_kind != 4;
                if can_melee && dist <= 2.05 && self.ai[idx].melee_cd == 0 {
                    self.ai[idx].melee_cd = match self.difficulty {
                        pack_format::campaign::Difficulty::Easy => 52,
                        pack_format::campaign::Difficulty::Normal => 44,
                        pack_format::campaign::Difficulty::Heroic => 36,
                        pack_format::campaign::Difficulty::Legendary => 30,
                    };
                    let dmg = if ti == self.player_index {
                        let scale = if actor_kind == 7 {
                            self.difficulty.enemy_damage_scale().clamp(0.65, 1.75)
                        } else {
                            self.enemy_damage_multiplier()
                        };
                        26.0 * scale
                    } else {
                        // Decisive Halo CE melee finisher in AI-vs-AI duels!
                        52.0
                    };
                    let ps = self.bipeds[ti].shield;
                    let ph = self.bipeds[ti].health;
                    self.bipeds[ti].apply_damage_ext(dmg, false);
                    let inv_d = 1.0 / dist.max(0.1);
                    self.bipeds[ti].vel[0] += dx * inv_d * 2.8;
                    self.bipeds[ti].vel[1] += dy * inv_d * 2.8;
                    self.bipeds[ti].vel[2] += 0.45;
                    if ti == self.player_index {
                        self.last_damage_dir = [-dx * inv_d, -dy * inv_d];
                        self.last_damage_ticks = 24;
                    } else if self.ai[ti].enabled && self.bipeds[ti].health > 0.0 {
                        self.ai[ti].alert_ticks = 300;
                        self.ai[ti].target_idx = idx as i16;
                        self.ai[ti].last_known_pos = my_pos;
                    }
                    self.emit_damage_audio(ti, ps, ph);
                    self.audio_queue.push_3d(pack_format::SoundId::MeleeImpact, t_eye, 0.95);
                    if ph > 0.0 && self.bipeds[ti].health <= 0.0 {
                        self.record_kill_and_blood(idx, ti, col);
                    } else if self.bipeds[ti].shield <= 0.0 {
                        let is_al = self.bipeds[ti].has_alien_blood();
                        self.spawn_blood_splatter(t_eye, is_al, false, col);
                    }
                    self.bipeds[idx].fire_anim_ticks = 12;
                    return;
                }

                let gren_chance = if is_mp_bot {
                    18u32
                } else {
                    match self.difficulty {
                        pack_format::campaign::Difficulty::Easy => 5u32,
                        pack_format::campaign::Difficulty::Normal => 12u32,
                        pack_format::campaign::Difficulty::Heroic => 22u32,
                        pack_format::campaign::Difficulty::Legendary => 34u32,
                    }
                };
                let mut ally_near_blast = false;
                if self.bipeds[idx].grenades > 0 && self.ai[idx].grenade_cd == 0 && dist >= 2.8 && dist <= 15.0 {
                    let tp = self.bipeds[ti].pos;
                    for oi in 0..MAX_BIPEDS {
                        if oi != idx && self.bipeds[oi].active && self.bipeds[oi].health > 0.0 && self.bipeds[oi].team == my_team {
                            if dist_sq_3(self.bipeds[oi].pos, tp) < 2.6 * 2.6 {
                                ally_near_blast = true;
                                break;
                            }
                        }
                    }
                }
                if !ally_near_blast
                    && self.bipeds[idx].grenades > 0
                    && self.ai[idx].grenade_cd == 0
                    && (self.ai[idx].react_ticks == 0 || !is_mp_bot)
                    && dist >= 2.8
                    && dist <= 15.0
                {
                    let roll = self.next_rand_u32() % 100;
                    if roll < gren_chance {
                        self.bipeds[idx].grenades -= 1;
                        self.ai[idx].grenade_cd = match self.difficulty {
                            pack_format::campaign::Difficulty::Easy => 720,
                            pack_format::campaign::Difficulty::Normal => 600,
                            pack_format::campaign::Difficulty::Heroic => 420,
                            pack_format::campaign::Difficulty::Legendary => 300,
                        };
                        let inv_d = 1.0 / dist.max(0.1);
                        let speed = (dist * 1.15).clamp(4.8, 8.6);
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
                        let gkind = if my_team == TEAM_COVENANT && actor_kind != 7 {
                            ProjectileKind::PlasmaGrenade
                        } else {
                            ProjectileKind::FragGrenade
                        };
                        let _ = self.spawn_projectile(
                            gkind,
                            idx as u16,
                            gpos,
                            gvel,
                            70,
                        );
                        self.emit_sound(gpos, 10.0, my_team);
                        stats.grenades_thrown += 1;
                        return;
                    } else {
                        self.ai[idx].grenade_cd = if is_mp_bot { 45 } else { 15 };
                    }
                }

                if self.ai[idx].fire_cd == 0 && self.ai[idx].react_ticks == 0 && self.bipeds[idx].flinch_ticks == 0 && dyaw.abs() < 0.55 {
                    // Authentic Halo CE simultaneous-attacker director cap against the player so large squads
                    // stagger their bursts instead of melting Chief in unison!
                    let max_p_shots = match self.difficulty {
                        pack_format::campaign::Difficulty::Easy => 1usize,
                        pack_format::campaign::Difficulty::Normal => 2usize,
                        pack_format::campaign::Difficulty::Heroic => 3usize,
                        pack_format::campaign::Difficulty::Legendary => 4usize,
                    };
                    if ti == self.player_index && stats.player_shots_fired >= max_p_shots {
                        self.ai[idx].fire_cd = 10 + (self.next_rand_u32() % 14) as u8;
                        return;
                    }
                    // Dual-profile FPS pacing:
                    // - vs Player: fair, readable, dodgeable Halo CE difficulty curve!
                    // - vs Bots/AI: tighter aim & brisker cadence so teammates & enemies engage dynamically and score kills!
                    let (spread_mul, pause_mul, extra_burst) = if ti == self.player_index {
                        match self.difficulty {
                            pack_format::campaign::Difficulty::Easy => (1.85f32, 1.65f32, 0u8),
                            pack_format::campaign::Difficulty::Normal => (1.35f32, 1.22f32, 0u8),
                            pack_format::campaign::Difficulty::Heroic => (0.90f32, 0.88f32, 1u8),
                            pack_format::campaign::Difficulty::Legendary => (0.62f32, 0.62f32, 1u8),
                        }
                    } else {
                        (0.24f32, 0.34f32, if weapon_kind == 4 { 0u8 } else { 3u8 })
                    };
                    let diff_scale = spread_mul;
                    let pause_cd = ((base_pause_cd as f32) * pause_mul).clamp(14.0, 130.0) as u8;
                    if self.ai[idx].burst_rem == 0 {
                        self.ai[idx].burst_rem = burst_len.saturating_add(extra_burst);
                    }

                    let spread = base_spread * diff_scale;
                    let spread_x = (self.next_rand_f32() - 0.5) * spread;
                    let spread_y = (self.next_rand_f32() - 0.5) * spread;
                    let spread_z = (self.next_rand_f32() - 0.5) * (spread * 0.65);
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
                    let pkind = if weapon_kind == 5 {
                        ProjectileKind::Needle
                    } else if weapon_kind == 2 || weapon_kind == 3 {
                        ProjectileKind::PlasmaBolt
                    } else {
                        ProjectileKind::Bullet
                    };
                    let pvel = [dir[0] * bolt_speed, dir[1] * bolt_speed, dir[2] * bolt_speed];
                    let life_ticks: u16 = if weapon_kind == 4 { 100 } else { 96 };
                    let _ = self.spawn_projectile(pkind, idx as u16, muzzle, pvel, life_ticks);
                    if (self.tick_count & 7) == 0 {
                        self.emit_sound(muzzle, 26.0, my_team);
                    }
                    if weapon_kind == 4 {
                        // Visible white-cyan sniper vapor trail so players can spot & counter-snipe!
                        for si in 1..=5usize {
                            let d_s = (si as f32) * 3.0;
                            self.spawn_particle(
                                [muzzle[0] + dir[0] * d_s, muzzle[1] + dir[1] * d_s, muzzle[2] + dir[2] * d_s],
                                [0.0, 0.0, 0.1],
                                0xD0FF_F4DC,
                                0.045,
                                14,
                            );
                        }
                    }
                    self.bipeds[idx].fire_anim_ticks = 8;
                    let asid = match weapon_kind {
                        4 => pack_format::SoundId::SniperFire,
                        5 => pack_format::SoundId::NeedlerFire,
                        2 => pack_format::SoundId::PlasmaRifleFire,
                        3 => pack_format::SoundId::PlasmaPistolFire,
                        1 => pack_format::SoundId::PistolFire,
                        _ => pack_format::SoundId::AssaultRifleFire,
                    };
                    self.audio_queue.push_3d(asid, muzzle, 0.8);

                    let flash_col = if weapon_kind == 5 { 0x90FF_50FF } else if weapon_kind >= 2 { 0x90FF_D048 } else { 0x7850_C8F0 };
                    self.spawn_particle(muzzle, [0.0, 0.0, 0.10], flash_col, 0.030, 1);
                    self.emit_sound(muzzle, 14.0, my_team);
                    stats.shots_fired += 1;
                    if ti == self.player_index {
                        stats.player_shots_fired += 1;
                    }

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

            // Exact ChupathingyCE `action_obey.c` + `ai_script.c:4377`:
            // `cmd_status == 2` (`_obey_metadata_waiting_for_advance_notification_bit`) MUST persist across
            // loop body atoms until `AdvanceCommandList` (`cmd_told_to_advance`) consumes it!
            match atom.atom_type {
                0 => {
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
                    if let Some(goal) = pt_at(atom.p1) {
                        let dx = goal[0] - my_pos[0];
                        let dy = goal[1] - my_pos[1];
                        let d2 = dx * dx + dy * dy;
                        let tol = self.bipeds[bi].cmd_radius.min(0.25).max(0.14);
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
                    // `_ai_atom_wait`: 0=alerted, 1=visible enemy, 2=told to advance
                    self.bipeds[bi].vel[0] *= 0.4;
                    self.bipeds[bi].vel[1] *= 0.4;
                    let dx = player_pos[0] - my_pos[0];
                    let dy = player_pos[1] - my_pos[1];
                    if dx * dx + dy * dy < 64.0 {
                        self.bipeds[bi].yaw = lib_atan2(dy, dx);
                    }
                    let done = match atom.modifier {
                        0 => self.ai[bi].alert_ticks > 0,
                        1 => self.ai[bi].target_idx >= 0,
                        2 => {
                            if self.bipeds[bi].cmd_told_to_advance {
                                self.bipeds[bi].cmd_told_to_advance = false;
                                self.bipeds[bi].cmd_status = 3;
                                true
                            } else {
                                self.bipeds[bi].cmd_status = 2;
                                false
                            }
                        }
                        _ => true,
                    };
                    if done {
                        self.bipeds[bi].cmd_step += 1;
                    }
                }
                20 => {
                    // `_ai_atom_loop` (`action_obey.c:1380-1424`):
                    // modifier == 1 => loop only until told to advance, setting status=2 while looping!
                    let mut do_loop = true;
                    if atom.modifier == 1 {
                        do_loop = !self.bipeds[bi].cmd_told_to_advance;
                        self.bipeds[bi].cmd_told_to_advance = false;
                        self.bipeds[bi].cmd_status = if do_loop { 2 } else { 3 };
                    }
                    if do_loop
                        && atom.cmd_index >= 0
                        && (atom.cmd_index as u16) < cl.cmd_count
                        && (atom.cmd_index as usize) != step
                    {
                        self.bipeds[bi].cmd_step = atom.cmd_index as u16;
                    } else {
                        self.bipeds[bi].cmd_step += 1;
                    }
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
