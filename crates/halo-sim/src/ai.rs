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
pub const TEAM_FLOOD: u8 = 2;
pub const ACTOR_MARINE: u8 = 0;
pub const ACTOR_CREWMAN: u8 = 1;
pub const ACTOR_ELITE: u8 = 2;
pub const ACTOR_GRUNT: u8 = 3;
pub const ACTOR_JACKAL: u8 = 4;
pub const ACTOR_CAPTAIN: u8 = 5;
pub const ACTOR_MARINE_UNARMORED: u8 = 6;
pub const ACTOR_SPARTAN_BOT: u8 = 7;
pub const ACTOR_HUNTER: u8 = 8;
pub const ACTOR_JOHNSON: u8 = 9;
pub const ACTOR_FLOOD_COMBAT_HUMAN: u8 = 10;
pub const ACTOR_FLOOD_COMBAT_ELITE: u8 = 11;
pub const ACTOR_FLOOD_CARRIER: u8 = 12;
pub const ACTOR_FLOOD_INFECTION: u8 = 13;

/// True for all authentic Covenant combatant archetypes (never human Marines/Crewmen/Spartan bots).
#[inline]
pub const fn is_covenant_actor(actor_kind: u8) -> bool {
    matches!(actor_kind, ACTOR_ELITE | ACTOR_GRUNT | ACTOR_JACKAL | ACTOR_HUNTER)
}

/// True for all Halo CE Flood parasite archetypes (Combat Human/Elite, Carrier, Infection).
#[inline]
pub const fn is_flood_actor(actor_kind: u8) -> bool {
    matches!(
        actor_kind,
        ACTOR_FLOOD_COMBAT_HUMAN
            | ACTOR_FLOOD_COMBAT_ELITE
            | ACTOR_FLOOD_CARRIER
            | ACTOR_FLOOD_INFECTION
    )
}

/// True for bipedal Flood Combat Forms (Human & Shielded Elite) capable of weapons, leaps, and whip-melee.
#[inline]
pub const fn is_flood_combat_actor(actor_kind: u8) -> bool {
    matches!(actor_kind, ACTOR_FLOOD_COMBAT_HUMAN | ACTOR_FLOOD_COMBAT_ELITE)
}

/// True for hostile Firefight enemy factions (Covenant on `ff_halo`, Flood on `ff_spark`).
#[inline]
pub const fn is_firefight_enemy_team(team: u8) -> bool {
    team == TEAM_COVENANT || team == TEAM_FLOOD
}

/// Enforce Halo CE Covenant arsenal law: Covenant AI NEVER wield human weapons (`AR`, `Pistol`,
/// `Sniper`, `Rocket`, `Shotgun`). Only Plasma Rifle (`2`), Plasma Pistol (`3`), and Needler (`5`)
/// are permitted for Covenant actors (Hunters fire their built-in Fuel Rod Cannon).
#[inline]
pub const fn sanitize_covenant_weapon(actor_kind: u8, weapon_kind: u8) -> u8 {
    if !is_covenant_actor(actor_kind) {
        return weapon_kind;
    }
    match weapon_kind {
        2 | 3 | 5 => weapon_kind,
        _ => if actor_kind == ACTOR_ELITE { 2 } else { 3 },
    }
}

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
    /// Chosen firing position index (nav node in online Firefight, which has no scripted firing positions) (`-1` = none).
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
    /// Rolling net-displacement anchor (catches rail-sliding and nav-node ping-pong stuck loops).
    pub progress_pos: [f32; 3],
    pub progress_ticks: u8,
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
    /// OpenCE `actor_perception.c:3389-3412` (`actor->emotions.perceived_danger`): drives Elite reticle-aim evade roll.
    pub perceived_danger: f32,
    /// OpenCE `target_last_visible_time` delta: ticks since target was last seen (drives Uncover/flush-grenade/Search).
    pub lost_sight_ticks: u16,
    /// OpenCE `special_fire_delay` cooldown (e.g. 150 ticks = 5.0 s for Jackal Overcharged Plasma Pistol).
    pub special_fire_cd: u16,
    /// Active weapon charge windup timer (Jackal Overcharged EMP green glow / Hunter Fuel Rod charge glow).
    pub charge_windup_ticks: u8,
    /// Hunter committed Matador shield-bash charge lunge timer (`> 0`: rushes along `lunge_yaw`).
    pub lunge_ticks: u8,
    /// Hunter post-smash recovery pause (`> 0`: holds `lunge_yaw` exposing orange back weak-spot!).
    pub lunge_recover_ticks: u8,
    /// Locked heading of Hunter's committed Matador shield-bash lunge.
    pub lunge_yaw: f32,
    /// OpenCE `actor_action_handle_surprise` startle delay when an unaware actor is ambushed.
    pub surprise_ticks: u8,
    /// Throttles firing-position LOS occlusion checks to keep `cpu_ai_ms` fast on PSP-3000.
    pub cover_recheck_cd: u8,
    /// Per-bot minimum cooldown between A* navmesh repaths (prevents every-tick thrashing on PSP-3000).
    pub repath_cd: u8,
    /// Recent attacker index (`-1` = none) & persistence ticks so bots immediately return fire at elevated snipers!
    pub revenge_idx: i16,
    pub revenge_ticks: u16,
    /// Flood Carrier proximity swell countdown before toxic spore detonation (`> 0`: swelling).
    pub carrier_swell_ticks: u8,
    /// True once a Flood Carrier has already detonated (prevents double-detonation & double parasite spawns).
    pub carrier_detonated: bool,
    /// Flood Combat / Infection Form active parabolic leap timer (`> 0`: preserves airborne leap momentum).
    pub flood_leap_ticks: u8,
    /// Authentic Halo CE `units.c:5603` Flood Combat feign-death lie-down timer (`> 0`: downed, about to resurrect!).
    pub flood_feign_ticks: u8,
    /// Flood Combat rising-from-prone resurrection timer (`> 0`: playing `ANIM_CLIP_RESURRECT = 63`).
    pub flood_resurrect_ticks: u8,
    /// True once a Flood Combat Form has already resurrected once (prevents infinite revives).
    pub flood_resurrected: bool,
    /// True when the lethal hit came from Shotgun, Headshot, Sniper, Melee, or Explosive (kills permanently!).
    pub flood_perma_kill: bool,
    /// Authentic Halo CE weapon-arm dismemberment: once disarmed, drops its weapon and switches to pure melee rush!
    pub flood_disarmed: bool,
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
        progress_pos: [0.0; 3],
        progress_ticks: 0,
        magic_sight_player_ticks: 0,
        magic_sight_enc: -1,
        magic_sight_enc_ticks: 0,
        evade_cd: 0,
        flee_ticks: 0,
        blind_panic: false,
        perceived_danger: 0.0,
        lost_sight_ticks: 0,
        special_fire_cd: 0,
        charge_windup_ticks: 0,
        lunge_ticks: 0,
        lunge_recover_ticks: 0,
        lunge_yaw: 0.0,
        surprise_ticks: 0,
        cover_recheck_cd: 0,
        repath_cd: 0,
        revenge_idx: -1,
        revenge_ticks: 0,
        carrier_swell_ticks: 0,
        carrier_detonated: false,
        flood_leap_ticks: 0,
        flood_feign_ticks: 0,
        flood_resurrect_ticks: 0,
        flood_resurrected: false,
        flood_perma_kill: false,
        flood_disarmed: false,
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

/// Step 4.4: Find nearest connected walkable surface node to `pos` (returns `-1` if `nav_nodes` is empty).
/// Skips `neighbor_count == 0` isolated wall-trim/pillar-cap polygons unless no connected node exists.
pub fn find_nearest_nav_node(pos: [f32; 3], nav_nodes: &[PackNavNode]) -> i16 {
    if nav_nodes.is_empty() {
        return -1;
    }
    let mut best_idx: i16 = -1;
    let mut best_d2 = f32::MAX;
    let mut fallback_idx: i16 = -1;
    let mut fallback_d2 = f32::MAX;
    for (i, n) in nav_nodes.iter().enumerate() {
        let dx = n.centroid[0] - pos[0];
        let dy = n.centroid[1] - pos[1];
        let dz = (n.centroid[2] - pos[2]) * 3.0; // strongly prefer same floor level
        let d2 = dx * dx + dy * dy + dz * dz;
        if n.neighbor_count > 0 {
            if d2 < best_d2 {
                best_d2 = d2;
                best_idx = i as i16;
            }
        } else if d2 < fallback_d2 {
            fallback_d2 = d2;
            fallback_idx = i as i16;
        }
    }
    if best_idx >= 0 { best_idx } else { fallback_idx }
}

/// Wall-aware nearest nav node lookup: collects the 6 closest connected walkable nodes
/// (`neighbor_count > 0`, never snapping onto isolated decorative wall-trim polygons!) and returns
/// the closest one NOT separated from `pos` by a solid BSP wall.
fn find_nearest_nav_node_col(pos: [f32; 3], nav_nodes: &[PackNavNode], bsp_col: CollisionWorld<'_>) -> i16 {
    if nav_nodes.is_empty() {
        return -1;
    }
    if bsp_col.tris.is_empty() {
        return find_nearest_nav_node(pos, nav_nodes);
    }
    let mut top: [(i16, f32); 6] = [(-1, f32::MAX); 6];
    for (i, n) in nav_nodes.iter().enumerate() {
        if n.neighbor_count == 0 {
            continue;
        }
        let dx = n.centroid[0] - pos[0];
        let dy = n.centroid[1] - pos[1];
        let dz = (n.centroid[2] - pos[2]) * 3.5;
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 < top[5].1 {
            for slot in 0..6 {
                if d2 < top[slot].1 {
                    let mut k = 5;
                    while k > slot {
                        top[k] = top[k - 1];
                        k -= 1;
                    }
                    top[slot] = (i as i16, d2);
                    break;
                }
            }
        }
    }
    for &(cand, _) in &top {
        if cand < 0 {
            break;
        }
        let nc = nav_nodes[cand as usize].centroid;
        if (nc[2] - pos[2]).abs() < 1.25
            && crate::collision::check_wall_segment(pos, nc, bsp_col).is_none()
        {
            return cand;
        }
    }
    if top[0].0 >= 0 { top[0].0 } else { find_nearest_nav_node(pos, nav_nodes) }
}

/// Tier 1: Zero-alloc stack A* pathfinder over the walkable sector graph
/// with dynamic locked-door avoidance, multi-tier ramp traversal, and teleporter routing.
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
    compute_nav_waypoint_full(from_pos, goal_pos, nav_nodes, machines, &[], cached_node, CollisionWorld::EMPTY)
}

pub fn compute_nav_waypoint_with_doors_col(
    from_pos: [f32; 3],
    goal_pos: [f32; 3],
    nav_nodes: &[PackNavNode],
    machines: &[crate::props::SimMachine],
    cached_node: &mut i16,
    col: CollisionWorld<'_>,
) -> [f32; 3] {
    compute_nav_waypoint_full(from_pos, goal_pos, nav_nodes, machines, &[], cached_node, col)
}

pub const MAX_NAV_OVERLAY_NODES: usize = 2048;
const MAX_SEAM_SCAN_NODES: usize = 1024;
/// Max precomputed portal detour points (concave node pairs whose centroid line crosses a void/wall).
const MAX_NAV_VIA: usize = 64;
const FLANK_OFFSET: f32 = 0.26;
const FLANK_STEP: f32 = 0.5;
const FLANK_RAISE: f32 = 0.45;
const NAV_EDGE_BRIDGE_BIT: u16 = 0x8000;

/// Physically verifies a seam/drop bridge edge by walking a biped capsule from `from` to `to` through the real
/// BSP (`sweep_and_resolve_biped_world`, same gravity + walk speed as the AI). Rejects edges whose centroids are
/// close but separated by an unclimbable lip (e.g. the side of a ramp that only meets the deck 3 wu further on).
fn bridge_edge_walkable(from: [f32; 3], to: [f32; 3], bsp_col: CollisionWorld<'_>) -> bool {
    let mut pos = [from[0], from[1], from[2] + 0.05];
    let mut vel = [0.0f32; 3];
    let mut on_ground = false;
    // Walk time at 1.8 wu/s plus settle/fall headroom: failed candidates stop early instead of burning 180 sweeps.
    let dxy = sqrtf_approx((to[0] - from[0]) * (to[0] - from[0]) + (to[1] - from[1]) * (to[1] - from[1]));
    let max_ticks = ((dxy / (1.8 * crate::DT)) as usize) + 36;
    for _ in 0..max_ticks {
        let dx = to[0] - pos[0];
        let dy = to[1] - pos[1];
        let d = sqrtf_approx(dx * dx + dy * dy);
        if d < 0.30 && (pos[2] - to[2]).abs() < 0.45 {
            return true;
        }
        let inv = 1.0 / d.max(1e-4);
        vel[0] = dx * inv * 1.8;
        vel[1] = dy * inv * 1.8;
        if !on_ground {
            vel[2] += crate::GRAVITY * crate::DT;
        }
        let next = [pos[0] + vel[0] * crate::DT, pos[1] + vel[1] * crate::DT, pos[2] + vel[2] * crate::DT];
        // Exactly the integrator moving AI bipeds in `World::tick_controls_world`: 1-pass BSP sweep.
        let (res, _) = crate::collision::sweep_and_resolve_biped_world(
            pos,
            next,
            vel,
            crate::PLAYER_RADIUS,
            crate::PLAYER_HEIGHT_STAND,
            1,
            bsp_col,
        );
        pos = res.pos;
        vel = res.vel;
        on_ground = res.on_ground;
        if pos[2] < from[2].min(to[2]) - 3.0 {
            return false;
        }
    }
    false
}

#[inline]
fn bsp_col_tris_empty(col: CollisionWorld<'_>) -> bool {
    col.tris.is_empty()
}

/// True when a biped can walk the straight line `a -> b` on continuous floor (no wall, no void/step bigger than
/// ~0.6 wu under any 0.3 wu sample). Used to find node pairs whose centroid-to-centroid line is not walkable.
fn segment_floor_continuous(a: [f32; 3], b: [f32; 3], bsp_col: CollisionWorld<'_>) -> bool {
    if crate::collision::check_wall_segment([a[0], a[1], a[2] + 0.30], [b[0], b[1], b[2] + 0.30], bsp_col).is_some() {
        return false;
    }
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len = sqrtf_approx(dx * dx + dy * dy);
    let samples = (len / 0.30) as usize;
    for i in 1..=samples {
        let f = (i as f32 * 0.30 / len.max(1e-3)).min(1.0);
        let z = a[2] + (b[2] - a[2]) * f;
        let hit = crate::collision::raycast_world([a[0] + dx * f, a[1] + dy * f, z + 0.50], [0.0, 0.0, -1.0], 1.20, bsp_col);
        match hit {
            Some(h) if h.normal[2] >= 0.45 && (h.point[2] - z).abs() <= 0.60 => {}
            _ => return false,
        }
    }
    true
}

/// Finds the shortest bend point `P` such that `a -> P -> b` is continuous floor (the shared portal of two
/// concave nav polygons, e.g. a narrow ramp mouth beside a wide landing).
fn find_portal_detour(a: [f32; 3], b: [f32; 3], bsp_col: CollisionWorld<'_>) -> Option<[f32; 3]> {
    let (min_x, max_x) = (a[0].min(b[0]) - 1.6, a[0].max(b[0]) + 1.6);
    let (min_y, max_y) = (a[1].min(b[1]) - 1.6, a[1].max(b[1]) + 1.6);
    let (zlo, zhi) = (a[2].min(b[2]) - 0.35, a[2].max(b[2]) + 0.35);
    let mut best: Option<(f32, [f32; 3])> = None;
    let mut y = min_y;
    while y <= max_y {
        let mut x = min_x;
        while x <= max_x {
            let zr = (a[2] + b[2]) * 0.5;
            if let Some(h) = crate::collision::raycast_world([x, y, zhi + 0.50], [0.0, 0.0, -1.0], zhi - zlo + 1.00, bsp_col) {
                if h.normal[2] >= 0.45 && h.point[2] >= zlo && h.point[2] <= zhi {
                    let p = [x, y, h.point[2]];
                    let l1 = sqrtf_approx((p[0] - a[0]) * (p[0] - a[0]) + (p[1] - a[1]) * (p[1] - a[1]));
                    let l2 = sqrtf_approx((p[0] - b[0]) * (p[0] - b[0]) + (p[1] - b[1]) * (p[1] - b[1]));
                    let score = l1 + l2 + (p[2] - zr).abs() * 0.5;
                    if best.map_or(true, |(bs, _)| score < bs)
                        && segment_floor_continuous(a, p, bsp_col)
                        && segment_floor_continuous(p, b, bsp_col)
                    {
                        best = Some((score, p));
                    }
                }
            }
            x += 0.40;
        }
        y += 0.40;
    }
    best.map(|(_, p)| p)
}

/// Zero-alloc precomputed reverse-edge, seam/drop-bridge, and teleporter-portal overlay
/// for compact MP navmeshes (`<= 2048` nodes; indoor seam/drop bridging `<= 1024` nodes).
///
/// Built ONCE per map load (like `PropCollisionGrid`), eliminating the catastrophic
/// O(MAX_ASTAR * N) reverse-edge scans and per-iteration BSP raycasts inside A* on PSP-3000!
pub struct NavEdgeOverlay {
    key_ptr: usize,
    key_len: usize,
    key_tris: usize,
    key_tp_hash: u32,
    extra: [[u16; 4]; MAX_NAV_OVERLAY_NODES],
    counts: [u8; MAX_NAV_OVERLAY_NODES],
    tp_links: [(u16, u16, u8); 4],
    tp_link_cnt: u8,
    /// Portal detour points `(node_a, node_b, via)` for concave node pairs (see `find_portal_detour`).
    via: [(u16, u16, [f32; 3]); MAX_NAV_VIA],
    via_cnt: u8,
    valid: bool,
}

impl NavEdgeOverlay {
    pub const EMPTY: Self = Self {
        key_ptr: 0,
        key_len: 0,
        key_tris: 0,
        key_tp_hash: 0,
        extra: [[u16::MAX; 4]; MAX_NAV_OVERLAY_NODES],
        counts: [0; MAX_NAV_OVERLAY_NODES],
        tp_links: [(u16::MAX, u16::MAX, 0); 4],
        tp_link_cnt: 0,
        via: [(u16::MAX, u16::MAX, [0.0; 3]); MAX_NAV_VIA],
        via_cnt: 0,
        valid: false,
    };

    #[inline]
    fn tp_hash(teleporters: &[crate::Teleporter]) -> u32 {
        let mut h = 0x811c_9dc5u32 ^ (teleporters.len() as u32);
        for tp in teleporters {
            h = h.wrapping_mul(0x0100_0193) ^ (tp.active as u32);
            for v in tp.from_pos.iter().chain(tp.to_pos.iter()) {
                h = h.wrapping_mul(0x0100_0193) ^ v.to_bits();
            }
        }
        h
    }

    #[inline]
    pub fn matches(
        &self,
        nav_nodes: &[PackNavNode],
        col: CollisionWorld<'_>,
        teleporters: &[crate::Teleporter],
    ) -> bool {
        self.valid
            && self.key_ptr == nav_nodes.as_ptr() as usize
            && self.key_len == nav_nodes.len()
            && self.key_tris == col.tris.len()
            && self.key_tp_hash == Self::tp_hash(teleporters)
    }

    /// Precompute reverse edges, same-floor seams, safe 1-story balcony drop-offs, and
    /// teleporter portal node mappings once for the active map.
    pub fn rebuild(
        &mut self,
        nav_nodes: &[PackNavNode],
        col: CollisionWorld<'_>,
        teleporters: &[crate::Teleporter],
    ) {
        self.valid = false;
        self.key_ptr = nav_nodes.as_ptr() as usize;
        self.key_len = nav_nodes.len();
        let bsp_col = col.without_props();
        self.key_tris = bsp_col.tris.len();
        self.key_tp_hash = Self::tp_hash(teleporters);
        self.tp_link_cnt = 0;
        self.via_cnt = 0;

        if nav_nodes.is_empty() || nav_nodes.len() > MAX_NAV_OVERLAY_NODES {
            return;
        }
        let n = nav_nodes.len();
        self.counts[..n].fill(0);
        for slot in &mut self.extra[..n] {
            *slot = [u16::MAX; 4];
        }

        // 1. O(N) single-pass reverse-edge recovery (replaces O(MAX_ASTAR * N) inner scan!)
        for ri in 0..n {
            let rn = &nav_nodes[ri];
            if rn.neighbor_count == 0 {
                continue;
            }
            let rnc = (rn.neighbor_count as usize).min(4);
            let ri_u16 = ri as u16;
            for rk in 0..rnc {
                let target = rn.neighbors[rk] as usize;
                if target >= n || target == ri {
                    continue;
                }
                let tgt = &nav_nodes[target];
                let tnc = (tgt.neighbor_count as usize).min(4);
                if !(tnc >= 4 || tnc <= 1) {
                    continue;
                }
                let mut exists = false;
                for tk in 0..tnc {
                    if tgt.neighbors[tk] == ri_u16 {
                        exists = true;
                        break;
                    }
                }
                if exists {
                    continue;
                }
                let ec = self.counts[target] as usize;
                if ec < 4 && !self.extra[target][..ec].iter().any(|&x| (x & 0x7FFF) == ri_u16) {
                    self.extra[target][ec] = ri_u16;
                    self.counts[target] = (ec + 1) as u8;
                }
            }
        }

        // 2. Runtime seam & balcony drop-off bridging (compact indoor MP maps <= 1024 nodes;
        // open canyons like Blood Gulch 1966 nodes don't have indoor balcony seams and skip this O(N^2) pass!).
        let has_col = !bsp_col.tris.is_empty();
        if n <= MAX_SEAM_SCAN_NODES {
        for cur_n in 0..n {
            let ncnt = (nav_nodes[cur_n].neighbor_count as usize).min(4);
            let ec = self.counts[cur_n] as usize;
            let adj_len = ncnt + ec;
            if adj_len > 2 || ec >= 4 {
                continue;
            }
            let cur_c = nav_nodes[cur_n].centroid;
            // Closest 3 geometrically-clear candidates per kind; the expensive walk simulation then runs only on these
            // (in distance order) after the scan, not on every improving candidate.
            let mut seam_c: [(u16, f32); 3] = [(u16::MAX, f32::MAX); 3];
            let mut drop_c: [(u16, f32); 3] = [(u16::MAX, f32::MAX); 3];
            fn push_cand(c: &mut [(u16, f32); 3], id: u16, d2: f32) {
                if d2 >= c[2].1 {
                    return;
                }
                c[2] = (id, d2);
                if c[2].1 < c[1].1 {
                    c.swap(2, 1);
                }
                if c[1].1 < c[0].1 {
                    c.swap(1, 0);
                }
            }
            for ri in 0..n {
                if ri == cur_n || nav_nodes[ri].neighbor_count == 0 {
                    continue;
                }
                let ri_u16 = ri as u16;
                let mut already = false;
                for k in 0..ncnt {
                    if nav_nodes[cur_n].neighbors[k] == ri_u16 {
                        already = true;
                        break;
                    }
                }
                if !already {
                    for k in 0..ec {
                        if (self.extra[cur_n][k] & 0x7FFF) == ri_u16 {
                            already = true;
                            break;
                        }
                    }
                }
                if already {
                    continue;
                }
                let rc = nav_nodes[ri].centroid;
                let rdx = rc[0] - cur_c[0];
                let rdy = rc[1] - cur_c[1];
                let dxy2 = rdx * rdx + rdy * rdy;
                if dxy2 > 2.75 * 2.75 {
                    continue;
                }
                let dz = rc[2] - cur_c[2];
                if dz.abs() <= 0.45 {
                    if dxy2 < seam_c[2].1 {
                        let clear = !has_col
                            || (crate::collision::check_wall_segment(cur_c, rc, bsp_col).is_none()
                                && crate::collision::raycast_world(
                                    [
                                        (cur_c[0] + rc[0]) * 0.5,
                                        (cur_c[1] + rc[1]) * 0.5,
                                        (cur_c[2] + rc[2]) * 0.5 + 0.55,
                                    ],
                                    [0.0, 0.0, -1.0],
                                    1.25,
                                    bsp_col,
                                )
                                .is_some_and(|h| h.normal[2] >= 0.45));
                        if clear {
                            push_cand(&mut seam_c, ri_u16, dxy2);
                        }
                    }
                } else if dz <= -1.10 && dz >= -2.45 && dxy2 >= 0.85 * 0.85 && dxy2 <= 2.40 * 2.40 {
                    if dxy2 < drop_c[2].1 {
                        let drop_dist = (cur_c[2] - rc[2]).max(0.5) + 0.65;
                        let clear = !has_col
                            || (crate::collision::check_wall_segment(
                                cur_c,
                                [rc[0], rc[1], cur_c[2]],
                                bsp_col,
                            )
                            .is_none()
                                && crate::collision::raycast_world(
                                    [rc[0], rc[1], cur_c[2] + 0.45],
                                    [0.0, 0.0, -1.0],
                                    drop_dist,
                                    bsp_col,
                                )
                                .is_some_and(|h| h.normal[2] >= 0.45 && h.point[2] <= rc[2] + 0.35));
                        if clear {
                            push_cand(&mut drop_c, ri_u16, dxy2);
                        }
                    }
                }
            }
            let pick = |cands: &[(u16, f32); 3]| -> Option<(u16, f32)> {
                for &(id, d2) in cands {
                    if id == u16::MAX {
                        break;
                    }
                    if !has_col || bridge_edge_walkable(cur_c, nav_nodes[id as usize].centroid, bsp_col) {
                        return Some((id, d2));
                    }
                }
                None
            };
            let best_seam = pick(&seam_c);
            let best_drop = pick(&drop_c);
            let mut cur_ec = ec;
            if let Some((si, _)) = best_seam {
                if cur_ec < 4 {
                    self.extra[cur_n][cur_ec] = si | NAV_EDGE_BRIDGE_BIT;
                    cur_ec += 1;
                }
            }
            if let Some((di, _)) = best_drop {
                if cur_ec < 4 {
                    self.extra[cur_n][cur_ec] = di | NAV_EDGE_BRIDGE_BIT;
                    cur_ec += 1;
                }
            }
            self.counts[cur_n] = cur_ec as u8;
        }
        }

        // 2b. Portal detours: a regular graph edge whose centroid-to-centroid line leaves the floor (narrow ramp mouth
        // next to a wide landing) would walk bots off the lip. Precompute the bend point once per map (compact maps only).
        if n <= MAX_SEAM_SCAN_NODES && has_col {
            'via_scan: for a in 0..n {
                let na = &nav_nodes[a];
                let nc = (na.neighbor_count as usize).min(4);
                for k in 0..nc {
                    let b = na.neighbors[k] as usize;
                    if b >= n || b == a || nav_nodes[b].neighbor_count == 0 {
                        continue;
                    }
                    let nb = &nav_nodes[b];
                    let reciprocal = nb.neighbors[..(nb.neighbor_count as usize).min(4)].iter().any(|&x| x as usize == a);
                    if reciprocal && b < a {
                        continue;
                    }
                    let (ca, cb) = (na.centroid, nb.centroid);
                    let dxy2 = (ca[0] - cb[0]) * (ca[0] - cb[0]) + (ca[1] - cb[1]) * (ca[1] - cb[1]);
                    if dxy2 < 0.9 * 0.9 || dxy2 > 6.0 * 6.0 || (ca[2] - cb[2]).abs() > 1.65 {
                        continue;
                    }
                    if segment_floor_continuous(ca, cb, bsp_col) {
                        continue;
                    }
                    if let Some(p) = find_portal_detour(ca, cb, bsp_col) {
                        if (self.via_cnt as usize) < MAX_NAV_VIA {
                            self.via[self.via_cnt as usize] = (a as u16, b as u16, p);
                            self.via_cnt += 1;
                        } else {
                            break 'via_scan;
                        }
                    }
                }
            }
        }

        // 3. Cache teleporter `(from_node, to_node, tp_idx)` mappings once per map!
        let mut cnt = 0usize;
        for (ti, tp) in teleporters.iter().enumerate() {
            if !tp.active || cnt >= 4 {
                continue;
            }
            let fn_i = find_nearest_nav_node(tp.from_pos, nav_nodes);
            let tn_i = find_nearest_nav_node(tp.to_pos, nav_nodes);
            if fn_i >= 0 && tn_i >= 0 && fn_i != tn_i {
                self.tp_links[cnt] = (fn_i as u16, tn_i as u16, ti as u8);
                cnt += 1;
            }
        }
        self.tp_link_cnt = cnt as u8;
        self.valid = true;
    }
}

pub fn compute_nav_waypoint_full(
    from_pos: [f32; 3],
    goal_pos: [f32; 3],
    nav_nodes: &[PackNavNode],
    machines: &[crate::props::SimMachine],
    teleporters: &[crate::Teleporter],
    cached_node: &mut i16,
    col: CollisionWorld<'_>,
) -> [f32; 3] {
    compute_nav_waypoint_ex(from_pos, goal_pos, nav_nodes, machines, teleporters, cached_node, col, true)
}

/// [`compute_nav_waypoint_full`] with optional string-pulling. `allow_pull == false` is used by the stuck-recovery
/// repath: when a bot is snagged on a curb/stair edge its shortcut across the corner of the spine is the likely cause,
/// so it steers to the plain next spine node (guaranteed 0.3+ wu wall clearance) instead.
#[allow(clippy::too_many_arguments)]
pub fn compute_nav_waypoint_ex(
    from_pos: [f32; 3],
    goal_pos: [f32; 3],
    nav_nodes: &[PackNavNode],
    machines: &[crate::props::SimMachine],
    teleporters: &[crate::Teleporter],
    cached_node: &mut i16,
    col: CollisionWorld<'_>,
    allow_pull: bool,
) -> [f32; 3] {
    if nav_nodes.is_empty() {
        return goal_pos;
    }
    let bsp_col = col.without_props();
    let direct_d2 = dist_sq_3(from_pos, goal_pos);
    // Only take the direct straight-line shortcut if on the SAME floor (`|dz| < 0.55`) AND no solid BSP wall separates them!
    // (Prevents Battle Creek/Chill Out/Damnation bots directly above/below a ceiling slab from walking in circles over the target!)
    if direct_d2 < 2.25
        && (from_pos[2] - goal_pos[2]).abs() < 0.55
        && crate::collision::check_wall_segment(from_pos, goal_pos, bsp_col).is_none()
    {
        return goal_pos;
    }

    let start = if *cached_node >= 0 && (*cached_node as usize) < nav_nodes.len() && nav_nodes[*cached_node as usize].neighbor_count > 0 {
        let ci = *cached_node as usize;
        let c = nav_nodes[ci].centroid;
        let mut best_i = ci;
        let mut best_d2 = dist_sq_3(c, from_pos);
        // Fast 2-hop local neighbor walk: handles wide outdoor nav polygons (b30 beach edges p50=2.35 wu,
        // p95=6.76 wu) in O(8) instead of falling back to a 4,096-node linear scan every tick!
        for _hop in 0..2 {
            let cur = best_i;
            let ncnt = (nav_nodes[cur].neighbor_count as usize).min(4);
            let mut improved = false;
            for k in 0..ncnt {
                let nb = nav_nodes[cur].neighbors[k] as usize;
                if nb < nav_nodes.len() && nav_nodes[nb].neighbor_count > 0 {
                    let nc = nav_nodes[nb].centroid;
                    if (nc[2] - from_pos[2]).abs() < 1.25
                        && (nc[2] <= from_pos[2] + 0.12
                            || from_pos[2] >= nav_nodes[best_i].centroid[2] - 0.12)
                    {
                        let nd2 = dist_sq_3(nc, from_pos);
                        // Hysteresis stops ping-pong when standing on the perpendicular
                        // bisector of two adjacent nav nodes (e.g. Damnation balcony/ramps).
                        if nd2 + 0.36 < best_d2 {
                            best_d2 = nd2;
                            best_i = nb;
                            improved = true;
                        }
                    }
                }
            }
            if !improved {
                break;
            }
        }
        let cached_clear = best_d2 < 49.0
            && (nav_nodes[best_i].centroid[2] - from_pos[2]).abs() < 1.25
            && (bsp_col.tris.is_empty()
                || crate::collision::check_wall_segment(from_pos, nav_nodes[best_i].centroid, bsp_col).is_none());
        if cached_clear {
            *cached_node = best_i as i16;
            best_i
        } else {
            let n = find_nearest_nav_node_col(from_pos, nav_nodes, bsp_col);
            *cached_node = n;
            if n < 0 { return goal_pos; }
            n as usize
        }
    } else {
        let n = find_nearest_nav_node_col(from_pos, nav_nodes, bsp_col);
        *cached_node = n;
        if n < 0 { return goal_pos; }
        n as usize
    };

    // Map active MP teleporters onto nearest connected navmesh `(from_node, to_node, tp_idx)` portals.
    // Uses the precomputed `NavEdgeOverlay` when available (O(1) zero-scan!).
    let overlay = col
        .nav_overlay
        .filter(|ov| ov.matches(nav_nodes, bsp_col, teleporters));
    let mut tp_links: [(u16, u16, u8); 4] = [(u16::MAX, u16::MAX, 0); 4];
    let mut tp_link_cnt = 0usize;
    if let Some(ov) = overlay {
        tp_link_cnt = ov.tp_link_cnt as usize;
        tp_links[..tp_link_cnt].copy_from_slice(&ov.tp_links[..tp_link_cnt]);
    } else {
        for (ti, tp) in teleporters.iter().enumerate() {
            if !tp.active || tp_link_cnt >= 4 {
                continue;
            }
            let fn_i = find_nearest_nav_node(tp.from_pos, nav_nodes);
            let tn_i = find_nearest_nav_node(tp.to_pos, nav_nodes);
            if fn_i >= 0 && tn_i >= 0 && fn_i != tn_i {
                tp_links[tp_link_cnt] = (fn_i as u16, tn_i as u16, ti as u8);
                tp_link_cnt += 1;
            }
        }
    }

    #[inline]
    fn nav_h(a: [f32; 3], b: [f32; 3]) -> f32 {
        let dx = a[0] - b[0];
        let dy = a[1] - b[1];
        let dz = (a[2] - b[2]) * 2.6;
        sqrtf_approx(dx * dx + dy * dy + dz * dz)
    }

    const MAX_ASTAR: usize = 384;
    let has_bsp_tris = !bsp_col.tris.is_empty();
    let has_locked_doors = machines.iter().any(|m| m.is_blocking() && m.is_locked());
    let mut node_id = [u16::MAX; MAX_ASTAR];
    let mut g_cost = [f32::MAX; MAX_ASTAR];
    let mut f_cost = [f32::MAX; MAX_ASTAR];
    let mut parent = [0u16; MAX_ASTAR];
    let mut closed = [false; MAX_ASTAR];
    let mut count = 1usize;

    let h0 = nav_h(nav_nodes[start].centroid, goal_pos);
    node_id[0] = start as u16;
    g_cost[0] = 0.0;
    f_cost[0] = h0;
    parent[0] = 0;

    let mut best_slot = 0usize;
    let mut best_h = h0;
    let compact_mp = nav_nodes.len() <= MAX_NAV_OVERLAY_NODES;
    let seam_mp = nav_nodes.len() <= MAX_SEAM_SCAN_NODES;
    let has_col = !bsp_col.tris.is_empty();
    let mut open_heap = [0u16; MAX_ASTAR];
    let mut heap_len = 1usize;
    let mut heap_pos = [u16::MAX; MAX_ASTAR];
    let mut node_slot = [u16::MAX; MAX_NAV_OVERLAY_NODES];
    open_heap[0] = 0;
    heap_pos[0] = 0;
    if compact_mp {
        node_slot[start] = 0;
    }

    #[inline]
    fn heap_swap(
        open_heap: &mut [u16; MAX_ASTAR],
        heap_pos: &mut [u16; MAX_ASTAR],
        a: usize,
        b: usize,
    ) {
        let sa = open_heap[a];
        let sb = open_heap[b];
        open_heap[a] = sb;
        open_heap[b] = sa;
        heap_pos[sb as usize] = a as u16;
        heap_pos[sa as usize] = b as u16;
    }

    #[inline]
    fn heap_sift_up(
        open_heap: &mut [u16; MAX_ASTAR],
        heap_pos: &mut [u16; MAX_ASTAR],
        f_cost: &[f32; MAX_ASTAR],
        mut idx: usize,
    ) {
        while idx > 0 {
            let p = (idx - 1) >> 1;
            if f_cost[open_heap[idx] as usize] < f_cost[open_heap[p] as usize] {
                heap_swap(open_heap, heap_pos, idx, p);
                idx = p;
            } else {
                break;
            }
        }
    }

    #[inline]
    fn heap_sift_down(
        open_heap: &mut [u16; MAX_ASTAR],
        heap_pos: &mut [u16; MAX_ASTAR],
        f_cost: &[f32; MAX_ASTAR],
        heap_len: usize,
        mut idx: usize,
    ) {
        loop {
            let l = (idx << 1) + 1;
            let r = l + 1;
            let mut smallest = idx;
            if l < heap_len && f_cost[open_heap[l] as usize] < f_cost[open_heap[smallest] as usize] {
                smallest = l;
            }
            if r < heap_len && f_cost[open_heap[r] as usize] < f_cost[open_heap[smallest] as usize] {
                smallest = r;
            }
            if smallest != idx {
                heap_swap(open_heap, heap_pos, idx, smallest);
                idx = smallest;
            } else {
                break;
            }
        }
    }

    for _iter in 0..MAX_ASTAR {
        if heap_len == 0 {
            break;
        }
        let cur_slot = open_heap[0] as usize;
        heap_len -= 1;
        heap_pos[cur_slot] = u16::MAX;
        if heap_len > 0 {
            let last = open_heap[heap_len];
            open_heap[0] = last;
            heap_pos[last as usize] = 0;
            heap_sift_down(&mut open_heap, &mut heap_pos, &f_cost, heap_len, 0);
        }
        closed[cur_slot] = true;
        let cur_n = node_id[cur_slot] as usize;
        let cur_c = nav_nodes[cur_n].centroid;
        let cur_h = nav_h(cur_c, goal_pos);
        if cur_h < best_h {
            best_h = cur_h;
            best_slot = cur_slot;
        }
        if cur_h < 1.65 && (cur_c[2] - goal_pos[2]).abs() < 0.95 {
            best_slot = cur_slot;
            break;
        }

        // Collect outgoing neighbors as `(node_idx, edge_kind)`:
        // kind 0 = normal graph edge, kind 1 = teleporter portal, kind 2 = seam/drop bridge.
        let mut adj: [(u16, u8); 10] = [(u16::MAX, 0); 10];
        let mut adj_len = 0usize;
        let ncnt = (nav_nodes[cur_n].neighbor_count as usize).min(4);
        for k in 0..ncnt {
            let nb = nav_nodes[cur_n].neighbors[k];
            if nb != u16::MAX && (nb as usize) < nav_nodes.len() {
                adj[adj_len] = (nb, 0);
                adj_len += 1;
            }
        }
        if let Some(ov) = overlay {
            // Fast O(1) lookup from precomputed reverse-edge + seam/drop overlay!
            let ec = (ov.counts[cur_n] as usize).min(4);
            for k in 0..ec {
                if adj_len >= 8 {
                    break;
                }
                let raw = ov.extra[cur_n][k];
                let kind = if (raw & NAV_EDGE_BRIDGE_BIT) != 0 { 2 } else { 0 };
                let nb = raw & 0x7FFF;
                if (nb as usize) < nav_nodes.len() {
                    adj[adj_len] = (nb, kind);
                    adj_len += 1;
                }
            }
        } else {
            // Fallback (unit tests without `NavEdgeOverlay`): recover reverse edges & seams inline.
            if compact_mp && (ncnt >= 4 || ncnt <= 1) {
                let cur_u16 = cur_n as u16;
                for (ri, rn) in nav_nodes.iter().enumerate() {
                    if adj_len >= 8 {
                        break;
                    }
                    if ri == cur_n || rn.neighbor_count == 0 {
                        continue;
                    }
                    let rnc = (rn.neighbor_count as usize).min(4);
                    let mut points_here = false;
                    for rk in 0..rnc {
                        if rn.neighbors[rk] == cur_u16 {
                            points_here = true;
                            break;
                        }
                    }
                    if points_here {
                        let ri_u16 = ri as u16;
                        if !adj[..adj_len].iter().any(|&(id, _)| id == ri_u16) {
                            adj[adj_len] = (ri_u16, 0);
                            adj_len += 1;
                        }
                    }
                }
            }
            if seam_mp && adj_len <= 2 && adj_len < 8 {
                let mut best_seam: Option<(u16, f32)> = None;
                let mut best_drop: Option<(u16, f32)> = None;
                for (ri, rn) in nav_nodes.iter().enumerate() {
                    if ri == cur_n || rn.neighbor_count == 0 {
                        continue;
                    }
                    let ri_u16 = ri as u16;
                    if adj[..adj_len].iter().any(|&(id, _)| id == ri_u16) {
                        continue;
                    }
                    let rdx = rn.centroid[0] - cur_c[0];
                    let rdy = rn.centroid[1] - cur_c[1];
                    let dxy2 = rdx * rdx + rdy * rdy;
                    if dxy2 > 2.75 * 2.75 {
                        continue;
                    }
                    let dz = rn.centroid[2] - cur_c[2];
                    if dz.abs() <= 0.45 {
                        if best_seam.map_or(true, |(_, bd2)| dxy2 < bd2) {
                            let clear = !has_col
                                || (crate::collision::check_wall_segment(cur_c, rn.centroid, bsp_col).is_none()
                                    && crate::collision::raycast_world(
                                        [
                                            (cur_c[0] + rn.centroid[0]) * 0.5,
                                            (cur_c[1] + rn.centroid[1]) * 0.5,
                                            (cur_c[2] + rn.centroid[2]) * 0.5 + 0.55,
                                        ],
                                        [0.0, 0.0, -1.0],
                                        1.25,
                                        bsp_col,
                                    )
                                    .is_some_and(|h| h.normal[2] >= 0.45));
                            if clear {
                                best_seam = Some((ri_u16, dxy2));
                            }
                        }
                    } else if dz <= -1.10 && dz >= -2.45 && dxy2 >= 0.85 * 0.85 && dxy2 <= 2.40 * 2.40 {
                        if best_drop.map_or(true, |(_, bd2)| dxy2 < bd2) {
                            let drop_dist = (cur_c[2] - rn.centroid[2]).max(0.5) + 0.65;
                            let clear = !has_col
                                || (crate::collision::check_wall_segment(
                                    cur_c,
                                    [rn.centroid[0], rn.centroid[1], cur_c[2]],
                                    bsp_col,
                                )
                                .is_none()
                                    && crate::collision::raycast_world(
                                        [rn.centroid[0], rn.centroid[1], cur_c[2] + 0.45],
                                        [0.0, 0.0, -1.0],
                                        drop_dist,
                                        bsp_col,
                                    )
                                    .is_some_and(|h| h.normal[2] >= 0.45 && h.point[2] <= rn.centroid[2] + 0.35));
                            if clear {
                                best_drop = Some((ri_u16, dxy2));
                            }
                        }
                    }
                }
                if let Some((si, _)) = best_seam {
                    if adj_len < 8 {
                        adj[adj_len] = (si, 2);
                        adj_len += 1;
                    }
                }
                if let Some((di, _)) = best_drop {
                    if adj_len < 8 {
                        adj[adj_len] = (di, 2);
                        adj_len += 1;
                    }
                }
            }
        }
        // Teleporter portal edges: if `cur_n` is at/adjacent to an active teleporter pad, allow warping to `to_node`!
        for &(fn_u16, tn_u16, ti) in &tp_links[..tp_link_cnt] {
            if adj_len >= adj.len() {
                break;
            }
            let tp_from = teleporters[ti as usize].from_pos;
            // Nodes merely *near* a pad only get the portal edge when nothing solid sits between them and the pad
            // (Chill Out's pads live in 0.6 wu alcoves; a node on the far side of the alcove wall must walk around).
            let at_pad = cur_n as u16 == fn_u16
                || ((cur_c[2] - tp_from[2]).abs() <= 0.75
                    && dist_sq_3(cur_c, tp_from) <= 1.85 * 1.85
                    && (!has_bsp_tris
                        || crate::collision::check_wall_segment(
                            [cur_c[0], cur_c[1], cur_c[2] + 0.35],
                            [tp_from[0], tp_from[1], tp_from[2] + 0.35],
                            bsp_col,
                        )
                        .is_none()));
            if at_pad && !adj[..adj_len].iter().any(|&(id, _)| id == tn_u16) {
                adj[adj_len] = (tn_u16, 1);
                adj_len += 1;
            }
        }

        for k in 0..adj_len {
            let (nb, edge_kind) = adj[k];
            let nb_c = nav_nodes[nb as usize].centroid;
            let mut step_cost = if edge_kind == 1 {
                1.8f32 // Teleporter instant warp
            } else {
                let step_dz = nb_c[2] - cur_c[2];
                let step_dxy = sqrtf_approx(
                    (nb_c[0] - cur_c[0]) * (nb_c[0] - cur_c[0])
                        + (nb_c[1] - cur_c[1]) * (nb_c[1] - cur_c[1]),
                );
                // Authentic Halo CE walkable slope filter:
                // Allows long sloped ramp polygons (Damnation dz=+1.05..+1.25 slope 0.41..0.66,
                // Hang 'Em High Blue ramps dz=+0.94..+1.46 slope 0.35..0.47, Chill Out NE ramp dz=+0.79)
                // and safe 1-story balcony drop-offs (down to -2.45 wu) while blocking steep vertical walls!
                if step_dz > 1.65
                    || (step_dz > 0.45 && step_dz > step_dxy * 0.72)
                    || step_dz < -2.45
                    || (step_dz < -1.0 && step_dxy < 0.70)
                {
                    continue;
                }
                let mut sc = sqrtf_approx(dist_sq_3(cur_c, nb_c)).max(0.2);
                if step_dz > 0.45 && step_dz > step_dxy * 0.68 {
                    sc += 2.5;
                } else if edge_kind == 2 && step_dz < -1.0 {
                    sc += 2.2; // Slight preference for ramps over balcony jumps when close in distance
                } else if edge_kind == 2 && step_dz > 0.25 {
                    // A raised seam bridge is a curb/ramp-side lip whose real step height varies along the edge
                    // (Hang 'Em High east ramp: 0.3 wu at the node centroid but 0.5 wu where bots actually walk).
                    // Prefer the regular flush graph connection whenever one exists within a few wu.
                    sc += 3.5;
                }
                sc
            };
            if has_locked_doors {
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
            }
            let cand_g = g_cost[cur_slot] + step_cost;
            let existing = if compact_mp {
                let sl = node_slot[nb as usize];
                if sl != u16::MAX { sl as usize } else { usize::MAX }
            } else {
                let mut ex = usize::MAX;
                for s in 0..count {
                    if node_id[s] == nb {
                        ex = s;
                        break;
                    }
                }
                ex
            };
            if existing != usize::MAX {
                if !closed[existing] && cand_g < g_cost[existing] {
                    g_cost[existing] = cand_g;
                    f_cost[existing] = cand_g + nav_h(nb_c, goal_pos);
                    parent[existing] = cur_slot as u16;
                    let hp = heap_pos[existing];
                    if hp != u16::MAX {
                        heap_sift_up(&mut open_heap, &mut heap_pos, &f_cost, hp as usize);
                    }
                }
            } else if count < MAX_ASTAR {
                let s = count;
                count += 1;
                node_id[s] = nb;
                g_cost[s] = cand_g;
                f_cost[s] = cand_g + nav_h(nb_c, goal_pos);
                parent[s] = cur_slot as u16;
                if compact_mp {
                    node_slot[nb as usize] = s as u16;
                }
                let hi = heap_len;
                heap_len += 1;
                open_heap[hi] = s as u16;
                heap_pos[s] = hi as u16;
                heap_sift_up(&mut open_heap, &mut heap_pos, &f_cost, hi);
            }
        }
    }

    if best_slot == 0 {
        return goal_pos;
    }

    // Reconstruct forward node sequence `path[0] = start .. path[plen - 1] = best_slot`.
    let mut rev_path = [0u16; MAX_ASTAR];
    let mut plen = 0usize;
    let mut cur_s = best_slot;
    while plen < MAX_ASTAR {
        rev_path[plen] = node_id[cur_s];
        plen += 1;
        if cur_s == 0 {
            break;
        }
        cur_s = parent[cur_s] as usize;
    }
    if plen < 2 {
        return goal_pos;
    }
    // Reverse in-place so `path[0]` is `start` and `path[1]` is immediate next hop.
    for i in 0..(plen / 2) {
        rev_path.swap(i, plen - 1 - i);
    }

    // If the immediate next hop crosses a teleporter portal, steer straight onto the teleporter pad!
    for &(fn_u16, tn_u16, ti) in &tp_links[..tp_link_cnt] {
        let tp_from = teleporters[ti as usize].from_pos;
        let p0_c = nav_nodes[rev_path[0] as usize].centroid;
        let p0_at_pad = rev_path[0] == fn_u16
            || ((p0_c[2] - tp_from[2]).abs() <= 0.75
                && dist_sq_3(p0_c, tp_from) <= 1.85 * 1.85
                && (!has_bsp_tris
                    || (crate::collision::check_wall_segment(
                        [p0_c[0], p0_c[1], p0_c[2] + 0.35],
                        [tp_from[0], tp_from[1], tp_from[2] + 0.35],
                        bsp_col,
                    )
                    .is_none()
                        && crate::collision::check_wall_segment(
                            [from_pos[0], from_pos[1], from_pos[2] + 0.35],
                            [tp_from[0], tp_from[1], tp_from[2] + 0.35],
                            bsp_col,
                        )
                        .is_none())));
        if p0_at_pad && rev_path[1] == tn_u16 {
            return tp_from;
        }
    }

    // Concave node pair (narrow ramp mouth beside a wide landing): the centroid line leaves the floor, so route via the
    // precomputed portal bend point first, then continue to the next node once the bot is through the portal.
    if let Some(ov) = overlay {
        let (a, b) = (rev_path[0], rev_path[1]);
        for &(va, vb, vp) in &ov.via[..ov.via_cnt as usize] {
            if (va == a && vb == b) || (va == b && vb == a) {
                let dvx = vp[0] - from_pos[0];
                let dvy = vp[1] - from_pos[1];
                if dvx * dvx + dvy * dvy > 0.65 * 0.65 || (vp[2] - from_pos[2]).abs() > 0.9 {
                    return vp;
                }
                *cached_node = b as i16;
                return nav_nodes[b as usize].centroid;
            }
        }
    }

    // Wall- and floor-safe string-pulling lookahead:
    // prevents infinite 2-tick ping-pong when `from_pos` drifts closer to a 1-neighbor side-sliver
    // polygon (e.g. Chill Out nodes 192 <-> 2 -> 56, 57 <-> 6 -> 33) where `path[1]` is behind us,
    // while NEVER cutting across an ascending ramp's side wall or skipping a teleporter pad!
    let mut chosen_k = 1usize;
    let max_look = if allow_pull { (plen - 1).min(3) } else { 1 };
    if max_look >= 2 {
        let bsp_col = col.without_props();
        let has_col = !bsp_col.tris.is_empty();
        for k in (2..=max_look).rev() {
            // Never string-pull across a teleporter jump!
            let mut crosses_tp = false;
            for mi in 0..k {
                let a = nav_nodes[rev_path[mi] as usize].centroid;
                let b = nav_nodes[rev_path[mi + 1] as usize].centroid;
                if dist_sq_3(a, b) > 6.5 * 6.5 {
                    crosses_tp = true;
                    break;
                }
            }
            if crosses_tp {
                continue;
            }
            let cand_n = rev_path[k] as usize;
            let cand_c = nav_nodes[cand_n].centroid;
            let d2 = dist_sq_3(from_pos, cand_c);
            if d2 > 5.5 * 5.5 {
                continue;
            }
            // Never string-pull UP a ramp (avoids walking into the solid side curb of a ramp!).
            // Allow `k == 2` across a verified open-air drop-off (`dz >= -2.45`) ONLY when `path[1]`
            // is strictly backtracking behind `from_pos -> path[2]` (kills `A <-> B -> drop` loops!).
            let dz = cand_c[2] - from_pos[2];
            // A short ramp mouth (`dz <= 0.45`) may be pulled when `path[1]` is strictly behind us (the classic
            // `A <-> B` dither at a ramp foot); the dense floor-continuity + wall checks below still guard curbs.
            let backtrack_pull = k == 2 && dz > 0.22 && dz <= 0.45 && {
                let p1 = nav_nodes[rev_path[1] as usize].centroid;
                (p1[0] - from_pos[0]) * (cand_c[0] - from_pos[0]) + (p1[1] - from_pos[1]) * (cand_c[1] - from_pos[1]) < 0.0
            };
            if (dz > 0.22 && !backtrack_pull) || dz < -2.45 {
                continue;
            }
            let is_drop_pull = dz < -0.95;
            if is_drop_pull && k > 2 {
                continue;
            }
            // Every intermediate node must be on the same floor as `from_pos` (flat corridor/balcony).
            let mut mid_flat = true;
            for mi in 1..k {
                if (nav_nodes[rev_path[mi] as usize].centroid[2] - from_pos[2]).abs() > 0.22 {
                    mid_flat = false;
                    break;
                }
            }
            if !mid_flat {
                continue;
            }
            // If descending (`dz < -0.22`), only skip backtracking flat hops (`path[k-1]` behind us).
            if dz < -0.22 {
                let p_prev = nav_nodes[rev_path[k - 1] as usize].centroid;
                let v1x = p_prev[0] - from_pos[0];
                let v1y = p_prev[1] - from_pos[1];
                let v2x = cand_c[0] - from_pos[0];
                let v2y = cand_c[1] - from_pos[1];
                if v1x * v2x + v1y * v2y >= 0.0 {
                    continue;
                }
            }
            // Never string-pull through a locked door.
            let mut door_blocked = false;
            for m in machines {
                if m.is_blocking() && m.is_locked() {
                    let dx = cand_c[0] - m.pos[0];
                    let dy = cand_c[1] - m.pos[1];
                    if dx * dx + dy * dy < 2.25 && (cand_c[2] - m.pos[2]).abs() < 2.2 {
                        door_blocked = true;
                        break;
                    }
                }
            }
            if door_blocked {
                continue;
            }
            if has_col {
                if is_drop_pull {
                    if crate::collision::check_wall_segment(
                        from_pos,
                        [cand_c[0], cand_c[1], from_pos[2]],
                        bsp_col,
                    )
                    .is_some()
                    {
                        continue;
                    }
                    let drop_dist = (from_pos[2] - cand_c[2]).max(0.5) + 0.65;
                    if !crate::collision::raycast_world(
                        [cand_c[0], cand_c[1], from_pos[2] + 0.45],
                        [0.0, 0.0, -1.0],
                        drop_dist,
                        bsp_col,
                    )
                    .is_some_and(|h| h.normal[2] >= 0.45 && h.point[2] <= cand_c[2] + 0.35)
                    {
                        continue;
                    }
                } else {
                    if crate::collision::check_wall_segment(from_pos, cand_c, bsp_col).is_some() {
                        continue;
                    }
                    // Raised-obstacle clearance: a stair/ramp/curb edge beside the line (floor higher than the interpolated
                    // height by > FLANK_RAISE within the body radius) drags the bot onto a slope it cannot climb or
                    // wedges it against the edge. Only pulls are rejected; the spine path (`path[1]`) is unaffected.
                    {
                        let ldx = cand_c[0] - from_pos[0];
                        let ldy = cand_c[1] - from_pos[1];
                        let ll = sqrtf_approx(ldx * ldx + ldy * ldy).max(1e-3);
                        let (ox, oy) = (-ldy / ll * FLANK_OFFSET, ldx / ll * FLANK_OFFSET);
                        let steps = ((ll / FLANK_STEP) as usize).max(1);
                        let mut raised = false;
                        'flank: for si in 0..=steps {
                            let f = (si as f32 / steps as f32).min(1.0);
                            let (px, py) = (from_pos[0] + ldx * f, from_pos[1] + ldy * f);
                            let pz = from_pos[2] + (cand_c[2] - from_pos[2]) * f;
                            for sgn in [-1.0f32, 1.0] {
                                if let Some(h) = crate::collision::raycast_world(
                                    [px + ox * sgn, py + oy * sgn, pz + 1.0],
                                    [0.0, 0.0, -1.0],
                                    1.8,
                                    bsp_col,
                                ) {
                                    if h.point[2] > pz + FLANK_RAISE && h.point[2] < pz + 1.2 {
                                        raised = true;
                                        break 'flank;
                                    }
                                }
                            }
                        }
                        if raised {
                            continue;
                        }
                    }
                    // Verify solid walkable floor exists beneath intermediate sample points so bots
                    // NEVER shortcut across open balcony/atrium voids or clip ramp side walls!
                    let samples = if k == 2 { 1usize } else { 2usize };
                    let mut floor_ok = true;
                    let floor_tol = if dz < -0.22 { 0.72 } else { 0.45 };
                    for si in 1..=samples {
                        let frac = (si as f32) / ((samples + 1) as f32);
                        let sx = from_pos[0] + (cand_c[0] - from_pos[0]) * frac;
                        let sy = from_pos[1] + (cand_c[1] - from_pos[1]) * frac;
                        let sz = from_pos[2] + (cand_c[2] - from_pos[2]) * frac;
                        match crate::collision::raycast_world([sx, sy, sz + 0.45], [0.0, 0.0, -1.0], 1.45, bsp_col) {
                            Some(hit) if hit.normal[2] >= 0.45 && (sz - hit.point[2]).abs() <= floor_tol => {}
                            _ => {
                                floor_ok = false;
                                break;
                            }
                        }
                    }
                    if !floor_ok {
                        continue;
                    }
                }
            } else {
                // Without collision triangles, only skip a backtracking hop (`path[1]` behind `from_pos -> path[2]`).
                if k > 2 {
                    continue;
                }
                let p1 = nav_nodes[rev_path[1] as usize].centroid;
                let v1x = p1[0] - from_pos[0];
                let v1y = p1[1] - from_pos[1];
                let v2x = cand_c[0] - from_pos[0];
                let v2y = cand_c[1] - from_pos[1];
                if v1x * v2x + v1y * v2y >= 0.0 {
                    continue;
                }
            }
            chosen_k = k;
            break;
        }
    }

    let next_idx = rev_path[chosen_k] as usize;
    if chosen_k >= 2 {
        // Advance cached node off any side-sliver so the next local walk stays on the main spine!
        *cached_node = rev_path[chosen_k - 1] as i16;
    } else if dist_sq_3(from_pos, nav_nodes[next_idx].centroid) < 0.81 {
        *cached_node = next_idx as i16;
    }
    let mut out_wp = nav_nodes[next_idx].centroid;
    // Corner-cut guard: a bot standing off the node-centroid spine (e.g. west of a narrow deck bridge) must not cut
    // straight across a void to the next node. Re-center on the current node first; its centroid line to the next
    // node is already vetted (flush edge) or has a precomputed portal bend.
    if chosen_k == 1 && !bsp_col_tris_empty(col) {
        let bsp_col = col.without_props();
        let cur_c = nav_nodes[rev_path[0] as usize].centroid;
        if dist_sq_3(from_pos, out_wp) > 1.2 * 1.2
            && dist_sq_3(from_pos, cur_c) > 0.55 * 0.55
            && (cur_c[2] - from_pos[2]).abs() < 0.9
            && (out_wp[2] - cur_c[2]).abs() < 0.5 // flat hops only: drops/ramps legitimately leave the continuous floor
            && !segment_floor_continuous(from_pos, out_wp, bsp_col)
            && segment_floor_continuous(from_pos, cur_c, bsp_col)
        {
            return cur_c;
        }
    }
    // Drop-off lip push-past: when dropping >= 0.95 wu off a balcony/ledge, steer slightly past
    // the landing centroid along the drop direction so the bot's 0.24 wu capsule clears the lip
    // instead of halting with 2 cm of its toe caught on the upper deck edge.
    if out_wp[2] < from_pos[2] - 0.95 {
        let prev_c = nav_nodes[rev_path[chosen_k - 1] as usize].centroid;
        let ddx = out_wp[0] - prev_c[0];
        let ddy = out_wp[1] - prev_c[1];
        let ddl = sqrtf_approx(ddx * ddx + ddy * ddy);
        if ddl > 0.2 {
            let push = [
                out_wp[0] + (ddx / ddl) * 0.55,
                out_wp[1] + (ddy / ddl) * 0.55,
                out_wp[2],
            ];
            let bsp_col = col.without_props();
            let drop_dist = (from_pos[2] - out_wp[2]).max(0.5) + 0.65;
            let clear = bsp_col.tris.is_empty()
                || (crate::collision::check_wall_segment(
                    [out_wp[0], out_wp[1], from_pos[2]],
                    [push[0], push[1], from_pos[2]],
                    bsp_col,
                )
                .is_none()
                    && crate::collision::raycast_world(
                        [push[0], push[1], from_pos[2] + 0.45],
                        [0.0, 0.0, -1.0],
                        drop_dist,
                        bsp_col,
                    )
                    .is_some_and(|h| h.normal[2] >= 0.45 && h.point[2] <= out_wp[2] + 0.35));
            if clear {
                out_wp = push;
            }
        }
    }
    out_wp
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
/// Desirability tier for MP bots choosing floor weapon pickups (`Rocket/Sniper > Shotgun > PR/Needler > AR/Pistol`).
#[inline]
pub(crate) fn mp_weapon_tier(wk: u8) -> u8 {
    match wk {
        6 => 4, // Rocket Launcher (top power weapon)
        4 => 4, // Sniper Rifle (top power weapon)
        7 => 3, // M90 Shotgun (CQB power weapon)
        2 | 5 => 2, // Plasma Rifle / Needler
        _ => 1, // AR / Pistol / Plasma Pistol
    }
}

#[inline]
fn ai_weapon_kind_to_enum(wk: u8) -> crate::WeaponKind {
    match wk {
        1 => crate::WeaponKind::Pistol,
        2 => crate::WeaponKind::PlasmaRifle,
        3 => crate::WeaponKind::PlasmaPistol,
        4 => crate::WeaponKind::SniperRifle,
        5 => crate::WeaponKind::Needler,
        6 => crate::WeaponKind::RocketLauncher,
        7 => crate::WeaponKind::Shotgun,
        _ => crate::WeaponKind::AssaultRifle,
    }
}

#[inline]
fn weapon_enum_to_ai_kind(k: crate::WeaponKind) -> u8 {
    match k {
        crate::WeaponKind::AssaultRifle => 0,
        crate::WeaponKind::Pistol => 1,
        crate::WeaponKind::PlasmaRifle => 2,
        crate::WeaponKind::PlasmaPistol => 3,
        crate::WeaponKind::SniperRifle => 4,
        crate::WeaponKind::Needler => 5,
        crate::WeaponKind::RocketLauncher => 6,
        crate::WeaponKind::Shotgun => 7,
    }
}

#[inline]
fn default_mp_bot_slot(wk: u8) -> crate::WeaponSlot {
    let kind = ai_weapon_kind_to_enum(wk);
    match kind {
        crate::WeaponKind::Pistol => crate::WeaponSlot { kind, mag_ammo: 12, reserve_ammo: 108 },
        crate::WeaponKind::PlasmaRifle | crate::WeaponKind::PlasmaPistol => {
            crate::WeaponSlot { kind, mag_ammo: 100, reserve_ammo: 0 }
        }
        crate::WeaponKind::SniperRifle => crate::WeaponSlot { kind, mag_ammo: 4, reserve_ammo: 8 },
        crate::WeaponKind::Needler => crate::WeaponSlot { kind, mag_ammo: 20, reserve_ammo: 40 },
        crate::WeaponKind::RocketLauncher => crate::WeaponSlot { kind, mag_ammo: 2, reserve_ammo: 4 },
        crate::WeaponKind::Shotgun => crate::WeaponSlot { kind, mag_ammo: 12, reserve_ammo: 24 },
        crate::WeaponKind::AssaultRifle => crate::WeaponSlot { kind, mag_ammo: 60, reserve_ammo: 300 },
    }
}

fn actor_sight_range_wu(actor_kind: u8, weapon_kind: u8) -> f32 {
    if weapon_kind == 4 {
        return 55.0; // Sniper Rifle marksman (~168 m)
    }
    match actor_kind {
        7 => 42.0,                                               // Spartan Bot
        ACTOR_FLOOD_COMBAT_HUMAN | ACTOR_FLOOD_COMBAT_ELITE => 42.0, // Relentless Flood Combat hunters
        ACTOR_FLOOD_CARRIER => 38.0,                             // Flood Carrier waddler
        ACTOR_FLOOD_INFECTION => 36.0,                           // Flood Infection swarmer
        2 => 40.0,                                               // Elite
        0 | 1 | 5 | 6 => 40.0,                                   // Marine / Crewman / Captain
        _ => 36.0,                                               // Grunt / Jackal
    }
}

fn actor_move_speed_wu(actor_kind: u8, behavior: AiBehavior, evading: bool) -> f32 {
    let base = match actor_kind {
        ACTOR_SPARTAN_BOT => 1.85,          // Spartan Bot
        ACTOR_ELITE => 1.80,                // Elite
        ACTOR_FLOOD_COMBAT_ELITE => 1.95,   // Flood Elite Combat Form: menacing pursuit speed (fair PSP kiting!)
        ACTOR_FLOOD_COMBAT_HUMAN => 1.85,   // Flood Human Combat Form: relentless shambling rush!
        ACTOR_FLOOD_CARRIER => 0.92,        // Flood Carrier Form: slow menacing waddle
        ACTOR_FLOOD_INFECTION => 2.65,      // Flood Infection Form: tiny fast scurrying swarmer!
        ACTOR_HUNTER => 1.12,               // Hunter
        ACTOR_JOHNSON => 1.62,              // Sergeant Johnson
        ACTOR_MARINE | ACTOR_CREWMAN | ACTOR_CAPTAIN | ACTOR_MARINE_UNARMORED => 1.55,
        ACTOR_JACKAL => 1.22,               // Jackal crouched shield pace
        _ => 1.25,                          // Grunt
    };
    let mult = if evading {
        1.55
    } else {
        match behavior {
            AiBehavior::Flee => if actor_kind == ACTOR_GRUNT || actor_kind == ACTOR_JACKAL { 1.42 } else { 1.30 },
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

pub fn mp_control_point(mission_id: u8, wp: u8) -> Option<[f32; 3]> {
    if mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
        const PTS: [[f32; 3]; 8] = [
            [86.52, -142.79, 1.05], // Red Base front (snapped onto cooked floor/navmesh; old (86.5,-142.0) had no floor)
            [74.0, -130.0, 0.70], // Red side hill
            [68.0, -118.0, 0.60], // Mid-canyon ridge
            [81.0, -112.0, 1.30], // East cliff overlook
            [56.0, -124.0, 0.70], // West cliff cave path
            [60.0, -104.0, 1.05], // Blue mid-field (z snapped onto floor z=1.03)
            [49.5, -93.0, 0.50],  // Blue Base front
            [43.5, -82.0, 1.75],  // Blue Base roof
        ];
        Some(PTS[(wp as usize) % PTS.len()])
    } else if mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
        const PTS: [[f32; 3]; 8] = [
            [19.2, 13.75, -0.18], // Red Base outside front entrance
            [17.86, 17.58, -0.18], // Red north flank (snapped onto floor; old (17.0,17.5) is a hole -> bots fell out of the world)
            [17.0, 10.0, -0.18],  // Red south flank
            [13.5, 13.7, -0.35],  // Creek center bridge
            [11.3, 18.5, -0.18],  // North boulder overlook
            [11.3, 8.6, -0.18],   // South boulder overlook
            [8.8, 13.75, -0.18],  // Blue Base outside front entrance
            [14.2, 13.7, -0.25],  // Mid-creek control
        ];
        Some(PTS[(wp as usize) % PTS.len()])
    } else if mission_id == pack_format::campaign::HANG_EM_HIGH_MISSION_ID {
        const PTS: [[f32; 3]; 8] = [
            [14.54, 9.36, -3.36],   // Red Base upper balcony
            [16.08, 3.30, -3.47],   // North catwalk (Plasma Rifle)
            [19.84, 3.29, -3.47],   // North catwalk center (reachable!)
            [15.98, -7.18, -3.47],  // Center Overshield Catwalk
            [15.34, -10.06, -5.58], // Rocket Launcher Balcony
            [12.98, -2.53, -7.95],  // West main floor pillars
            [27.99, -2.55, -7.95],  // East main floor pillars
            [28.53, -14.10, -2.79], // Blue High Base ledge
        ];
        Some(PTS[(wp as usize) % PTS.len()])
    } else if mission_id == pack_format::campaign::CHILL_OUT_MISSION_ID {
        const PTS: [[f32; 3]; 8] = [
            [8.19, -2.72, 2.38],  // Camo balcony
            [10.24, 0.48, 3.53],  // Top Sniper perch
            [10.06, 4.02, 3.53],  // Upper East Plasma hall
            [5.12, 6.66, 3.53],   // Upper Center bridge
            [0.74, 12.23, 0.75],  // North Rocket balcony
            [-5.46, 10.36, 0.00], // Shotgun room
            [-3.45, 6.39, 0.00],  // West Overshield hall
            [1.79, 1.35, 0.00],   // Lower Center floor
        ];
        Some(PTS[(wp as usize) % PTS.len()])
    } else if mission_id == pack_format::campaign::WIZARD_MISSION_ID {
        const PTS: [[f32; 3]; 8] = [
            [6.52, -2.27, -4.50],  // East ring
            [1.84, 6.48, -4.50],   // North ring
            [-6.77, 2.03, -4.50],  // West ring
            [-1.58, -6.52, -4.50], // South ring
            [6.89, -5.58, -2.75],  // SE upper balcony
            [-6.80, 5.69, -2.75],  // NW upper balcony
            [2.28, 1.96, -4.50],   // Center NE pillar
            [-2.07, -1.95, -4.50], // Center SW pillar
        ];
        Some(PTS[(wp as usize) % PTS.len()])
    } else if mission_id == pack_format::campaign::DAMNATION_MISSION_ID {
        const PTS: [[f32; 3]; 8] = [
            [10.85, -13.40, 6.70], // Top Covenant Base
            [8.47, -7.40, 3.40],   // East Upper Ramp Approach (clear of balcony railing!)
            [8.47, 2.83, 3.40],    // East Shotgun Walkway
            [1.12, 7.45, 3.40],    // Central Bridge North
            [-3.72, 12.59, 3.40],  // Blue Base Upper
            [-2.84, 12.51, 1.20],  // Blue Base Lower Teleporter
            [-12.44, 9.61, -0.40], // Hydro Basin NW
            [-6.57, -5.64, -0.20], // Lower Center Basin
        ];
        Some(PTS[(wp as usize) % PTS.len()])
    } else if mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID {
        const PTS: [[f32; 3]; 8] = [
            [-0.85, -6.61, 0.16],   // Center Upper Snow Bridge
            [2.17, 56.74, -2.06],   // North Snow Canyon Arch
            [-40.32, 32.68, 0.16],  // West Ridge Overlook
            [39.95, 29.08, 0.16],   // East Ridge Overlook
            [4.16, -33.03, -3.89],  // South Tunnel East
            [-7.20, -33.35, -3.89], // South Tunnel West
            [-33.54, 18.87, -2.11], // West Canyon Floor
            [32.53, -3.73, -3.36],  // East Canyon Floor
        ];
        Some(PTS[(wp as usize) % PTS.len()])
    } else {
        None
    }
}

/// Exact Battle Creek (`beavercreek/bsp0.hpak`) doorway portal router:
/// Both Red Base (`X > 21.4`) and Blue Base (`X < 6.6`) have a solid interior baffle wall
/// (`X = 22.88` / `X = 5.25`) directly behind a narrow `Y = 13.5..14.0` front doorway, connected
/// to the back rooms only via side corridors (`Y = 17.05` north, `Y = 10.65` south).
/// Funneling bots through these exact verified portals prevents teammates from ever jamming at the entrance!
pub(crate) fn route_battlecreek_waypoint(my_pos: [f32; 3], goal: [f32; 3]) -> [f32; 3] {
    // Verified exact `beavercreek/bsp0.hpak` base & trapezoidal doorway geometry:
    // - Red Base: baffle wall at X=22.88 (clear at X<=22.52), side corridors Y=17.05 / 10.65,
    //   front doorway X=[20.95..22.00], jambs Y=[13.45..14.05] -> exact center Y=13.75!
    // - Blue Base: baffle wall at X=5.25 (clear at X>=5.58), side corridors Y=17.05 / 10.65,
    //   front doorway X=[6.16..6.36], jambs Y=[13.59..13.99] -> exact center Y=13.79!
    let in_red_base = my_pos[0] > 20.8 && my_pos[1] >= 9.5 && my_pos[1] <= 17.9;
    let in_blue_base = my_pos[0] < 6.9 && my_pos[1] >= 9.5 && my_pos[1] <= 17.9;
    let goal_in_red = goal[0] > 21.6 && goal[1] >= 9.8 && goal[1] <= 17.6;
    let goal_in_blue = goal[0] < 6.4 && goal[1] >= 9.8 && goal[1] <= 17.6;

    if in_red_base && !goal_in_red {
        // Lower ground floor of Red Base (`z < -0.75`): Halo CE Battle Creek is 180-deg point-symmetric —
        // Red Base's lower front doorway is exclusively on the NORTH side at Y=16.25 (X=21.5..19.2)!
        if my_pos[2] < -0.75 {
            if my_pos[0] > 22.60 && my_pos[1] < 15.6 {
                return [22.35, my_pos[1].clamp(10.55, 16.25), -1.35];
            }
            if my_pos[0] > 21.4 && (my_pos[1] - 16.25).abs() > 0.45 {
                return [22.35, 16.25, -1.35];
            }
            return [19.20, 16.25, -1.35];
        }
        // Behind/beside interior baffle wall (X > 22.55): finish clearing the baffle corner before turning to Y=13.75!
        if my_pos[0] > 22.55 {
            let side_y = if my_pos[1] >= 13.75 { 17.05 } else { 10.65 };
            if (my_pos[1] - side_y).abs() > 0.95 && my_pos[0] < 26.2 {
                return [my_pos[0].max(24.5), side_y, my_pos[2]];
            }
            return [22.36, side_y, -0.17];
        }
        // In front hallway (22.05 <= X <= 22.55): align toward Y = 13.75, then push cleanly out the doorway!
        if my_pos[0] >= 22.08 && (my_pos[1] - 13.75).abs() > 0.22 {
            return [22.36, 13.75, -0.18];
        }
        return [19.20, 13.75, -0.18];
    }
    if !in_red_base && goal_in_red && my_pos[0] > 18.0 {
        if my_pos[0] < 20.85 && (my_pos[1] - 13.75).abs() > 0.20 {
            return [19.60, 13.75, -0.18];
        }
        return [22.36, 13.75, -0.18];
    }
    if in_blue_base && !goal_in_blue {
        // Lower ground floor of Blue Base (`z < -0.75`): 180-deg rotation of Red Base —
        // Blue Base's lower front doorway is exclusively on the SOUTH side at Y=11.25 (X=6.6..8.8)!
        if my_pos[2] < -0.75 {
            if my_pos[0] < 5.50 && my_pos[1] > 11.9 {
                return [5.72, my_pos[1].clamp(11.25, 17.05), -1.35];
            }
            if my_pos[0] < 6.7 && (my_pos[1] - 11.25).abs() > 0.45 {
                return [5.72, 11.25, -1.35];
            }
            return [8.80, 11.25, -1.35];
        }
        // Behind/beside interior baffle wall (X < 5.55): finish clearing the baffle corner before turning to Y=13.79!
        if my_pos[0] < 5.55 {
            let side_y = if my_pos[1] >= 13.79 { 17.05 } else { 10.65 };
            if (my_pos[1] - side_y).abs() > 0.95 && my_pos[0] > 1.8 {
                return [my_pos[0].min(3.5), side_y, my_pos[2]];
            }
            return [5.72, side_y, -0.10];
        }
        // In front hallway (5.55 <= X <= 6.08): align toward Y = 13.79, then push cleanly out the doorway!
        if my_pos[0] <= 6.08 && (my_pos[1] - 13.79).abs() > 0.22 {
            return [5.72, 13.79, -0.12];
        }
        return [8.80, 13.79, -0.18];
    }
    if !in_blue_base && goal_in_blue && my_pos[0] < 10.0 {
        if my_pos[0] > 6.85 && (my_pos[1] - 13.79).abs() > 0.20 {
            return [8.40, 13.79, -0.18];
        }
        return [5.72, 13.79, -0.12];
    }
    goal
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
        let weapon_kind = sanitize_covenant_weapon(actor_kind, weapon_kind);
        let idx = self.spawn_biped(pos, yaw)?;
        let b = &mut self.bipeds[idx];
        b.team = team;
        b.model_id = match actor_kind {
            1 => 10,                        // Crewman (UNSC Cryo Tech / Sam / Bridge Crew)
            2 => 3,                         // Elite
            3 => 4,                         // Grunt
            4 => 11,                        // Jackal
            5 => 12,                        // Captain Keyes
            6 => 13,                        // Unarmored Marine
            7 => 14,                        // Spartan Bot (Cyborg MJOLNIR MP)
            8 => 15,                        // Hunter (Mgalekgolo heavy armored unit)
            9 => 17,                        // Sergeant Avery Johnson (`sgt_johnson-100`)
            ACTOR_FLOOD_COMBAT_HUMAN => 20, // Flood Combat Form (Human)
            ACTOR_FLOOD_COMBAT_ELITE => 21, // Flood Combat Form (Shielded Elite)
            ACTOR_FLOOD_CARRIER => 22,      // Flood Carrier Form
            ACTOR_FLOOD_INFECTION => 23,    // Flood Infection Form
            _ => 5,                         // Armored Marine
        };
        b.grenades = 0;
        b.plasma_grenades = 0;
        match actor_kind {
            2 => {
                // Covenant Elite: Plasma Grenades ONLY (zero human frag grenades!)
                b.health = 75.0;
                b.max_health = 75.0;
                b.shield = 75.0;
                b.max_shield = 75.0;
                b.plasma_grenades = 2;
            }
            ACTOR_FLOOD_COMBAT_HUMAN => {
                // Authentic tanky Halo CE Flood Human Combat Form (~12 AR rounds or 1-2 close Shotgun blasts)
                b.health = 115.0;
                b.max_health = 115.0;
                b.shield = 0.0;
                b.max_shield = 0.0;
            }
            ACTOR_FLOOD_COMBAT_ELITE => {
                // Authentic tanky Halo CE Shielded Flood Elite Combat Form (shred 75 shields + 130 HP body)
                b.health = 130.0;
                b.max_health = 130.0;
                b.shield = 75.0;
                b.max_shield = 75.0;
            }
            ACTOR_FLOOD_CARRIER => {
                // Flood Carrier Form: bloated spore sac pops reliably if spotted in the mist!
                b.health = 50.0;
                b.max_health = 50.0;
                b.shield = 0.0;
                b.max_shield = 0.0;
            }
            ACTOR_FLOOD_INFECTION => {
                // Retail `c10.map` Flood Infection Form (`actv body_vitality = 0.01`): always pops cleanly in 1 hit!
                b.health = 1.0;
                b.max_health = 1.0;
                b.shield = 0.0;
                b.max_shield = 0.0;
            }
            7 => {
                // MP Spartan Bot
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
            }
            3 => {
                // Covenant Grunt: Plasma Grenades ONLY (zero human frag grenades!)
                b.health = 45.0;
                b.max_health = 45.0;
                b.shield = 0.0;
                b.max_shield = 0.0;
                b.plasma_grenades = 2;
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
        if is_firefight_enemy_team(team) && actor_kind != 7 && actor_kind != ACTOR_FLOOD_INFECTION {
            let difficulty = self.difficulty as usize;
            let vscale = self.gameplay.diff_enemy_vitality[difficulty];
            let shield_scale = self.gameplay.diff_enemy_shield[difficulty];
            b.health *= vscale;
            b.max_health *= vscale;
            b.shield *= shield_scale;
            b.max_shield *= shield_scale;
        }
        b.anim_phase = (idx as f32) * 0.7;
        if actor_kind == ACTOR_SPARTAN_BOT {
            b.weapons[0] = default_mp_bot_slot(weapon_kind);
            b.weapons[1] = if weapon_kind == 1 {
                default_mp_bot_slot(0)
            } else {
                default_mp_bot_slot(1)
            };
            b.active_weapon = 0;
        } else if is_covenant_actor(actor_kind) {
            // Covenant bipeds carry strictly Covenant weapons (never default human AR/Pistol!)
            let cov_slot = match weapon_kind {
                2 => crate::WeaponSlot { kind: crate::WeaponKind::PlasmaRifle, mag_ammo: 100, reserve_ammo: 0 },
                5 => crate::WeaponSlot { kind: crate::WeaponKind::Needler, mag_ammo: 20, reserve_ammo: 60 },
                _ => crate::WeaponSlot { kind: crate::WeaponKind::PlasmaPistol, mag_ammo: 100, reserve_ammo: 0 },
            };
            b.weapons[0] = cov_slot;
            b.weapons[1] = cov_slot;
            b.active_weapon = 0;
        } else if is_flood_combat_actor(actor_kind) && weapon_kind <= 7 {
            let flood_slot = default_mp_bot_slot(weapon_kind);
            b.weapons[0] = flood_slot;
            b.weapons[1] = flood_slot;
            b.active_weapon = 0;
        }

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
        if actor_kind == ACTOR_CREWMAN && weapon_kind != 1 {
            self.bipeds[idx].grenades = 0;
        }
        ai.grenade_cd = if actor_kind == ACTOR_SPARTAN_BOT && self.mp_config.mode.is_koth() {
            30 + ((idx as u16 * 17) % 30)
        } else {
            150 + ((idx as u16 * 37) % 120)
        };
        ai.special_fire_cd = if actor_kind == ACTOR_JACKAL {
            75 + ((idx as u16 * 29) % 75)
        } else if actor_kind == ACTOR_HUNTER {
            24
        } else {
            0
        };
        ai.strafe_dir = if (idx & 1) == 0 { 1 } else { -1 };
        if is_flood_combat_actor(actor_kind) || actor_kind == ACTOR_FLOOD_INFECTION {
            // Brief 0–5 tick stagger so packs don't leap in identical frame lockstep,
            // while remaining ready to pounce immediately on entering `2.5..5.5 wu`!
            ai.jump_cd = (idx as u8) % 6;
        }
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
    #[inline(never)]
    pub fn step_ai(
        &mut self,
        col: CollisionWorld<'_>,
        nav_nodes: &[PackNavNode],
        firing_positions: &[PackFiringPos],
        view: AiViewParams<'_>,
        scheduler_enabled: bool,
    ) -> AiStepStats {
        self.refresh_spatial_masks();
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
            } else if count_30hz < (if is_mp_map && self.script_vm.mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID { 6 } else if self.script_vm.mission_id == 3 { 8 } else { MAX_30HZ_AI })
                && (is_mp_map || d2 <= RANGE_15M_WU_SQ || in_view)
            {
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

        // 3. Run AI brain for each scheduled actor this tick (cap A* repaths at 1/tick when scheduler is on).
        let mut astar_budget: u8 = 1;
        for k in 0..run_len {
            let idx = run_list[k];
            let dt_scale: u16 = match self.ai[idx].tier {
                AiTier::Hz30 => 1,
                AiTier::Hz10 => 3,
                AiTier::Hz2 => 15,
            };
            self.update_one_ai(idx, dt_scale, scheduler_enabled, col, nav_nodes, firing_positions, &mut astar_budget, &mut stats);
        }

        // Clear per-tick sound events after AI have heard them.
        for s in self.sounds.iter_mut() {
            s.active = false;
        }

        stats
    }

    #[inline(never)]
    fn update_mp_bot_duel_crouch(
        &mut self,
        idx: usize,
        actor_kind: u8,
        weapon_kind: u8,
        can_crouch: bool,
        dist: f32,
    ) {
        if actor_kind != ACTOR_SPARTAN_BOT {
            return;
        }
        if can_crouch
            && self.bipeds[idx].on_ground
            && matches!(
                self.difficulty,
                pack_format::campaign::Difficulty::Heroic
                    | pack_format::campaign::Difficulty::Legendary
            )
            && matches!(weapon_kind, 1 | 4)
            && dist > 6.0
            && dist < 24.0
        {
            let cycle = (self.tick_count.wrapping_add((idx as u32) * 19)) % 64;
            self.bipeds[idx].crouching = cycle < 14;
        } else {
            self.bipeds[idx].crouching = false;
        }
    }

    #[inline(never)]
    fn apply_ai_horizontal_velocity(
        &mut self,
        idx: usize,
        actor_kind: u8,
        nx: f32,
        ny: f32,
        spd: f32,
        dt_scale: u16,
    ) {
        // Preserve Flood ballistic leaping velocity mid-air so high athletic lunges carry across the arena!
        if self.ai[idx].flood_leap_ticks > 0 && !self.bipeds[idx].on_ground {
            return;
        }
        // Retail Halo CE Plasma Stun slowdown (`0.62x`) + crisp AI horizontal steering
        let eff_spd = if self.bipeds[idx].stun_ticks > 0 { spd * 0.62 } else { spd };
        let target_vx = nx * eff_spd;
        let target_vy = ny * eff_spd;
        let _ = (actor_kind, dt_scale);
        self.bipeds[idx].vel[0] = target_vx;
        self.bipeds[idx].vel[1] = target_vy;
    }

    #[inline(never)]
    fn update_one_ai(
        &mut self,
        idx: usize,
        dt_scale: u16,
        scheduler_enabled: bool,
        col: CollisionWorld<'_>,
        nav_nodes: &[PackNavNode],
        firing_positions: &[PackFiringPos],
        astar_budget: &mut u8,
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
        let is_mp_bot = actor_kind == ACTOR_SPARTAN_BOT
            || pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id);
        let is_flood = is_flood_actor(actor_kind);
        let is_unarmed_crew = !is_mp_bot && actor_kind == ACTOR_CREWMAN && weapon_kind != 1;
        let dt_u8 = dt_scale as u8;

        self.ai[idx].fire_cd = self.ai[idx].fire_cd.saturating_sub(dt_u8);
        self.ai[idx].grenade_cd = self.ai[idx].grenade_cd.saturating_sub(dt_scale);
        self.ai[idx].alert_ticks = self.ai[idx].alert_ticks.saturating_sub(dt_scale);
        self.ai[idx].strafe_ticks = self.ai[idx].strafe_ticks.saturating_sub(dt_u8);
        self.ai[idx].evade_ticks = self.ai[idx].evade_ticks.saturating_sub(dt_u8);
        self.ai[idx].melee_cd = self.ai[idx].melee_cd.saturating_sub(dt_u8);
        self.bipeds[idx].melee_cooldown = self.bipeds[idx].melee_cooldown.saturating_sub(dt_u8);
        self.ai[idx].react_ticks = self.ai[idx].react_ticks.saturating_sub(dt_u8);
        self.ai[idx].jump_cd = self.ai[idx].jump_cd.saturating_sub(dt_u8);
        self.ai[idx].flood_leap_ticks = self.ai[idx].flood_leap_ticks.saturating_sub(dt_u8);
        if self.bipeds[idx].on_ground && self.ai[idx].flood_leap_ticks < 28 {
            self.ai[idx].flood_leap_ticks = 0;
        }
        // Hold position while a resurrected Flood Combat Form rises back up from prone (`ANIM_CLIP_RESURRECT = 63`)!
        if self.ai[idx].flood_resurrect_ticks > 0 {
            self.ai[idx].flood_resurrect_ticks = self.ai[idx].flood_resurrect_ticks.saturating_sub(dt_u8);
            self.bipeds[idx].vel[0] *= 0.25;
            self.bipeds[idx].vel[1] *= 0.25;
            self.bipeds[idx].wake();
            self.ai[idx].prev_pos = my_pos;
            return;
        }
        // Flood Carrier Form active proximity swell -> toxic green spore detonation + 4-6 Infection Forms!
        if actor_kind == ACTOR_FLOOD_CARRIER && self.ai[idx].carrier_swell_ticks > 0 {
            self.bipeds[idx].vel[0] *= 0.45;
            self.bipeds[idx].vel[1] *= 0.45;
            self.bipeds[idx].melee_cooldown = self.bipeds[idx].melee_cooldown.max(18);
            self.bipeds[idx].wake();
            if (self.tick_count & 1) == 0 {
                let ang = (self.tick_count as f32) * 1.3;
                let (sa, ca) = sim_sin_cos(ang);
                self.spawn_particle(
                    [my_pos[0] + ca * 0.25, my_pos[1] + sa * 0.25, my_pos[2] + 0.48],
                    [ca * 0.6, sa * 0.6, 0.9],
                    0xE044_F058,
                    0.085,
                    8,
                );
            }
            if self.ai[idx].carrier_swell_ticks <= dt_u8 {
                self.ai[idx].carrier_swell_ticks = 0;
                self.detonate_flood_carrier(idx, col);
            } else {
                self.ai[idx].carrier_swell_ticks -= dt_u8;
            }
            self.ai[idx].prev_pos = my_pos;
            return;
        }
        self.ai[idx].magic_sight_player_ticks = self.ai[idx].magic_sight_player_ticks.saturating_sub(dt_scale);
        self.ai[idx].magic_sight_enc_ticks = self.ai[idx].magic_sight_enc_ticks.saturating_sub(dt_scale);
        self.ai[idx].evade_cd = self.ai[idx].evade_cd.saturating_sub(dt_u8);
        self.ai[idx].flee_ticks = self.ai[idx].flee_ticks.saturating_sub(dt_u8);
        self.ai[idx].special_fire_cd = self.ai[idx].special_fire_cd.saturating_sub(dt_scale);
        self.ai[idx].surprise_ticks = self.ai[idx].surprise_ticks.saturating_sub(dt_u8);
        self.ai[idx].cover_recheck_cd = self.ai[idx].cover_recheck_cd.saturating_sub(dt_u8);
        self.ai[idx].repath_cd = self.ai[idx].repath_cd.saturating_sub(dt_u8);
        self.ai[idx].lunge_recover_ticks = self.ai[idx].lunge_recover_ticks.saturating_sub(dt_u8);
        self.ai[idx].revenge_ticks = self.ai[idx].revenge_ticks.saturating_sub(dt_scale);
        if self.ai[idx].revenge_ticks == 0 {
            self.ai[idx].revenge_idx = -1;
        }
        if self.ai[idx].flee_ticks == 0 {
            self.ai[idx].blind_panic = false;
        }
        if self.ai[idx].magic_sight_enc_ticks == 0 {
            self.ai[idx].magic_sight_enc = -1;
        }
        // Stagger/flinch immediately cancels Jackal Overcharged Plasma Pistol windup!
        if self.bipeds[idx].flinch_ticks > 0 && actor_kind == ACTOR_JACKAL {
            self.ai[idx].charge_windup_ticks = 0;
        }

        let (sy, cy) = sim_sin_cos(my_yaw);
        let fwd_xy = [cy, sy];
        let has_magic_player = self.ai[idx].magic_sight_player_ticks > 0;
        let has_magic_enc = self.ai[idx].magic_sight_enc_ticks > 0 && self.ai[idx].magic_sight_enc >= 0;
        let sight_range = actor_sight_range_wu(actor_kind, weapon_kind);
        let has_revenge = self.ai[idx].revenge_ticks > 0 && self.ai[idx].revenge_idx >= 0;
        let eff_sight = if has_magic_player || has_magic_enc {
            sight_range.max(60.0)
        } else if is_mp_bot && has_revenge {
            95.0
        } else {
            sight_range
        };
        let sight_range_sq = eff_sight * eff_sight;

        // OpenCE `actor_perception.c`: run LOS every tick when alerted/magic-sighted or seeking target,
        // and every 2nd tick otherwise so outdoor valley ambushes engage immediately!
        let is_b30_sched = self.script_vm.mission_id == 3 && scheduler_enabled;
        let do_los_scan = if (is_mp_bot || is_b30_sched) && scheduler_enabled {
            // Open outdoor battle PSP perf (MP & b30 beach): de-synchronized scan cadence with zero
            // `lcm(3, 5) = 15` herd spikes! `Hz10` actors already fire on `tick % 3 == phase_10hz`, so
            // dividing by 3 spreads their 5 Hz scan evenly across all 6 slots; `Hz30` actors spread via
            // coprime `idx * 2` stride. Freshly damaged actors (`revenge_ticks >= 228`) scan immediately!
            let fresh_hit = self.ai[idx].revenge_ticks >= 228;
            if is_b30_sched && self.ai[idx].tier == AiTier::Hz10 {
                let locked = self.ai[idx].seen_target && self.ai[idx].target_idx >= 0;
                let h_stride = if locked { 2usize } else { 1usize };
                fresh_hit || (((self.tick_count as usize) / 3 + (idx / 3)) % h_stride) == 0
            } else {
                let stride = if is_b30_sched {
                    if self.ai[idx].seen_target && self.ai[idx].target_idx >= 0 { 5usize } else { 3usize }
                } else if self.ai[idx].seen_target && self.ai[idx].target_idx >= 0 {
                    6usize
                } else {
                    4usize
                };
                fresh_hit || ((self.tick_count as usize + idx * 2) % stride) == 0
            }
        } else {
            !scheduler_enabled
                || has_magic_player
                || has_magic_enc
                || self.ai[idx].target_idx < 0
                || !self.ai[idx].seen_target
                || self.ai[idx].alert_ticks > 0
                || ((self.tick_count as usize + idx) & 1) == 0
        };

        // AI vision raycasts against BSP buildings + solid rocks/tree trunks + closed doors + vehicles
        // (leaf canopies & tiny bushes remain non-solid in `classify_prop_model`, while rocks & tree trunks provide real cover!).
        let los_col = col;
        let obj_plan = if is_mp_bot {
            self.mp_objective_bot_plan(idx)
        } else {
            crate::objective::BotObjectivePlan::NONE
        };
        let obj_active = obj_plan.role != crate::objective::BotObjectiveRole::None;
        let mut obj_commit_nav = false;

        let mut best_seen: Option<(usize, f32, [f32; 3])> = None;
        let mut los_verified_tid: Option<usize> = None;
        if do_los_scan {
            // Check whether an immediate close-range ground enemy is threatening this bot so bots
            // actively brawling on the ground don't blindly stare up at a sky Banshee and get shot!
            let mut has_close_ground_enemy = false;
            for gi in 0..MAX_BIPEDS {
                if gi == idx {
                    continue;
                }
                let gb = &self.bipeds[gi];
                if !gb.active || gb.health <= 0.0 || gb.team == my_team {
                    continue;
                }
                if gb.active_camo_ticks > 0 && gb.fire_anim_ticks == 0 && gb.hit_flash_ticks == 0 {
                    continue;
                }
                let g_in_ban = self
                    .biped_vehicle(gi)
                    .is_some_and(|(vi, _)| self.vehicles[vi].kind == crate::vehicle::VehicleKind::Banshee);
                if !g_in_ban && dist_sq_3(my_pos, gb.pos) <= 8.0 * 8.0 {
                    has_close_ground_enemy = true;
                    break;
                }
            }

            // Utility-scored top-4 target selection:
            // balances distance, CQB threat urgency, wounded/shield-broken finishing, smart AA slots, and anti-dogpile spreading!
            let mut cands: [(usize, f32, f32, [f32; 3], Option<usize>); 4] =
                [(usize::MAX, f32::MAX, f32::MAX, [0.0; 3], None); 4];
            for ti in 0..MAX_BIPEDS {
                if ti == idx {
                    continue;
                }
                let tb = &self.bipeds[ti];
                if !tb.active || tb.health <= 0.0 || tb.team == my_team {
                    continue;
                }
                let t_veh = self.biped_vehicle(ti).map(|(vi, _)| vi);
                let t_in_banshee = t_veh
                    .is_some_and(|vi| self.vehicles[vi].kind == crate::vehicle::VehicleKind::Banshee);
                let is_koth_veh_holder = is_mp_bot
                    && self.mp_config.mode.is_koth()
                    && t_veh.is_some()
                    && (obj_plan.priority_enemy == Some(ti)
                        || self.mp_objective.active_hill(self.script_vm.mission_id).contains_point(tb.pos));
                let t_eye = t_veh.map_or(tb.eye_pos(), |vi| self.vehicles[vi].com_world());
                let dx = t_eye[0] - my_eye[0];
                let dy = t_eye[1] - my_eye[1];
                let dz = t_eye[2] - my_eye[2];
                let d2 = dx * dx + dy * dy + dz * dz;
                // Authentic Halo CE Active Camo stealth vs. AI: invisible beyond bump range (~2.2 wu)
                // unless actively firing a weapon or taking damage (Banshee hulls are never camouflaged!).
                if !t_in_banshee
                    && tb.active_camo_ticks > 0
                    && tb.fire_anim_ticks == 0
                    && tb.hit_flash_ticks == 0
                    && d2 > 2.2 * 2.2
                {
                    continue;
                }
                let is_elevated_sniper = is_mp_bot
                    && !t_in_banshee
                    && ((ti == self.player_index && (dz > 1.35 || tb.zoom_level > 0))
                        || (ti != self.player_index && self.ai[ti].weapon_kind == 4 && dz > 1.6));
                let is_revenge_tgt = has_revenge && ti == self.ai[idx].revenge_idx as usize;
                let max_d_sq = if is_revenge_tgt {
                    98.0 * 98.0
                } else if t_in_banshee {
                    // Weapon-smart anti-air detection radius: Sniper/Rocket spot across the canyon;
                    // Rifles/Pistols track overhead sweeps; CQB Shotguns ignore high-altitude flyers
                    // unless that Banshee is actively controlling the KotH hill!
                    if is_koth_veh_holder {
                        match weapon_kind {
                            4 | 6 => 88.0 * 88.0,
                            0 | 1 | 2 => 72.0 * 72.0,
                            _ => 40.0 * 40.0,
                        }
                    } else {
                        match weapon_kind {
                            4 | 6 => 88.0 * 88.0,
                            0 | 1 | 2 => 58.0 * 58.0,
                            _ => 24.0 * 24.0,
                        }
                    }
                } else if is_koth_veh_holder {
                    match weapon_kind {
                        4 | 6 => 88.0 * 88.0,
                        _ => 68.0 * 68.0,
                    }
                } else if is_elevated_sniper {
                    82.0 * 82.0
                } else {
                    sight_range_sq
                };
                if d2 > max_d_sq || d2 < 1e-6 {
                    continue;
                }
                let is_magic_tgt = (has_magic_player && ti == self.player_index)
                    || (has_magic_enc && tb.encounter_idx == self.ai[idx].magic_sight_enc);
                let dist = sqrtf_approx(d2);
                let already_locked = self.ai[idx].target_idx == ti as i16;
                // 1:1 OpenCE `actor_perception.c::actor_get_vision_distances` (`a30.map`/`b30.map` actr cones):
                // - Central ±50° (`dot >= 0.64`): full `sight_range` (40 wu)
                // - Outer   ±70° (`dot >= 0.34`): 0.75 * `sight_range` (30 wu)
                // - Periph ±120° (`dot >= -0.50`): 6.0 wu
                // - Sky Banshee detection: 360° engine-roar hearing within 30 wu (or 45 wu while firing/revenge/locked);
                //   beyond 30 wu bots must visually spot the Banshee inside their forward ±75° hemisphere (no map-wide ESP!).
                if t_in_banshee && !is_koth_veh_holder {
                    let ban_firing = t_veh.is_some_and(|vi| self.vehicles[vi].fire_cooldown > 0);
                    let hear_r = if ban_firing { 45.0f32 } else { 30.0f32 };
                    if !is_magic_tgt && !is_revenge_tgt && !already_locked && dist > hear_r {
                        let inv_xy = 1.0 / sqrtf_approx(dx * dx + dy * dy + 1e-6);
                        let dot_fwd = (dx * fwd_xy[0] + dy * fwd_xy[1]) * inv_xy;
                        if dot_fwd < 0.25 {
                            continue;
                        }
                    }
                } else if !t_in_banshee && !is_magic_tgt && !is_mp_bot && self.ai[idx].alert_ticks == 0 && d2 > 4.0 * 4.0 {
                    let inv_xy = 1.0 / sqrtf_approx(dx * dx + dy * dy + 1e-6);
                    let dot_fwd = (dx * fwd_xy[0] + dy * fwd_xy[1]) * inv_xy;
                    let cone_max = if dot_fwd >= 0.64 {
                        sight_range
                    } else if dot_fwd >= 0.34 {
                        sight_range * 0.75
                    } else if dot_fwd >= -0.50 {
                        6.0
                    } else {
                        0.0
                    };
                    if d2 > cone_max * cone_max {
                        continue;
                    }
                }
                let mut score = dist;
                if dist < 5.5 {
                    score -= 4.0;
                }
                if (tb.max_shield > 0.0 && tb.shield <= 8.0) || tb.health < tb.max_health * 0.55 {
                    score -= 6.5;
                }
                if already_locked {
                    score -= 3.2;
                }
                // Smart Anti-Air Squad Distribution (hard cap prevents ALL AIs from staring at the sky while ensuring
                // 1-2 best-equipped unobstructed bots engage player-piloted Banshees overhead — lifted completely if the
                // Banshee is actively controlling the KotH hill!):
                if t_in_banshee && !is_koth_veh_holder {
                    // CQB Shotgun / Needler / Plasma Pistol bots ignore distant high-altitude Banshees unless strafed!
                    if !is_revenge_tgt && matches!(weapon_kind, 7 | 5 | 3) && dist > 15.0 {
                        continue;
                    }
                    let is_ffa = is_mp_bot && !self.mp_config.mode.is_team();
                    let mut aa_attackers = 0u32;
                    let mut aa_heavy_attackers = 0u32;
                    let mut squad_alive = 1u32; // includes self
                    for oi in 0..MAX_BIPEDS {
                        if oi == idx || !self.bipeds[oi].active || self.bipeds[oi].health <= 0.0 || !self.ai[oi].enabled {
                            continue;
                        }
                        if is_ffa || self.bipeds[oi].team == my_team {
                            squad_alive += 1;
                            if self.ai[oi].target_idx == ti as i16 {
                                aa_attackers += 1;
                                if matches!(self.ai[oi].weapon_kind, 4 | 6) {
                                    aa_heavy_attackers += 1;
                                }
                            }
                        }
                    }
                    let max_aa: u32 = match self.difficulty {
                        pack_format::campaign::Difficulty::Easy => 1,
                        pack_format::campaign::Difficulty::Normal => if squad_alive >= 3 { 2 } else { 1 },
                        pack_format::campaign::Difficulty::Heroic
                        | pack_format::campaign::Difficulty::Legendary => {
                            if squad_alive >= 4 { 3 } else if squad_alive >= 2 { 2 } else { 1 }
                        }
                    };
                    let is_heavy_aa = matches!(weapon_kind, 4 | 6);
                    if is_revenge_tgt {
                        // A bot personally strafed by this Banshee fights back immediately!
                        score -= 18.0;
                    } else if aa_attackers >= max_aa && dist >= 14.0 {
                        // Hard squad AA cap: only allow Sniper/Rocket to take over from an AR/Pistol slot (zero oscillation!)
                        if !(is_heavy_aa && aa_heavy_attackers < max_aa) {
                            continue;
                        }
                        score -= 12.0;
                    } else {
                        // Assign best-equipped open-sky bots first (Rocket/Sniper > Pistol/AR/PR)
                        match weapon_kind {
                            4 | 6 => score -= 32.0,
                            0 | 1 | 2 if dist <= 48.0 => score -= 16.0,
                            _ => {}
                        }
                    }
                    if has_close_ground_enemy && !is_revenge_tgt {
                        score += 28.0;
                    }
                }
                if is_mp_bot {
                    let mut ally_attackers = 0u32;
                    for oi in 0..MAX_BIPEDS {
                        if oi != idx && self.bipeds[oi].active && self.bipeds[oi].health > 0.0
                            && self.bipeds[oi].team == my_team && self.ai[oi].target_idx == ti as i16
                        {
                            ally_attackers += 1;
                        }
                    }
                    if obj_plan.priority_enemy == Some(ti) {
                        // Objective focus-fire: prioritize enemy CTF carrier, carrier pursuers/blockers, base campers, or KotH holder!
                        score -= 24.0;
                    } else if self.mp_config.mode == pack_format::campaign::MpMode::CaptureTheFlag {
                        let eflag = self.mp_objective.flags[1 - (my_team as usize).min(1)];
                        if eflag.state == halo_net::play::objective::FLAG_CARRIED
                            && (eflag.carrier as usize) < MAX_BIPEDS
                            && eflag.carrier as usize != idx
                        {
                            let cpos = self.bipeds[eflag.carrier as usize].pos;
                            if dist_sq_3(tb.pos, cpos) <= 16.0 * 16.0 {
                                // Actively focus-fire ANY enemy pressing our friendly flag carrier!
                                score -= 14.0;
                            }
                        }
                    } else if self.mp_config.mode.is_koth()
                        && self.mp_objective.active_hill(self.script_vm.mission_id).contains_point(tb.pos)
                    {
                        score -= 12.0;
                    }
                    if is_koth_veh_holder {
                        // Heavily prioritize breaking any vehicle (Warthog/Ghost/Scorpion/Banshee) controlling the hill!
                        score -= 22.0;
                    }
                    if is_revenge_tgt && (is_elevated_sniper || ti == self.player_index) {
                        // Immediately return fire at an elevated/sniper attacker or player who just shot this bot!
                        score -= 16.0;
                    } else if is_elevated_sniper {
                        // Actively spot and counter-fire high-ground sniper campers!
                        score -= 5.5;
                    }
                    if !t_in_banshee {
                        if is_koth_veh_holder {
                            // Allow full squad focus-fire against an armored vehicle sitting on the active hill.
                            score += (ally_attackers as f32) * 0.35;
                        } else if ti == self.player_index {
                            // Fair balanced threat scoring (allows 2-3 bots to engage a sniper without 7-bot dogpiling!)
                            let dp_pen = if is_revenge_tgt { 1.5 } else { 3.6 };
                            score += (ally_attackers as f32) * dp_pen;
                        } else {
                            score += (ally_attackers as f32) * 2.4;
                        }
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
                        cands[slot] = (ti, score, dist, t_eye, t_veh);
                        break;
                    }
                }
            }
            let max_probes = if is_b30_sched && stats.active_ai >= 16 {
                2
            } else if (is_mp_bot || is_b30_sched) && scheduler_enabled {
                3
            } else {
                4
            };
            for &(ti, _score, dist, t_eye, t_veh) in &cands[..max_probes] {
                if ti == usize::MAX {
                    break;
                }
                let dir = [(t_eye[0] - my_eye[0]) / dist, (t_eye[1] - my_eye[1]) / dist, (t_eye[2] - my_eye[2]) / dist];
                // Ignore the target's own vehicle hull (`t_veh`) so Banshee/Scorpion/Ghost OBBs don't blind AI LOS!
                let blocked = if !los_col.tris.is_empty() || !los_col.prop_bytes.is_empty() {
                    self.raycast_all_blocked_ignoring_vehicle(my_eye, dir, (dist - 0.25).max(0.1), los_col, t_veh)
                } else {
                    false
                };
                if !blocked {
                    best_seen = Some((ti, dist, self.bipeds[ti].pos));
                    los_verified_tid = Some(ti);
                    break;
                }
            }
        } else if self.ai[idx].seen_target && self.ai[idx].target_idx >= 0 {
            let ti = self.ai[idx].target_idx as usize;
            if ti < MAX_BIPEDS && self.bipeds[ti].active && self.bipeds[ti].health > 0.0 {
                let tb = &self.bipeds[ti];
                let d2 = dist_sq_3(my_pos, tb.pos);
                let t_in_ban = self
                    .biped_vehicle(ti)
                    .is_some_and(|(vi, _)| self.vehicles[vi].kind == crate::vehicle::VehicleKind::Banshee);
                let cloaked = !t_in_ban
                    && tb.active_camo_ticks > 0
                    && tb.fire_anim_ticks == 0
                    && tb.hit_flash_ticks == 0
                    && d2 > 2.2 * 2.2;
                let d = sqrtf_approx(d2);
                let keep_sight = if t_in_ban { 88.0 } else { eff_sight };
                if !cloaked && d <= keep_sight {
                    best_seen = Some((ti, d, tb.pos));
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
                    self.ai[idx].lost_sight_ticks = 0;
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
                    self.ai[idx].lost_sight_ticks = 0;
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

        // Capture prior awareness BEFORE mutating `seen_target` (fixes 0-frame acquisition/surprise bug!)
        let was_seen = self.ai[idx].seen_target;
        let was_unaware = self.ai[idx].alert_ticks == 0 && !was_seen;
        self.ai[idx].seen_target = best_seen.is_some();
        self.ai[idx].heard_target = heard_pos.is_some();

        // OpenCE `actor_type_grunt.c:58-59`: Grunt bravery & rally depend directly on living nearby Elites!
        let mut nearby_elite = false;
        let mut nearby_elite_close = false;
        let mut nearby_elite_pos: Option<[f32; 3]> = None;
        let mut recent_dead_elite = false;
        if actor_kind == ACTOR_GRUNT {
            let mut best_ed2 = f32::MAX;
            for oi in 0..MAX_BIPEDS {
                if oi == idx || !self.bipeds[oi].active {
                    continue;
                }
                if self.bipeds[oi].team == TEAM_COVENANT && self.ai[oi].actor_kind == ACTOR_ELITE {
                    let ed2 = dist_sq_3(my_pos, self.bipeds[oi].pos);
                    if self.bipeds[oi].health > 0.0 {
                        let elite_rallying = self.ai[oi].behavior != AiBehavior::TakeCover
                            && self.ai[oi].behavior != AiBehavior::Flee;
                        if ed2 < 14.0 * 14.0 && elite_rallying {
                            nearby_elite = true;
                            if ed2 < best_ed2 {
                                best_ed2 = ed2;
                                nearby_elite_pos = Some(self.bipeds[oi].pos);
                            }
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

        // OpenCE `actor_type_hunter.c`: check if sibling Hunter recently died (bond-brother rage!)
        let mut recent_dead_hunter = false;
        if actor_kind == ACTOR_HUNTER && !self.bipeds[idx].berserk {
            for oi in 0..MAX_BIPEDS {
                if oi != idx
                    && self.bipeds[oi].active
                    && self.bipeds[oi].health <= 0.0
                    && self.bipeds[oi].death_ticks < 240
                    && self.ai[oi].actor_kind == ACTOR_HUNTER
                    && dist_sq_3(my_pos, self.bipeds[oi].pos) < 28.0 * 28.0
                {
                    recent_dead_hunter = true;
                    break;
                }
            }
        }

        if let Some((ti, dist, tpos)) = best_seen {
            let switched_tgt = self.ai[idx].target_idx != ti as i16;
            self.ai[idx].lost_sight_ticks = 0;
            if !is_mp_bot && was_unaware {
                // Authentic retail Halo CE `actv`: frontal contact uses shorter `first_burst_delay`,
                // while flank/close ambush triggers full `surprise_delay` + Grunt close-ambush panic!
                let diff_f = match self.difficulty {
                    pack_format::campaign::Difficulty::Easy => 1.35f32,
                    pack_format::campaign::Difficulty::Normal => 1.00f32,
                    pack_format::campaign::Difficulty::Heroic => 0.72f32,
                    pack_format::campaign::Difficulty::Legendary => 0.48f32,
                };
                let sdx = tpos[0] - my_pos[0];
                let sdy = tpos[1] - my_pos[1];
                let inv_s = 1.0 / sqrtf_approx(sdx * sdx + sdy * sdy + 1e-6);
                let front_dot = (sdx * fwd_xy[0] + sdy * fwd_xy[1]) * inv_s;
                let is_ambush = front_dot < 0.65 || dist < 6.0;
                let base_surp = match actor_kind {
                    ACTOR_GRUNT => if is_ambush { 26.0f32 } else { 15.0f32 },
                    ACTOR_JACKAL => if is_ambush { 16.0f32 } else { 10.0f32 },
                    ACTOR_ELITE => if is_ambush { 14.0f32 } else { 7.0f32 },
                    ACTOR_HUNTER => 14.0f32,
                    ACTOR_FLOOD_COMBAT_HUMAN | ACTOR_FLOOD_COMBAT_ELITE => 5.0f32,
                    ACTOR_FLOOD_CARRIER => 6.0f32,
                    ACTOR_FLOOD_INFECTION => 2.0f32,
                    _ => if is_ambush { 14.0f32 } else { 8.0f32 },
                };
                let ticks = ((base_surp * diff_f) as u8).saturating_add((self.next_rand_u32() % 6) as u8);
                self.ai[idx].surprise_ticks = ticks;
                self.ai[idx].react_ticks = self.ai[idx].react_ticks.max(ticks);
                // Retail Grunt `panic_on_surprise_bit` (`surprise_distance = 6.0 wu`): close ambush makes Grunts scatter briefly!
                if actor_kind == ACTOR_GRUNT && dist < 6.0 && !nearby_elite_close && self.ai[idx].flee_ticks == 0 {
                    self.ai[idx].flee_ticks = 58;
                    self.ai[idx].blind_panic = false;
                    self.audio_queue.push_3d(pack_format::SoundId::GruntFlee, my_pos, 0.85);
                } else {
                    // Authentic Halo CE Covenant & Flood enemy-sighted battle cries!
                    match actor_kind {
                        ACTOR_ELITE => self.audio_queue.push_3d(pack_format::SoundId::EliteAlert, my_pos, 0.95),
                        ACTOR_GRUNT => self.audio_queue.push_3d(pack_format::SoundId::GruntAlert, my_pos, 0.88),
                        ACTOR_JACKAL => self.audio_queue.push_3d(pack_format::SoundId::JackalAlert, my_pos, 0.88),
                        ACTOR_FLOOD_COMBAT_HUMAN | ACTOR_FLOOD_COMBAT_ELITE => {
                            self.audio_queue.push_3d(pack_format::SoundId::FloodCombatAlert, my_pos, 0.96);
                        }
                        ACTOR_FLOOD_CARRIER => {
                            self.audio_queue.push_3d(pack_format::SoundId::FloodCarrierAlert, my_pos, 0.94);
                        }
                        ACTOR_FLOOD_INFECTION => {
                            self.audio_queue.push_3d(pack_format::SoundId::FloodInfectionMove, my_pos, 0.72);
                        }
                        _ => {}
                    }
                }
            } else if switched_tgt && !was_seen {
                let base_react = if is_mp_bot && ti == self.player_index {
                    match self.difficulty {
                        pack_format::campaign::Difficulty::Easy => 14u8,
                        pack_format::campaign::Difficulty::Normal => 5u8,
                        pack_format::campaign::Difficulty::Heroic => 3u8,
                        pack_format::campaign::Difficulty::Legendary => 2u8,
                    }
                } else {
                    match self.difficulty {
                        pack_format::campaign::Difficulty::Easy => 18u8,
                        pack_format::campaign::Difficulty::Normal => 13u8,
                        pack_format::campaign::Difficulty::Heroic => 7u8,
                        pack_format::campaign::Difficulty::Legendary => 3u8,
                    }
                };
                self.ai[idx].react_ticks = base_react + ((self.next_rand_u32() % 8) as u8);
            }
            self.ai[idx].target_idx = ti as i16;
            self.ai[idx].last_known_pos = tpos;
            self.ai[idx].alert_ticks = 240;
            // Squad alert (`ai_communication.c`)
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
                    self.ai[ai_i].lost_sight_ticks = 0;
                    if self.ai[ai_i].alert_ticks < 150 {
                        self.ai[ai_i].alert_ticks = 150;
                    }
                    self.ai[ai_i].target_idx = ti as i16;
                }
            }
        } else if let Some(hpos) = heard_pos {
            self.ai[idx].last_known_pos = hpos;
            self.ai[idx].lost_sight_ticks = 0;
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
                    if tb.active_camo_ticks > 0 && tb.fire_anim_ticks == 0 && tb.hit_flash_ticks == 0 {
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
        } else if !is_mp_bot && self.ai[idx].target_idx >= 0 {
            self.ai[idx].lost_sight_ticks = self.ai[idx].lost_sight_ticks.saturating_add(dt_scale);
            // OpenCE `action_search.c`: give up pursuit after ~9 s with no contact (unless scripted magic sight)
            if self.ai[idx].lost_sight_ticks > 270 && !has_magic_player && !has_magic_enc {
                self.ai[idx].target_idx = -1;
                self.ai[idx].alert_ticks = 0;
                self.ai[idx].lost_sight_ticks = 0;
            }
        }

        if self.ai[idx].target_idx >= 0 {
            let ti = self.ai[idx].target_idx as usize;
            if ti >= MAX_BIPEDS || !self.bipeds[ti].active || self.bipeds[ti].health <= 0.0 {
                self.ai[idx].target_idx = -1;
            } else {
                let tb = &self.bipeds[ti];
                if tb.active_camo_ticks > 0
                    && tb.fire_anim_ticks == 0
                    && tb.hit_flash_ticks == 0
                    && dist_sq_3(my_pos, tb.pos) > 2.2 * 2.2
                {
                    self.ai[idx].target_idx = -1;
                    self.ai[idx].seen_target = false;
                }
            }
        }

        // OpenCE `actor_perception.c:3389-3412` (`actor_emotion_update` perceived_danger):
        // Smooths threat intensity from damage, close proximity, and enemy reticle aimed directly at this actor!
        if !is_mp_bot && actor_kind != ACTOR_HUNTER {
            let mut inst_danger = 0.0f32;
            if self.bipeds[idx].hit_flash_ticks >= 10 {
                inst_danger = 2.0;
            } else if let Some((ti, dist, _)) = best_seen {
                if dist < 3.0 {
                    inst_danger = 1.8;
                } else {
                    let tb = &self.bipeds[ti];
                    let (tsy, tcy) = sim_sin_cos(tb.yaw);
                    let rx = my_pos[0] - tb.pos[0];
                    let ry = my_pos[1] - tb.pos[1];
                    let inv_r = 1.0 / sqrtf_approx(rx * rx + ry * ry + 1e-6);
                    let aim_dot = (rx * tcy + ry * tsy) * inv_r;
                    if aim_dot > 0.980 {
                        let tgt_shooting = tb.fire_anim_ticks > 0 || (ti == self.player_index && tb.fire_cooldown > 0);
                        let high_threat_aim = ti == self.player_index
                            && (tb.zoom_level > 0 || tb.plasma_charge > 0.45);
                        inst_danger = if tgt_shooting {
                            1.65
                        } else if high_threat_aim {
                            1.35
                        } else {
                            0.78
                        };
                    }
                }
            }
            let alpha = (0.04516f32 * (dt_scale as f32)).min(0.65);
            self.ai[idx].perceived_danger += (inst_danger - self.ai[idx].perceived_danger) * alpha;
        }

        // OpenCE `action_avoid.c`: detect landed enemy grenades (Hunters & Flood ignore grenades!)
        let mut danger_grenade: Option<[f32; 3]> = None;
        if actor_kind != ACTOR_HUNTER && !is_flood {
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
                if !is_mp_bot && actor_kind == ACTOR_GRUNT {
                    self.audio_queue.push_3d(pack_format::SoundId::GruntFlee, my_pos, 0.85);
                }
            }
        }

        // OpenCE attached-projectile reactions (`actor_type_*.c`): stuck Plasma Grenade or 3+ Needler crystals!
        let stuck_proj = self.bipeds[idx].stuck_needles >= 3
            || self.projectiles.iter().any(|p| p.active && p.stuck_biped == idx as i16);
        if actor_kind == ACTOR_HUNTER && !self.bipeds[idx].berserk {
            if recent_dead_hunter
                || my_health < self.bipeds[idx].max_health * 0.35
                || (stuck_proj && (self.next_rand_u32() % 100) < 70)
            {
                self.bipeds[idx].berserk = true;
                self.audio_queue.push_3d(pack_format::SoundId::HunterPain, my_pos, 1.0);
            }
        }
        if actor_kind == ACTOR_ELITE && !self.bipeds[idx].berserk {
            let close_enemy = best_seen.map_or(false, |(_, d, _)| d < 6.5);
            let low_body_berserk = my_health < self.bipeds[idx].max_health * 0.30 && my_shield <= 0.0;
            if stuck_proj {
                // Retail `elite minor/major`: `grenade_attached_chance = 0.30–0.45` -> berserk charge, else panic!
                if (self.next_rand_u32() % 100) < 40 {
                    self.bipeds[idx].berserk = true;
                    self.audio_queue.push_3d(pack_format::SoundId::EliteBerserk, my_pos, 0.98);
                } else if self.ai[idx].flee_ticks == 0 {
                    self.ai[idx].flee_ticks = 105;
                    self.ai[idx].blind_panic = true;
                    self.audio_queue.push_3d(pack_format::SoundId::ElitePain, my_pos, 0.95);
                }
            } else if low_body_berserk
                || (my_max_shield > 0.0 && my_shield <= 0.0 && close_enemy && self.bipeds[idx].shield_depleted_ticks > 36)
            {
                self.bipeds[idx].berserk = true;
                self.audio_queue.push_3d(pack_format::SoundId::EliteBerserk, my_pos, 0.98);
            }
        }
        // OpenCE `actor_type_grunt.c:66-71, 99-108`: Grunt panic on Elite death / stuck plasma / heavy wounds,
        // rallying back to combat if a living Elite closes within 6.5 wu (unless in blind panic),
        // OR cornered `unable_to_flee` desperation fight-back if pinned against a wall!
        if actor_kind == ACTOR_GRUNT {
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
        } else if stuck_proj && !is_mp_bot && actor_kind != ACTOR_HUNTER && actor_kind != ACTOR_ELITE && !is_flood {
            self.ai[idx].flee_ticks = 105;
            self.ai[idx].blind_panic = true;
        }

        // OpenCE `actions.c:4321-4401`: Reticle-aim / perceived-danger combat roll evade!
        if !is_mp_bot
            && actor_kind != ACTOR_HUNTER
            && !is_flood
            && !self.bipeds[idx].berserk
            && self.ai[idx].evade_ticks == 0
            && self.ai[idx].evade_cd == 0
        {
            let tough_luck = my_team == TEAM_COVENANT
                && self.firefight.has_skull(crate::firefight::FF_SKULL_TOUGH_LUCK);
            let mut ev_thresh = match actor_kind {
                ACTOR_ELITE => 1.18f32,  // Retail `elite`: agile sideways combat roll when aimed at or pressured!
                ACTOR_JACKAL => 1.48f32,
                ACTOR_MARINE | ACTOR_MARINE_UNARMORED | ACTOR_JOHNSON | ACTOR_CAPTAIN => 1.52f32,
                _ => 1.75f32,
            };
            if tough_luck {
                ev_thresh *= 0.65;
            }
            let elite_legacy_hit = actor_kind == ACTOR_ELITE && self.bipeds[idx].hit_flash_ticks >= 12;
            if self.ai[idx].perceived_danger > ev_thresh || elite_legacy_hit {
                self.ai[idx].evade_ticks = if actor_kind == ACTOR_ELITE { 18 } else { 14 };
                let base_cd = if actor_kind == ACTOR_ELITE { 92 } else { 85 };
                self.ai[idx].evade_cd = if tough_luck { (base_cd * 55) / 100 } else { base_cd };
                self.ai[idx].strafe_dir = -self.ai[idx].strafe_dir;
                self.ai[idx].perceived_danger = 0.0;
            }
        }

        let prev_behavior = self.ai[idx].behavior;
        let cornered_grunt = actor_kind == ACTOR_GRUNT
            && self.ai[idx].flee_ticks > 0
            && !self.ai[idx].blind_panic
            && self.ai[idx].stuck_ticks >= 8
            && best_seen.is_some();
        let marine_wounded_cover = !is_mp_bot
            && matches!(actor_kind, ACTOR_MARINE | ACTOR_MARINE_UNARMORED | ACTOR_CAPTAIN)
            && my_health < self.bipeds[idx].max_health * 0.35
            && best_seen.is_some();
        // OpenCE `actor_type_elite.c:104` & `actor_type_jackal.c:99`:
        // Elites duck-and-cover at <42% shield and STAY cowering behind cover until >=90% recharged!
        // Jackals cover/cower at <30% gauntlet shield until >=85% recharged (or flee if shattered at close range)!
        let cover_enter_frac = if actor_kind == ACTOR_ELITE { 0.42f32 } else if actor_kind == ACTOR_JACKAL { 0.30f32 } else { 0.26f32 };
        let cover_emerge_frac = if actor_kind == ACTOR_ELITE { 0.90f32 } else if actor_kind == ACTOR_JACKAL { 0.85f32 } else { 0.70f32 };
        let escort_defending_carrier = is_mp_bot
            && matches!(
                obj_plan.role,
                crate::objective::BotObjectiveRole::CtfEscortCarrier
                    | crate::objective::BotObjectiveRole::CtfDefendHome
            )
            && best_seen.is_some_and(|(ti, d, _)| {
                obj_plan.priority_enemy == Some(ti) && d <= 20.0 && (my_shield > 0.0 || my_health >= my_max_shield * 0.5)
            });
        let obj_skip_cover = (is_mp_bot
            && matches!(
                obj_plan.role,
                crate::objective::BotObjectiveRole::CtfCarryHome
                    | crate::objective::BotObjectiveRole::CtfReturnDropped
                    | crate::objective::BotObjectiveRole::KothHoldHill
                    | crate::objective::BotObjectiveRole::OddballHold
                    | crate::objective::BotObjectiveRole::OddballChase
            ))
            || escort_defending_carrier;
        let press_cqb_finish = obj_skip_cover
            || (actor_kind == ACTOR_SPARTAN_BOT
                && best_seen.map_or(false, |(ti, d, _)| {
                    d < 4.5 || (self.bipeds[ti].shield <= 8.0 && self.bipeds[ti].health < 55.0)
                }));

        let new_behavior = if self.bipeds[idx].retreating {
            AiBehavior::Flee
        } else if is_flood {
            // Authentic Halo CE `actor_type_flood.c` & `actor_type_carrier.c`:
            // Flood NEVER flee and NEVER take cover — relentless swarming aggression!
            if self.ai[idx].alert_ticks == 0 && self.ai[idx].target_idx < 0 {
                AiBehavior::Idle
            } else if best_seen.is_some() {
                AiBehavior::Attack
            } else {
                AiBehavior::MoveToFiringPos
            }
        } else if actor_kind == ACTOR_HUNTER {
            if self.ai[idx].alert_ticks == 0 && self.ai[idx].target_idx < 0 {
                AiBehavior::Idle
            } else if best_seen.is_some() || self.ai[idx].lunge_ticks > 0 || self.ai[idx].lunge_recover_ticks > 0 {
                AiBehavior::Attack
            } else {
                AiBehavior::MoveToFiringPos
            }
        } else if is_unarmed_crew && (self.ai[idx].alert_ticks > 0 || best_seen.is_some()) {
            AiBehavior::Flee
        } else if self.bipeds[idx].berserk && (best_seen.is_some() || self.ai[idx].target_idx >= 0) {
            AiBehavior::Attack
        } else if self.ai[idx].alert_ticks == 0 && self.ai[idx].target_idx < 0 && !is_mp_bot {
            AiBehavior::Idle
        } else if self.ai[idx].flee_ticks > 0 && !cornered_grunt {
            AiBehavior::Flee
        } else if actor_kind == ACTOR_JACKAL && my_shield <= 0.0 && best_seen.map_or(false, |(_, d, _)| d < 7.0) {
            AiBehavior::Flee
        } else if my_max_shield > 0.0 && !press_cqb_finish && my_shield < (my_max_shield * cover_enter_frac) {
            if prev_behavior != AiBehavior::TakeCover && (actor_kind == ACTOR_ELITE || actor_kind == ACTOR_SPARTAN_BOT) {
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
        } else if marine_wounded_cover && self.ai[idx].evade_ticks == 0 {
            AiBehavior::TakeCover
        } else if best_seen.is_some() {
            AiBehavior::Attack
        } else {
            AiBehavior::MoveToFiringPos
        };
        self.ai[idx].behavior = new_behavior;

        // OpenCE `actor_perception.c:3420-3530` (`_actor_definition_crouch_in_line_of_fire_bit`):
        // Friendly campaign Marines/Allies automatically crouch when standing directly in Master Chief's crosshair!
        let mut duck_for_player_lof = false;
        if !is_mp_bot && my_team == self.bipeds[self.player_index].team {
            let pb = &self.bipeds[self.player_index];
            if pb.active && pb.health > 0.0 {
                let (psy, pcy) = sim_sin_cos(pb.yaw);
                let rx = my_pos[0] - pb.pos[0];
                let ry = my_pos[1] - pb.pos[1];
                let d2 = rx * rx + ry * ry;
                if d2 > 0.5 && d2 < 6.5 * 6.5 {
                    let along = rx * pcy + ry * psy;
                    if along > 0.5 {
                        let perp = (rx * (-psy) + ry * pcy).abs();
                        if perp < 0.55 {
                            duck_for_player_lof = true;
                        }
                    }
                }
            }
        }

        // OpenCE crouch postures:
        // - Friendly Marines duck out of Chief's line of fire!
        // - Elites & Jackals crouch/cower during `TakeCover` until shields regenerate
        // - Jackals crouch behind their gauntlet shield while advancing/holding (standing slightly while firing/charging)
        // - Grunts crouch intermittently during steady mid-range bursts
        // - Hunters NEVER crouch to hide
        self.bipeds[idx].crouching = if actor_kind == ACTOR_HUNTER || is_flood {
            false
        } else if duck_for_player_lof {
            true
        } else if new_behavior == AiBehavior::TakeCover {
            self.ai[idx].evade_ticks == 0
        } else if actor_kind == ACTOR_JACKAL
            && new_behavior == AiBehavior::Attack
            && my_shield > 0.0
            && self.bipeds[idx].flinch_ticks == 0
            && self.ai[idx].charge_windup_ticks == 0
            && self.ai[idx].evade_ticks == 0
        {
            self.bipeds[idx].fire_anim_ticks == 0
        } else if actor_kind == ACTOR_GRUNT && new_behavior == AiBehavior::Attack {
            self.ai[idx].strafe_ticks > 16
        } else {
            false
        };

        // Authentic Halo CE target knowledge: campaign AI NEVER wallhack live target coords when LOS is broken!
        let target_pos = if let Some((_, _, live_pos)) = best_seen {
            live_pos
        } else if is_mp_bot && self.ai[idx].target_idx >= 0 {
            self.bipeds[self.ai[idx].target_idx as usize].pos
        } else {
            self.ai[idx].last_known_pos
        };

        // OpenCE `actor_type_elite.c` / `grunt` / `marine`: flush grenade when player hides behind cover!
        let is_cov_actor = is_covenant_actor(actor_kind);
        let flush_grens = if is_cov_actor { self.bipeds[idx].plasma_grenades } else { self.bipeds[idx].grenades };
        if !is_mp_bot
            && !is_unarmed_crew
            && !is_flood
            && best_seen.is_none()
            && self.ai[idx].target_idx >= 0
            && self.ai[idx].lost_sight_ticks >= 36
            && self.ai[idx].lost_sight_ticks <= 125
            && flush_grens > 0
            && self.ai[idx].grenade_cd == 0
            && !matches!(actor_kind, ACTOR_JACKAL | ACTOR_HUNTER)
            && matches!(new_behavior, AiBehavior::MoveToFiringPos | AiBehavior::Attack)
        {
            let lkp = self.ai[idx].last_known_pos;
            let fdx = lkp[0] - my_eye[0];
            let fdy = lkp[1] - my_eye[1];
            let fdz = (lkp[2] + 0.35) - my_eye[2];
            let fdist = sqrtf_approx(fdx * fdx + fdy * fdy + fdz * fdz);
            if fdist >= 3.2 && fdist <= 13.5 {
                let mut ally_near = false;
                for oi in 0..MAX_BIPEDS {
                    if oi != idx && self.bipeds[oi].active && self.bipeds[oi].health > 0.0 && self.bipeds[oi].team == my_team {
                        if dist_sq_3(self.bipeds[oi].pos, lkp) < 2.8 * 2.8 {
                            ally_near = true;
                            break;
                        }
                    }
                }
                if !ally_near {
                    let catch_skull = my_team == TEAM_COVENANT
                        && self.firefight.has_skull(crate::firefight::FF_SKULL_CATCH);
                    let mut flush_chance = match self.difficulty {
                        pack_format::campaign::Difficulty::Easy => 5u32,
                        pack_format::campaign::Difficulty::Normal => 10u32,
                        pack_format::campaign::Difficulty::Heroic => 26u32,
                        pack_format::campaign::Difficulty::Legendary => 40u32,
                    };
                    if catch_skull {
                        flush_chance = (flush_chance * 2).min(75);
                    }
                    if (self.next_rand_u32() % 100) < flush_chance {
                        if !catch_skull {
                            if is_cov_actor {
                                self.bipeds[idx].plasma_grenades = self.bipeds[idx].plasma_grenades.saturating_sub(1);
                            } else {
                                self.bipeds[idx].grenades = self.bipeds[idx].grenades.saturating_sub(1);
                            }
                        }
                        let base_gcd = match self.difficulty {
                            pack_format::campaign::Difficulty::Easy => 840,
                            pack_format::campaign::Difficulty::Normal => 680,
                            pack_format::campaign::Difficulty::Heroic => 420,
                            pack_format::campaign::Difficulty::Legendary => 280,
                        };
                        self.ai[idx].grenade_cd = if catch_skull { base_gcd / 2 } else { base_gcd };
                        let inv_d = 1.0 / fdist.max(0.1);
                        let speed = (fdist * 1.15).clamp(4.8, 8.6);
                        let gpos = [my_eye[0] + fdx * inv_d * 0.35, my_eye[1] + fdy * inv_d * 0.35, my_eye[2] + 0.12];
                        let gvel = [fdx * inv_d * speed, fdy * inv_d * speed, (fdz * inv_d * speed) + 2.05];
                        let gkind = if is_cov_actor || (my_team == TEAM_COVENANT && actor_kind != ACTOR_SPARTAN_BOT) {
                            ProjectileKind::PlasmaGrenade
                        } else {
                            ProjectileKind::FragGrenade
                        };
                        let _ = self.spawn_projectile(gkind, idx as u16, gpos, gvel, 70);
                        self.bipeds[idx].throw_anim_ticks = 15;
                        self.emit_sound(gpos, 10.0, my_team);
                        stats.grenades_thrown += 1;
                        self.bipeds[idx].yaw = lib_atan2(fdy, fdx);
                        return;
                    } else {
                        self.ai[idx].grenade_cd = 35;
                    }
                }
            }
        }

        // OpenCE Hunter Matador Shield-Bash Lunge & Post-Swing Exposed-Back Recovery (`actor_type_hunter.c`)!
        if actor_kind == ACTOR_HUNTER && !is_mp_bot {
            if self.ai[idx].lunge_recover_ticks > 0 {
                // Exposed orange back recovery pause: Hunter slows down facing its committed lunge direction!
                self.bipeds[idx].yaw = self.ai[idx].lunge_yaw;
                self.bipeds[idx].vel[0] *= 0.45;
                self.bipeds[idx].vel[1] *= 0.45;
                self.ai[idx].prev_pos = my_pos;
                return;
            }
            if self.ai[idx].lunge_ticks > 0 {
                self.ai[idx].lunge_ticks = self.ai[idx].lunge_ticks.saturating_sub(dt_u8);
                let ly = self.ai[idx].lunge_yaw;
                let (lsy, lcy) = sim_sin_cos(ly);
                self.bipeds[idx].yaw = ly;
                self.bipeds[idx].vel[0] = lcy * 3.65;
                self.bipeds[idx].vel[1] = lsy * 3.65;
                self.bipeds[idx].wake();
                let mut smashed = false;
                if self.ai[idx].melee_cd == 0 {
                    if let Some((ti, dist, _)) = best_seen {
                        let tpos = self.bipeds[ti].pos;
                        let rdx = tpos[0] - my_pos[0];
                        let rdy = tpos[1] - my_pos[1];
                        let rdz = tpos[2] - my_pos[2];
                        let inv_r = 1.0 / sqrtf_approx(rdx * rdx + rdy * rdy + 1e-4);
                        let front_dot = (rdx * lcy + rdy * lsy) * inv_r;
                        if dist <= 1.55 && rdz.abs() <= 1.15 && front_dot > 0.35 {
                            let dmg = if ti == self.player_index {
                                46.0 * self.enemy_damage_multiplier()
                            } else {
                                95.0
                            };
                            let ps = self.bipeds[ti].shield;
                            let ph = self.bipeds[ti].health;
                            self.bipeds[ti].apply_damage_ext(dmg, false);
                            self.bipeds[ti].vel[0] += lcy * 4.6;
                            self.bipeds[ti].vel[1] += lsy * 4.6;
                            self.bipeds[ti].vel[2] += 1.4;
                            self.bipeds[ti].wake();
                            if ti == self.player_index {
                                self.last_damage_dir = [-lcy, -lsy];
                                self.last_damage_ticks = 28;
                            } else {
                                self.notify_ai_damaged(ti, idx, dmg, ps);
                            }
                            self.emit_damage_audio(ti, ps, ph);
                            self.audio_queue.push_3d(pack_format::SoundId::MeleeImpact, self.bipeds[ti].eye_pos(), 1.0);
                            if ph > 0.0 && self.bipeds[ti].health <= 0.0 {
                                self.record_kill_and_blood(idx, ti, col);
                            }
                            self.bipeds[idx].fire_anim_ticks = 14;
                            self.ai[idx].melee_cd = 48;
                            self.ai[idx].lunge_ticks = 0;
                            self.ai[idx].lunge_recover_ticks = 28;
                            smashed = true;
                        }
                    }
                }
                if !smashed && self.ai[idx].lunge_ticks == 0 {
                    // Whiffed Matador lunge -> enter exposed-back recovery pause so player can 1-shot back weak-spot!
                    self.ai[idx].lunge_recover_ticks = 28;
                    self.ai[idx].melee_cd = 36;
                }
                self.ai[idx].prev_pos = my_pos;
                return;
            }
        }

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
                        // Smart fanned Marine escort spacing so allies don't clump onto Chief or jam doors!
                        let pb = &self.bipeds[self.player_index];
                        let (psy, pcy) = sim_sin_cos(pb.yaw);
                        let slot = (idx % 5) as f32 - 2.0; // -2, -1, 0, +1, +2
                        let rear = 3.2 + (idx % 2) as f32 * 1.1;
                        let side_off = slot * 1.35;
                        let escort_pt = [
                            pb.pos[0] - pcy * rear - psy * side_off,
                            pb.pos[1] - psy * rear + pcy * side_off,
                            pb.pos[2],
                        ];
                        if dist_sq_3(my_pos, escort_pt) > 1.8 * 1.8 && dist_sq_3(my_pos, pb.pos) > 2.6 * 2.6 {
                            Some(escort_pt)
                        } else {
                            self.bipeds[idx].vel[0] *= 0.5;
                            self.bipeds[idx].vel[1] *= 0.5;
                            return;
                        }
                    } else if self.ai[idx].fp_slice_count > 0 && my_team == TEAM_COVENANT && !is_mp_bot {
                        let ref_pt = self.bipeds[self.player_index].pos;
                        if dist_sq_3(my_pos, ref_pt) <= 45.0 * 45.0 {
                            if let Some(fp_idx) = self.pick_firing_pos(idx, ref_pt, firing_positions, false, col) {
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
                    // Non-blind fleeing actors prefer occluded cover positions when available
                    if !self.ai[idx].blind_panic && self.ai[idx].fp_slice_count > 0 {
                        if let Some(fp_idx) = self.pick_firing_pos(idx, target_pos, firing_positions, true, col) {
                            self.ai[idx].chosen_fp = fp_idx as i16;
                            Some(firing_positions[fp_idx].pos)
                        } else {
                            Some([my_pos[0] + (dx / d) * 4.5, my_pos[1] + (dy / d) * 4.5, my_pos[2]])
                        }
                    } else {
                        Some([my_pos[0] + (dx / d) * 4.5, my_pos[1] + (dy / d) * 4.5, my_pos[2]])
                    }
                }
                AiBehavior::TakeCover => {
                    if best_seen.is_none() && prev_behavior == AiBehavior::TakeCover {
                        // Already concealed behind cover -> stay crouched & still until shields recharge!
                        self.bipeds[idx].vel[0] *= 0.35;
                        self.bipeds[idx].vel[1] *= 0.35;
                        None
                    } else if let Some(fp_idx) = self.pick_firing_pos(idx, target_pos, firing_positions, true, col) {
                        self.ai[idx].chosen_fp = fp_idx as i16;
                        Some(firing_positions[fp_idx].pos)
                    } else if best_seen.is_none() {
                        self.bipeds[idx].vel[0] *= 0.35;
                        self.bipeds[idx].vel[1] *= 0.35;
                        None
                    } else if prev_behavior == AiBehavior::TakeCover && self.ai[idx].has_waypoint && ((self.tick_count as usize + idx) % 18) != 0 {
                        // Reuse cached cover destination between repath intervals (avoids 12 canyon raycasts/tick!)
                        Some(self.ai[idx].next_waypoint)
                    } else {
                        let dx = my_pos[0] - target_pos[0];
                        let dy = my_pos[1] - target_pos[1];
                        let base_ang = lib_atan2(dy, dx);
                        let t_eye = [target_pos[0], target_pos[1], target_pos[2] + 0.62];
                        let offsets: [f32; 3] = [0.0, 1.25, -1.25];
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
                                && crate::collision::check_wall_segment(my_pos, cand, los_col).is_none()
                                && raycast_blocked_world(c_eye, [cdx / cd, cdy / cd, cdz / cd], (cd - 0.3).max(0.1), los_col)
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
                        self.ai[idx].next_waypoint = best_cov;
                        self.ai[idx].has_waypoint = true;
                        Some(best_cov)
                    }
                }
                AiBehavior::MoveToFiringPos => {
                    if let Some(fp_idx) = self.pick_firing_pos(idx, target_pos, firing_positions, false, col) {
                        self.ai[idx].chosen_fp = fp_idx as i16;
                        Some(firing_positions[fp_idx].pos)
                    } else if is_mp_bot {
                        if obj_active {
                            // Dedicated CTF / KotH navigation: never detour chasing stale TDM last_known_pos!
                            self.ai[idx].alert_ticks = 0;
                            Some(obj_plan.goal)
                        } else {
                            let lkp = self.ai[idx].last_known_pos;
                            let lkp_valid = self.ai[idx].alert_ticks > 0
                                && dist_sq_3(my_pos, lkp) > 2.5 * 2.5
                                && dist_sq_3(lkp, self.ai[idx].home_pos) > 1.5 * 1.5
                                && (lkp[0].abs() + lkp[1].abs()) > 0.5;
                            if lkp_valid {
                                Some(lkp)
                            } else {
                                self.ai[idx].alert_ticks = 0;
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
                                        if oi == self.player_index {
                                            score_d2 *= 1.35;
                                        }
                                        if score_d2 < best_ed2 {
                                            best_ed2 = score_d2;
                                            let tight_indoor = matches!(
                                                self.script_vm.mission_id,
                                                pack_format::campaign::CHILL_OUT_MISSION_ID
                                                    | pack_format::campaign::BATTLE_CREEK_MISSION_ID
                                                    | pack_format::campaign::WIZARD_MISSION_ID
                                                    | pack_format::campaign::DAMNATION_MISSION_ID
                                            );
                                            let flank = if role == 1 && !tight_indoor { (self.ai[idx].strafe_dir as f32) * 4.0 } else { 0.0 };
                                            hunt_pt = Some([ob.pos[0] + flank, ob.pos[1] - flank * 0.6, ob.pos[2]]);
                                        }
                                    }
                                }
                                if let Some(hp) = hunt_pt {
                                    Some(hp)
                                } else if let Some(cp) = mp_control_point(self.script_vm.mission_id, self.ai[idx].patrol_wp) {
                                    // Arrival also requires being on the control point's floor (`|dz| < 0.9`):
                                    // a bot walking under a balcony/roof must not mark its upper-deck patrol point as visited.
                                    if dist_sq_3(my_pos, cp) < 3.5 * 3.5 && (my_pos[2] - cp[2]).abs() < 0.9 {
                                        self.ai[idx].patrol_wp = self.ai[idx].patrol_wp.wrapping_add(1 + (self.next_rand_u32() % 3) as u8);
                                    }
                                    mp_control_point(self.script_vm.mission_id, self.ai[idx].patrol_wp)
                                } else {
                                    Some(my_pos)
                                }
                            }
                        }
                    } else {
                        // Authentic OpenCE `action_search.c`: investigate `last_known_pos`, then pause & scan left/right!
                        let lkp = self.ai[idx].last_known_pos;
                        if dist_sq_3(my_pos, lkp) < 2.4 * 2.4 && self.ai[idx].lost_sight_ticks > 60 {
                            self.bipeds[idx].vel[0] *= 0.35;
                            self.bipeds[idx].vel[1] *= 0.35;
                            let scan_dir = sim_sin_cos((self.tick_count as f32) * 0.07 + (idx as f32)).0;
                            self.bipeds[idx].yaw = wrap_angle_pi(self.bipeds[idx].yaw + scan_dir * 0.04 * (dt_scale as f32));
                            None
                        } else {
                            Some(lkp)
                        }
                    }
                }
                AiBehavior::Attack => {
                    let dx = target_pos[0] - my_pos[0];
                    let dy = target_pos[1] - my_pos[1];
                    let dist = sqrtf_approx(dx * dx + dy * dy + 1e-4);
                    // OpenCE Hunter: slow deliberate forward advance (NEVER lateral strafe-dancing!), stops briefly while charging Fuel Rod!
                    if actor_kind == ACTOR_HUNTER && !is_mp_bot {
                        if self.ai[idx].charge_windup_ticks > 0 {
                            self.bipeds[idx].vel[0] *= 0.35;
                            self.bipeds[idx].vel[1] *= 0.35;
                            None
                        } else {
                            let nx = dx / dist;
                            let ny = dy / dist;
                            let push = if self.bipeds[idx].berserk { 1.48 } else { 1.0 };
                            Some([my_pos[0] + nx * push * 2.4, my_pos[1] + ny * push * 2.4, my_pos[2]])
                        }
                    } else if is_flood && !is_mp_bot {
                        // Authentic Halo CE Flood relentless rush + iconic high leaping melee lunges!
                        let nx = dx / dist;
                        let ny = dy / dist;
                        if self.ai[idx].strafe_ticks == 0 {
                            self.ai[idx].strafe_dir = -self.ai[idx].strafe_dir;
                            self.ai[idx].strafe_ticks = 14 + (self.next_rand_u32() % 20) as u8;
                        }
                        let side = self.ai[idx].strafe_dir as f32;
                        let dz_t = target_pos[2] - my_pos[2];
                        let want_yaw = lib_atan2(dy, dx);
                        let dyaw_l = wrap_angle_pi(want_yaw - self.bipeds[idx].yaw);
                        // Iconic Flood Combat Form parabolic melee lunge (escalated by `FRENZIED` skull in Round 2+!):
                        let flood_frenzied = self.firefight.is_flood_firefight()
                            && self.firefight.has_skull(crate::firefight::FF_SKULL_TOUGH_LUCK);
                        let (lmin, lmax, lvel, lvz, base_lchance) = if actor_kind == ACTOR_FLOOD_COMBAT_HUMAN {
                            (2.50f32, 5.00f32, 4.30f32, 3.85f32, 42u32)
                        } else {
                            (2.20f32, 4.60f32, 4.00f32, 3.70f32, 32u32)
                        };
                        let lchance = if flood_frenzied || self.ai[idx].flood_disarmed {
                            (base_lchance + 22).min(78)
                        } else {
                            base_lchance
                        };
                        if is_flood_combat_actor(actor_kind)
                            && self.bipeds[idx].on_ground
                            && self.ai[idx].jump_cd == 0
                            && dist >= lmin
                            && dist <= lmax
                            && dz_t.abs() <= 2.4
                            && dyaw_l.abs() < 0.78
                            && (self.next_rand_u32() % 100) < lchance
                        {
                            let probe = [my_pos[0] + nx * 2.0, my_pos[1] + ny * 2.0, my_pos[2]];
                            let path_clear = col.tris.is_empty()
                                || crate::collision::check_wall_segment(my_pos, probe, col.without_props()).is_none();
                            if path_clear {
                                let hspd = (dist * 1.05).clamp(lvel * 0.85, lvel * 1.10);
                                self.bipeds[idx].vel[0] = nx * hspd;
                                self.bipeds[idx].vel[1] = ny * hspd;
                                self.bipeds[idx].vel[2] = lvz;
                                self.bipeds[idx].on_ground = false;
                                self.bipeds[idx].dropship_safe_fall_ticks = 75;
                                self.ai[idx].flood_leap_ticks = 36; // 36..=31 LEAP_START -> 30..=1 LEAP_AIRBORNE/LEAP_MELEE
                                self.ai[idx].jump_cd = if flood_frenzied {
                                    72 + ((self.next_rand_u32() % 34) as u8)
                                } else {
                                    105 + ((self.next_rand_u32() % 50) as u8)
                                };
                                self.audio_queue.push_3d(pack_format::SoundId::FloodCombatLeap, my_pos, 0.96);
                            }
                        } else if actor_kind == ACTOR_FLOOD_INFECTION
                            && self.bipeds[idx].on_ground
                            && self.ai[idx].jump_cd == 0
                            && dist >= 1.00
                            && dist <= 3.60
                            && dz_t.abs() <= 1.6
                            && (self.next_rand_u32() % 100) < 70
                        {
                            let probe = [my_pos[0] + nx * 1.4, my_pos[1] + ny * 1.4, my_pos[2]];
                            let path_clear = col.tris.is_empty()
                                || crate::collision::check_wall_segment(my_pos, probe, col.without_props()).is_none();
                            if path_clear {
                                let hspd = (dist * 1.35).clamp(3.0, 4.6);
                                self.bipeds[idx].vel[0] = nx * hspd;
                                self.bipeds[idx].vel[1] = ny * hspd;
                                self.bipeds[idx].vel[2] = 2.65;
                                self.bipeds[idx].on_ground = false;
                                self.bipeds[idx].dropship_safe_fall_ticks = 45;
                                self.ai[idx].flood_leap_ticks = 22;
                                self.ai[idx].jump_cd = 24 + ((self.next_rand_u32() % 20) as u8);
                                self.audio_queue.push_3d(pack_format::SoundId::FloodInfectionMove, my_pos, 0.78);
                            }
                        }
                        let (push, strafe_w) = match actor_kind {
                            ACTOR_FLOOD_CARRIER => (1.00f32, 0.0f32),
                            ACTOR_FLOOD_INFECTION => (1.18f32, 0.34f32),
                            _ => (1.15f32, 0.24f32),
                        };
                        Some([
                            my_pos[0] + (nx * push - ny * side * strafe_w) * 2.4,
                            my_pos[1] + (ny * push + nx * side * strafe_w) * 2.4,
                            my_pos[2],
                        ])
                    } else {
                        let long_fp = if dist > 9.0 && self.ai[idx].fp_slice_count > 0 {
                            self.pick_firing_pos(idx, target_pos, firing_positions, false, col)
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
                            if is_mp_bot {
                                // Dedicated CTF & King of the Hill objective movement overrides!
                                use crate::objective::BotObjectiveRole;
                                if obj_plan.role == BotObjectiveRole::CtfCarryHome {
                                    // Carrying the flag: sprint straight home along navmesh (only step toward point-blank blockers < 1.35 wu to flag-bash!)
                                    if dist < 1.35 {
                                        Some(target_pos)
                                    } else {
                                        obj_commit_nav = true;
                                        Some(obj_plan.goal)
                                    }
                                } else if obj_plan.role == BotObjectiveRole::CtfReturnDropped {
                                    // Dropped friendly flag: touch-return takes priority while shooting threats on the run!
                                    obj_commit_nav = true;
                                    Some(obj_plan.goal)
                                } else if obj_plan.commit_to_goal
                                    && dist > 3.8
                                    && dist_sq_3(my_pos, obj_plan.goal) > 1.8 * 1.8
                                    && !(matches!(
                                        obj_plan.role,
                                        BotObjectiveRole::CtfEscortCarrier | BotObjectiveRole::CtfDefendHome
                                    ) && best_seen.is_some_and(|(ti, d, _)| {
                                        obj_plan.priority_enemy == Some(ti) && d <= 22.0
                                    }))
                                {
                                    // Pushing active KotH hill, rushing enemy flag, or catching up to vanguard/intercept point:
                                    // keep advancing along navmesh while engaging visible enemies (but STOP and fight full-on
                                    // whenever an escort/defender has visual contact on a carrier/base threat!).
                                    obj_commit_nav = true;
                                    Some(obj_plan.goal)
                                } else {
                                    // Preserved Modern FPS Utility-AI spacing for Multiplayer Spartan Bots!
                                    let role = idx % 3;
                                    let tgt_low_shield = best_seen.map_or(false, |(ti, _, _)| {
                                        (self.bipeds[ti].max_shield > 0.0 && self.bipeds[ti].shield <= 10.0)
                                            || self.bipeds[ti].health < 45.0
                                    });
                                    let (ideal_min, ideal_max) = match weapon_kind {
                                        6 => (9.0f32, 26.0f32),
                                        4 => (12.0f32, 34.0f32),
                                        1 => (5.5f32, 13.0f32),
                                        _ => match role {
                                            0 => (3.0f32, 7.5f32),
                                            1 => (4.0f32, 9.2f32),
                                            _ => (4.8f32, 10.5f32),
                                        },
                                    };
                                    let wants_melee_rush = self.ai[idx].melee_cd == 0
                                        && ((weapon_kind != 4 && (dist < 3.4 || (dist < 4.5 && tgt_low_shield)))
                                            || (weapon_kind == 4 && dist < 2.2));
                                    let (push, strafe_w) = if self.bipeds[idx].berserk {
                                        (1.25, 0.20)
                                    } else if wants_melee_rush {
                                        (1.18, 0.30)
                                    } else if self.ai[idx].evade_ticks > 0 {
                                        (-0.25, 1.15)
                                    } else if tgt_low_shield && weapon_kind != 4 && dist < 22.0 && (my_max_shield == 0.0 || my_shield >= my_max_shield * 0.20) {
                                        (0.95, 0.42)
                                    } else if dist > ideal_max + 6.0 {
                                        (0.85, if role == 1 { 0.72 } else { 0.52 })
                                    } else if dist > ideal_max {
                                        (0.58, if role == 1 { 0.88 } else { 0.72 })
                                    } else if dist < ideal_min {
                                        (-0.45, 0.92)
                                    } else {
                                        (if role == 0 { 0.16 } else { 0.0 }, if role == 1 { 1.05 } else { 0.95 })
                                    };
                                    if actor_kind == ACTOR_SPARTAN_BOT
                                        && weapon_kind != 4
                                        && self.bipeds[idx].on_ground
                                        && self.ai[idx].jump_cd == 0
                                        && dist > 3.5
                                        && dist < 16.0
                                        && (self.next_rand_u32() % 100) < 6
                                    {
                                        self.bipeds[idx].vel[2] = 3.25;
                                        self.bipeds[idx].on_ground = false;
                                        self.ai[idx].jump_cd = 95 + ((self.next_rand_u32() % 75) as u8);
                                    }
                                    self.update_mp_bot_duel_crouch(
                                        idx,
                                        actor_kind,
                                        weapon_kind,
                                        obj_plan.role != BotObjectiveRole::CtfCarryHome,
                                        dist,
                                    );
                                    let cand = [
                                        my_pos[0] + (nx * push - ny * side * strafe_w) * 2.4,
                                        my_pos[1] + (ny * push + nx * side * strafe_w) * 2.4,
                                        my_pos[2],
                                    ];
                                    // KotH Hold Anchor: stay inside the active hill polygon scoring points instead of strafing out!
                                    if obj_plan.role == BotObjectiveRole::KothHoldHill {
                                        let hill = self.mp_objective.active_hill(self.script_vm.mission_id);
                                        let probe = [
                                            my_pos[0] + (cand[0] - my_pos[0]) * 0.45,
                                            my_pos[1] + (cand[1] - my_pos[1]) * 0.45,
                                        ];
                                        if hill.contains_point_2d(probe[0], probe[1], -0.25) {
                                            Some(cand)
                                        } else {
                                            Some(obj_plan.goal)
                                        }
                                    } else {
                                        Some(cand)
                                    }
                                }
                            } else {
                                // Authentic Halo CE Campaign Species Combat Spacing (`a10`/`a30`/`b30` retail `actv`!)
                                // - ONLY Elites (berserk or <2.8 wu) melee-rush; Marines, Grunts, Jackals hold weapon range!
                                // - Grunts subtly stay grouped near living Elites; Jackals hold crouched shield lines!
                                let (ideal_min, ideal_max) = match actor_kind {
                                    ACTOR_GRUNT => (3.0f32, 6.0f32),
                                    ACTOR_JACKAL => (3.5f32, 7.5f32),
                                    ACTOR_ELITE => (4.2f32, 8.8f32),
                                    _ if weapon_kind == 4 => (11.0f32, 32.0f32), // Marine Sniper overwatch
                                    _ => (4.0f32, 9.2f32), // Marine / Sgt. Johnson / Keyes
                                };
                                let elite_melee_rush = actor_kind == ACTOR_ELITE
                                    && self.ai[idx].melee_cd == 0
                                    && (self.bipeds[idx].berserk || dist < 2.8);
                                let (mut push, strafe_w) = if elite_melee_rush {
                                    (1.22, 0.22)
                                } else if self.ai[idx].evade_ticks > 0 {
                                    (-0.20, 1.25)
                                } else if actor_kind == ACTOR_JACKAL && my_shield > 0.0 {
                                    if dist > ideal_max { (0.38, 0.68) } else if dist < ideal_min { (-0.32, 0.78) } else { (0.04, 0.65) }
                                } else if dist > ideal_max + 5.0 {
                                    (0.72, 0.48)
                                } else if dist > ideal_max {
                                    (0.45, 0.68)
                                } else if dist < ideal_min {
                                    // Grunts & Marines actively backpedal away from close rushers!
                                    (-0.55, 0.85)
                                } else {
                                    (0.0, if actor_kind == ACTOR_ELITE { 0.92 } else { 0.68 })
                                };
                                // Grunt squad cohesion: gently bias toward living nearby Elite leader!
                                let mut gx = (nx * push - ny * side * strafe_w) * 2.4;
                                let mut gy = (ny * push + nx * side * strafe_w) * 2.4;
                                if actor_kind == ACTOR_GRUNT {
                                    if let Some(ep) = nearby_elite_pos {
                                        let ex = ep[0] - my_pos[0];
                                        let ey = ep[1] - my_pos[1];
                                        let ed = sqrtf_approx(ex * ex + ey * ey + 1e-4);
                                        if ed > 4.2 {
                                            push += 0.15;
                                            let _ = push;
                                            gx += (ex / ed) * 0.85;
                                            gy += (ey / ed) * 0.85;
                                        }
                                    }
                                }
                                Some([my_pos[0] + gx, my_pos[1] + gy, my_pos[2]])
                            }
                        }
                    }
                }
            }
        };

        // --- Smart AI Warthog Tactics (Bug #4) & MP Gun/Equipment Pickups (Bug #9) ---
        let mut boarding_veh_idx: Option<usize> = None;
        let mut dodging_veh = false;
        let mut veh_dodge_spd_floor = 0.0f32;

        // 4A. Sharp incoming hostile Warthog/Ghost evasion: sprint/dive perpendicular into open space instead of getting splattered!
        let mut dodge_goal: Option<[f32; 3]> = None;
        for (vi, v) in self.vehicles.iter().enumerate() {
            if !v.active || matches!(v.kind, crate::vehicle::VehicleKind::Pelican | crate::vehicle::VehicleKind::CovenantDropship) {
                continue;
            }
            let drv = v.seats[0];
            if drv >= 0 && (drv as usize) < MAX_BIPEDS && self.bipeds[drv as usize].team == my_team {
                continue; // Allied vehicle won't splatter us
            }
            let vspd = sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
            if vspd < 1.5 {
                continue;
            }
            let rx = my_pos[0] - v.pos[0];
            let ry = my_pos[1] - v.pos[1];
            let rz = my_pos[2] - v.pos[2];
            let dist = sqrtf_approx(rx * rx + ry * ry);
            if dist < 0.3 || dist > 14.5 || rz.abs() > 2.4 {
                continue;
            }
            let vx_u = v.vel[0] / vspd;
            let vy_u = v.vel[1] / vspd;
            let fwd_proj = rx * vx_u + ry * vy_u;
            let lat_off = rx * (-vy_u) + ry * vx_u;
            if fwd_proj > -0.4 && lat_off.abs() < 3.10 {
                // Pick the open perpendicular escape lane (avoid dodging sideways into a rock/wall!)
                let mut side_sign = if lat_off >= 0.0 { 1.0f32 } else { -1.0f32 };
                if !col.tris.is_empty() && lat_off.abs() < 1.1 {
                    let cl_pos = crate::collision::raycast_world(my_eye, [-vy_u, vx_u, 0.0], 4.5, col).map_or(4.5, |h| h.t);
                    let cl_neg = crate::collision::raycast_world(my_eye, [vy_u, -vx_u, 0.0], 4.5, col).map_or(4.5, |h| h.t);
                    if cl_neg > cl_pos + 0.6 {
                        side_sign = -1.0;
                    } else if cl_pos > cl_neg + 0.6 {
                        side_sign = 1.0;
                    }
                }
                let dx_ev = -vy_u * side_sign;
                let dy_ev = vx_u * side_sign;
                dodge_goal = Some([my_pos[0] + dx_ev * 5.2, my_pos[1] + dy_ev * 5.2, my_pos[2]]);
                dodging_veh = true;
                self.bipeds[idx].crouching = false;
                self.ai[idx].evade_ticks = self.ai[idx].evade_ticks.max(15);
                if dist < 6.4 && self.bipeds[idx].on_ground && self.ai[idx].jump_cd == 0 {
                    if actor_kind == ACTOR_SPARTAN_BOT {
                        // MP Spartan bots can leap over oncoming vehicles
                        self.bipeds[idx].vel[0] = dx_ev * 3.6;
                        self.bipeds[idx].vel[1] = dy_ev * 3.6;
                        self.bipeds[idx].vel[2] = 3.25;
                        self.bipeds[idx].on_ground = false;
                        self.ai[idx].jump_cd = 42;
                        veh_dodge_spd_floor = 3.6;
                    } else if actor_kind == ACTOR_ELITE {
                        // Retail Halo CE (`actor_type_elite.c` / `actions.c`): crisp horizontal ground evade dive (NO vertical jump!)
                        self.bipeds[idx].vel[0] = dx_ev * 4.2;
                        self.bipeds[idx].vel[1] = dy_ev * 4.2;
                        self.ai[idx].evade_ticks = self.ai[idx].evade_ticks.max(18);
                        self.ai[idx].jump_cd = 42;
                        veh_dodge_spd_floor = 4.2;
                    } else {
                        // Retail Halo CE: Grunts, Jackals, Marines, Crewmen, and Hunters scramble sideways on the ground (NO vertical jump!)
                        self.bipeds[idx].vel[0] = dx_ev * 3.0;
                        self.bipeds[idx].vel[1] = dy_ev * 3.0;
                        self.ai[idx].jump_cd = 42;
                        veh_dodge_spd_floor = 3.0;
                    }
                }
                // If carrying a grenade and hostile Warthog is charging within 10 wu, hurl a grenade at it!
                let veh_avail_grens = if is_cov_actor { self.bipeds[idx].plasma_grenades } else { self.bipeds[idx].grenades };
                if veh_avail_grens > 0 && self.ai[idx].grenade_cd == 0 && dist > 2.4 && dist < 10.0 && !is_unarmed_crew {
                    let g_dir = [-rx / dist, -ry / dist, 0.22f32];
                    let gpos = [my_eye[0] + g_dir[0] * 0.35, my_eye[1] + g_dir[1] * 0.35, my_eye[2]];
                    let gvel = [g_dir[0] * 8.2 + v.vel[0] * 0.25, g_dir[1] * 8.2 + v.vel[1] * 0.25, 2.2];
                    let gkind = if is_cov_actor || (my_team == TEAM_COVENANT && actor_kind != ACTOR_SPARTAN_BOT && !is_mp_bot) {
                        self.bipeds[idx].plasma_grenades = self.bipeds[idx].plasma_grenades.saturating_sub(1);
                        ProjectileKind::PlasmaGrenade
                    } else {
                        self.bipeds[idx].grenades = self.bipeds[idx].grenades.saturating_sub(1);
                        ProjectileKind::FragGrenade
                    };
                    let _ = self.spawn_projectile(gkind, idx as u16, gpos, gvel, 110);
                    self.bipeds[idx].throw_anim_ticks = 15;
                    self.ai[idx].grenade_cd = 110;
                    stats.grenades_thrown += 1;
                }
                let _ = vi;
                break;
            }
        }

        // 4B. Proactive teammate Warthog boarding ONLY for PLAYER-driven Warthogs!
        //     MP bots never magnet-sprint to steal parked Warthogs or swarm AI-driven Warthogs.
        let mut hog_board_goal: Option<[f32; 3]> = None;
        if !dodging_veh && !is_unarmed_crew && self.biped_vehicle(idx).is_none() {
            let mut best_board: Option<(usize, f32, [f32; 3])> = None;
            for (vi, v) in self.vehicles.iter().enumerate() {
                if !v.active || v.kind != crate::vehicle::VehicleKind::Warthog || v.health < 110.0 {
                    continue;
                }
                let drv = v.seats[0];
                if drv == self.player_index as i16 && self.bipeds[drv as usize].team == my_team {
                    let dx = v.pos[0] - my_pos[0];
                    let dy = v.pos[1] - my_pos[1];
                    let dz = v.pos[2] - my_pos[2];
                    let d2 = dx * dx + dy * dy + dz * dz;
                    if (v.seats[1] < 0 || v.seats[2] < 0) && d2 < 14.0 * 14.0 {
                        if best_board.map_or(true, |(_, bd, _)| d2 < bd) {
                            best_board = Some((vi, d2, v.pos));
                        }
                    }
                }
            }
            if let Some((vi, _, vp)) = best_board {
                boarding_veh_idx = Some(vi);
                hog_board_goal = Some(vp);
            }
        }

        // 9. MP Bot floor weapon & equipment pickups (Rocket Launcher, Sniper, Plasma Rifle, Needler, Overshield, Health)!
        let mut pickup_goal: Option<[f32; 3]> = None;
        let obj_no_detour = is_mp_bot
            && matches!(
                obj_plan.role,
                crate::objective::BotObjectiveRole::CtfCarryHome
                    | crate::objective::BotObjectiveRole::CtfReturnDropped
                    | crate::objective::BotObjectiveRole::KothHoldHill
                    | crate::objective::BotObjectiveRole::OddballHold
                    | crate::objective::BotObjectiveRole::OddballChase
            );
        if obj_no_detour {
            boarding_veh_idx = None;
            hog_board_goal = None;
        }
        if is_mp_bot && !obj_no_detour && !dodging_veh && boarding_veh_idx.is_none() && self.biped_vehicle(idx).is_none() {
            let cur_tier = mp_weapon_tier(weapon_kind);
            let mut best_seek: Option<(usize, f32, u8)> = None;
            let mut grab_idx: Option<usize> = None;
            for pi_idx in 0..crate::props::MAX_PICKUPS {
                let pk = self.pickups[pi_idx];
                if !pk.active || pk.respawn_ticks > 0 {
                    continue;
                }
                let dz = pk.pos[2] - my_pos[2];
                let is_chill_pk = matches!(
                    self.script_vm.mission_id,
                    pack_format::campaign::CHILL_OUT_MISSION_ID
                        | pack_format::campaign::WIZARD_MISSION_ID
                        | pack_format::campaign::DAMNATION_MISSION_ID
                );
                let max_pk_dz = if is_chill_pk { 0.55 } else { 1.8 };
                if dz.abs() > max_pk_dz {
                    continue;
                }
                let dx = pk.pos[0] - my_pos[0];
                let dy = pk.pos[1] - my_pos[1];
                let d2 = dx * dx + dy * dy;
                let escort_busy = matches!(
                    obj_plan.role,
                    crate::objective::BotObjectiveRole::CtfEscortCarrier
                        | crate::objective::BotObjectiveRole::CtfDefendHome
                ) && obj_plan.priority_enemy.is_some();
                let max_pk_d2 = if obj_plan.commit_to_goal || escort_busy {
                    3.2 * 3.2 // Only grab powerups right along our objective/support route!
                } else if is_chill_pk {
                    5.5 * 5.5
                } else {
                    11.0 * 11.0
                };
                if d2 > max_pk_d2 {
                    continue;
                }
                let want_prio: u8 = if pk.is_weapon {
                    let pt = mp_weapon_tier(pk.subtype);
                    if pt > cur_tier { pt } else { 0 }
                } else if pk.subtype == 1 && my_shield <= my_max_shield + 1.0 {
                    5 // Overshield!
                } else if pk.subtype == 0 && my_health < 55.0 {
                    4 // Health Pack when wounded!
                } else {
                    0
                };
                if want_prio == 0 {
                    continue;
                }
                if d2 <= 1.45 * 1.45 {
                    grab_idx = Some(pi_idx);
                    break;
                }
                if best_seek.map_or(true, |(_, bd2, bp)| want_prio > bp || (want_prio == bp && d2 < bd2)) {
                    best_seek = Some((pi_idx, d2, want_prio));
                }
            }
            if let Some(gi) = grab_idx {
                let pk = self.pickups[gi];
                if pk.is_weapon {
                    let new_wk = pk.subtype.min(7);
                    // Preserve a usable non-power sidearm in weapons[1] so the bot falls back cleanly when
                    // a power weapon (Rocket Launcher, Sniper, Shotgun) runs out of finite ammo!
                    let prev_w0 = self.bipeds[idx].weapons[0];
                    if matches!(prev_w0.kind, crate::WeaponKind::AssaultRifle | crate::WeaponKind::Pistol)
                        && (prev_w0.mag_ammo > 0 || prev_w0.reserve_ammo > 0)
                    {
                        self.bipeds[idx].weapons[1] = prev_w0;
                    }
                    self.ai[idx].weapon_kind = new_wk;
                    let mut slot = default_mp_bot_slot(new_wk);
                    if pk.ammo_loaded > 0 || pk.ammo_reserve > 0 {
                        slot.mag_ammo = pk.ammo_loaded;
                        slot.reserve_ammo = pk.ammo_reserve;
                    }
                    self.bipeds[idx].weapons[0] = slot;
                    self.bipeds[idx].active_weapon = 0;
                    self.ai[idx].burst_rem = 0;
                    self.audio_queue.push_3d(pack_format::SoundId::AssaultRifleReady, pk.pos, 0.55);
                } else if pk.subtype == 1 {
                    self.bipeds[idx].shield = (my_max_shield * 2.0).max(150.0);
                    self.audio_queue.push_3d(pack_format::SoundId::OvershieldPickup, pk.pos, 0.72);
                } else if pk.subtype == 0 {
                    self.bipeds[idx].health = self.bipeds[idx].max_health;
                    self.audio_queue.push_3d(pack_format::SoundId::HealthPackPickup, pk.pos, 0.72);
                }
                if pk.is_dynamic_drop {
                    self.pickups[gi].active = false;
                } else {
                    self.pickups[gi].respawn_ticks = Self::mp_pickup_respawn_ticks(pk.is_weapon, pk.subtype);
                }
            } else if let Some((si, _, _)) = best_seek {
                let enemy_very_close = best_seen.map_or(false, |(_, ed, _)| ed < 5.5);
                if !enemy_very_close {
                    pickup_goal = Some(self.pickups[si].pos);
                }
            }
        }

        let goal_pos = if let Some(dg) = dodge_goal {
            Some(dg)
        } else if let Some(hg) = hog_board_goal {
            Some(hg)
        } else if let Some(pg) = pickup_goal {
            Some(pg)
        } else {
            goal_pos
        };

        // A path to the player directly above us can terminate under the deck.
        // Route to a walkable firing position instead. Keep higher-priority evasions.
        let fort = self.firefight.coop_online && is_cov_actor
            && self.ai[idx].target_idx >= 0 && target_pos[2] > my_pos[2] + 1.5
            && danger_grenade.is_none() && dodge_goal.is_none() && !dodging_veh;
        let approach = if fort && firing_positions.is_empty() {
            if (self.tick_count as usize + idx * 7) % 30 == 0 {
                self.ai[idx].chosen_fp = fort_firing_position(my_pos, target_pos, nav_nodes, col)
                    .and_then(|n| i16::try_from(n).ok()).unwrap_or(-1);
                self.ai[idx].repath_cd = 0;
            }
            nav_nodes.get(self.ai[idx].chosen_fp as usize).map(|n| n.centroid)
        } else {
            None
        };
        if let Some(gp) = approach.or(goal_pos) {
            let mut nav_node = self.ai[idx].nav_node;
            let use_nav = (approach.is_some() || new_behavior != AiBehavior::Attack || obj_commit_nav)
                && danger_grenade.is_none()
                && !dodging_veh
                && (dist_sq_3(my_pos, gp) > 2.5 * 2.5 || (my_pos[2] - gp[2]).abs() > 0.95)
                && !nav_nodes.is_empty();
            // For non-MP Campaign/Covenant AI when navmesh routing isn't active (e.g. close combat or no navmesh),
            // honor the raycast-verified horizontal escape waypoint (`repath_cd > 12`) so they steer cleanly
            // around walls on the ground instead of immediately snapping back into the obstacle.
            let active_escape_wp = !is_mp_bot
                && !use_nav
                && !dodging_veh
                && danger_grenade.is_none()
                && self.ai[idx].repath_cd > 12
                && self.ai[idx].has_waypoint
                && dist_sq_3(my_pos, self.ai[idx].next_waypoint) > 0.55 * 0.55;
            let (waypoint, steer_override, set_waypoint) = if active_escape_wp {
                let ep = self.ai[idx].next_waypoint;
                (ep, ep, true)
            } else if use_nav {
                let reached_cached = !self.ai[idx].has_waypoint
                    || dist_sq_3(my_pos, self.ai[idx].next_waypoint) < 1.1 * 1.1
                    || dist_sq_3(my_pos, self.ai[idx].next_waypoint) > 45.0 * 45.0;
                let staggered_slot = ((self.tick_count as usize + idx * 7) % 16) == 0;
                let stuck_repath = self.ai[idx].stuck_ticks >= 12
                    && (self.ai[idx].stuck_ticks % 16) == 12;
                let initial_slot = !self.ai[idx].has_waypoint;
                let want_repath = !scheduler_enabled
                    || (self.ai[idx].has_waypoint && reached_cached)
                    || new_behavior != prev_behavior
                    || stuck_repath
                    || staggered_slot
                    || initial_slot;
                let can_repath = !scheduler_enabled
                    || (*astar_budget > 0 && (self.ai[idx].repath_cd == 0 || (stuck_repath && self.ai[idx].repath_cd <= 4)));
                if want_repath && can_repath {
                    if scheduler_enabled {
                        *astar_budget -= 1;
                    }
                    if stuck_repath {
                        nav_node = -1;
                    }
                    let tps = &self.teleporters[..(self.teleporter_count as usize).min(crate::MAX_TELEPORTERS)];
                    let wp = compute_nav_waypoint_ex(my_pos, gp, nav_nodes, &self.machines, tps, &mut nav_node, col, !stuck_repath);
                    let wp_d2 = dist_sq_3(my_pos, wp);
                    self.ai[idx].repath_cd = if wp_d2 < 0.95 * 0.95 { 12 } else { 8 };
                    (wp, wp, true)
                } else if self.ai[idx].has_waypoint {
                    let cached = self.ai[idx].next_waypoint;
                    // Only cut straight to the goal on the final approach: with the goal still far away, a mid-route
                    // waypoint (e.g. a ramp-mouth portal bend) must keep steering until the next repath hands over.
                    let steer = if dist_sq_3(my_pos, cached) < 0.6 * 0.6 && dist_sq_3(my_pos, gp) < 4.5 * 4.5 {
                        gp
                    } else {
                        cached
                    };
                    (cached, steer, true)
                } else {
                    (gp, gp, false)
                }
            } else if self.script_vm.mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
                let effective_goal = if let Some((_ti, _d, tpos)) = best_seen {
                    let me_in_red = my_pos[0] > 20.8 && my_pos[1] >= 9.5 && my_pos[1] <= 17.9;
                    let me_in_blue = my_pos[0] < 6.9 && my_pos[1] >= 9.5 && my_pos[1] <= 17.9;
                    if (me_in_red && tpos[0] < 20.5) || (me_in_blue && tpos[0] > 7.5) {
                        tpos
                    } else {
                        gp
                    }
                } else {
                    gp
                };
                let wp = route_battlecreek_waypoint(my_pos, effective_goal);
                (wp, wp, true)
            } else {
                (gp, gp, true)
            };
            self.ai[idx].nav_node = nav_node;
            self.ai[idx].next_waypoint = waypoint;
            self.ai[idx].has_waypoint = set_waypoint;

            let mut dx = steer_override[0] - my_pos[0];
            let mut dy = steer_override[1] - my_pos[1];
            let d = sqrtf_approx(dx * dx + dy * dy);
            let mut spd = actor_move_speed_wu(actor_kind, new_behavior, self.ai[idx].evade_ticks > 0);
            if actor_kind == ACTOR_HUNTER && self.bipeds[idx].berserk {
                spd *= 1.45;
            }
            if dodging_veh {
                spd *= 1.38;
                if actor_kind == ACTOR_ELITE {
                    spd = spd.max(4.2);
                } else if actor_kind != ACTOR_HUNTER {
                    spd = spd.max(3.0);
                }
            }
            if veh_dodge_spd_floor > 0.0 {
                spd = spd.max(veh_dodge_spd_floor);
            }

            if d > 0.2 {
                let mut sep_x = 0.0f32;
                let mut sep_y = 0.0f32;
                for (vi, v) in self.vehicles.iter().enumerate() {
                    if !v.active || boarding_veh_idx == Some(vi) {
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
                let friendly_carrier_idx: Option<usize> = if is_mp_bot
                    && self.mp_config.mode == pack_format::campaign::MpMode::CaptureTheFlag
                {
                    let eflag = self.mp_objective.flags[1 - (my_team as usize).min(1)];
                    if eflag.state == halo_net::play::objective::FLAG_CARRIED
                        && (eflag.carrier as usize) < MAX_BIPEDS
                        && eflag.carrier as usize != idx
                    {
                        Some(eflag.carrier as usize)
                    } else {
                        None
                    }
                } else {
                    None
                };
                for oi in 0..MAX_BIPEDS {
                    if oi == idx || !self.bipeds[oi].active || self.bipeds[oi].health <= 0.0 {
                        continue;
                    }
                    // Never shove teammates/enemies across completely different vertical floors (e.g. Chill Out 3-tier balconies)!
                    if (my_pos[2] - self.bipeds[oi].pos[2]).abs() > 1.35 {
                        continue;
                    }
                    let ox = my_pos[0] - self.bipeds[oi].pos[0];
                    let oy = my_pos[1] - self.bipeds[oi].pos[1];
                    let od2 = ox * ox + oy * oy;
                    let in_bc_choke = self.script_vm.mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID
                        && (my_pos[0] > 19.0 || my_pos[0] < 9.0);
                    let is_chill_out = matches!(
                        self.script_vm.mission_id,
                        pack_format::campaign::CHILL_OUT_MISSION_ID
                            | pack_format::campaign::WIZARD_MISSION_ID
                            | pack_format::campaign::DAMNATION_MISSION_ID
                    );
                    let is_friendly_carrier = friendly_carrier_idx == Some(oi);
                    let (sep_r, sep_w) = if is_friendly_carrier && !best_seen.is_some_and(|(_, ed, _)| ed < 3.2) {
                        // Personal-space right-of-way for our CTF flag carrier so teammates never body-block doors or crowd heels!
                        if in_bc_choke || is_chill_out { (1.85f32, 1.20f32) } else { (2.75f32, 1.55f32) }
                    } else if in_bc_choke {
                        // Tight corridor/doorway spacing so teammates file smoothly through Battle Creek base entrances!
                        (0.55f32, 0.28f32)
                    } else if is_chill_out && self.bipeds[oi].team == my_team && is_mp_bot {
                        // Tight multi-tier indoor corridor spacing so Chill Out teammates never shove each other into walls!
                        (1.05f32, 0.55f32)
                    } else if self.bipeds[oi].team == my_team && is_mp_bot {
                        (2.25f32, 1.35f32)
                    } else {
                        (0.95f32, 1.35f32)
                    };
                    if od2 > 1e-4 && od2 < sep_r * sep_r {
                        let od = sqrtf_approx(od2);
                        let push = (sep_r - od) / sep_r;
                        sep_x += (ox / od) * push * sep_w;
                        sep_y += (oy / od) * push * sep_w;
                        // Slide laterally out of the carrier's forward path so they sprint past unimpeded!
                        if is_friendly_carrier && !in_bc_choke {
                            let cvel = self.bipeds[oi].vel;
                            let cv_len = sqrtf_approx(cvel[0] * cvel[0] + cvel[1] * cvel[1]);
                            if cv_len > 0.45 {
                                let (fx, fy) = (cvel[0] / cv_len, cvel[1] / cv_len);
                                let side_dot = ox * (-fy) + oy * fx;
                                let sgn = if side_dot >= 0.0 { 1.0f32 } else { -1.0f32 };
                                sep_x += (-fy) * sgn * push * 0.85;
                                sep_y += fx * sgn * push * 0.85;
                            }
                        }
                    }
                }
                dx = dx / d + sep_x;
                dy = dy / d + sep_y;

                let prev_stuck = self.ai[idx].stuck_ticks;
                let moved_sq = dist_sq_3(my_pos, self.ai[idx].prev_pos);
                if moved_sq < 0.0018 {
                    self.ai[idx].stuck_ticks = self.ai[idx].stuck_ticks.saturating_add(dt_u8);
                } else {
                    self.ai[idx].stuck_ticks = 0;
                }
                // Net-progress stuck detector: catches bots sliding along railings at >0.045 wu/tick
                // or ping-ponging between two adjacent nav nodes (e.g. Damnation bridge & ramps!).
                // Skip inside Battle Creek's narrow base portal queues where teammates intentionally yield single-file.
                let in_bc_portal_queue = self.script_vm.mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID
                    && (my_pos[0] > 19.0 || my_pos[0] < 9.0);
                let prog_d2 = dist_sq_3(my_pos, self.ai[idx].progress_pos);
                if in_bc_portal_queue || prog_d2 >= 0.95 * 0.95 {
                    self.ai[idx].progress_pos = my_pos;
                    self.ai[idx].progress_ticks = 0;
                } else {
                    self.ai[idx].progress_ticks = self.ai[idx].progress_ticks.saturating_add(dt_u8);
                    if self.ai[idx].progress_ticks >= 42 {
                        self.ai[idx].progress_pos = my_pos;
                        self.ai[idx].progress_ticks = 0;
                        self.ai[idx].strafe_dir = -self.ai[idx].strafe_dir;
                        if is_mp_bot {
                            self.ai[idx].patrol_wp = self.ai[idx].patrol_wp.wrapping_add(2);
                            if new_behavior == AiBehavior::MoveToFiringPos
                                && best_seen.is_none()
                                && self.ai[idx].target_idx >= 0
                            {
                                self.ai[idx].alert_ticks = 0;
                                self.ai[idx].target_idx = -1;
                            }
                        }
                        self.ai[idx].nav_node = -1;
                        self.ai[idx].stuck_ticks = self.ai[idx].stuck_ticks.max(18);
                        // Pick a raycast-verified open escape waypoint so the bot clears bridge railings
                        // or nav-node ping-pong loops instead of immediately snapping back onto the same edge.
                        let bsp_only = col.without_props();
                        let start_idx = ((self.ai[idx].patrol_wp as usize) + idx) % 8;
                        let mut escaped = None;
                        if !col.tris.is_empty() {
                            const DIRS: [[f32; 2]; 8] = [
                                [1.0, 0.0], [0.707, 0.707], [0.0, 1.0], [-0.707, 0.707],
                                [-1.0, 0.0], [-0.707, -0.707], [0.0, -1.0], [0.707, -0.707],
                            ];
                            'search: for &dist in &[2.4f32, 1.4f32] {
                                for k in 0..8 {
                                    let d = DIRS[(start_idx + k) % 8];
                                    let cand = [my_pos[0] + d[0] * dist, my_pos[1] + d[1] * dist, my_pos[2]];
                                    if crate::collision::check_wall_segment(my_pos, cand, bsp_only).is_none()
                                        && crate::collision::raycast_world(
                                            [cand[0], cand[1], cand[2] + 1.2],
                                            [0.0, 0.0, -1.0],
                                            3.5,
                                            bsp_only,
                                        )
                                        .is_some()
                                    {
                                        escaped = Some(cand);
                                        break 'search;
                                    }
                                }
                            }
                        }
                        if let Some(ep) = escaped {
                            self.ai[idx].next_waypoint = ep;
                            self.ai[idx].has_waypoint = true;
                            self.ai[idx].repath_cd = 28;
                            self.ai[idx].stuck_ticks = 0;
                            dx = ep[0] - my_pos[0];
                            dy = ep[1] - my_pos[1];
                        } else {
                            self.ai[idx].has_waypoint = false;
                        }
                        // Retail Halo CE (`actor_moving.c`): Covenant & Campaign AI NEVER vertical-jump
                        // when stuck; only MP Spartan bots hop over curbs/rails.
                        if actor_kind == ACTOR_SPARTAN_BOT && self.bipeds[idx].on_ground {
                            self.bipeds[idx].vel[2] = 2.65;
                            self.bipeds[idx].on_ground = false;
                        }
                    }
                }
                let in_bc_door_zone = self.script_vm.mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID
                    && my_pos[2] >= -0.75
                    && my_pos[1] >= 12.6
                    && my_pos[1] <= 14.9
                    && ((my_pos[0] >= 20.7 && my_pos[0] <= 22.7) || (my_pos[0] >= 5.4 && my_pos[0] <= 7.1));
                let in_bc_door_tunnel = in_bc_door_zone
                    && self.ai[idx].stuck_ticks < 24
                    && my_pos[1] >= 13.2
                    && my_pos[1] <= 14.35
                    && ((my_pos[0] >= 20.7 && my_pos[0] <= 22.25) || (my_pos[0] >= 5.85 && my_pos[0] <= 7.0));
                // Single-file doorway traffic yield: if another teammate is already inside/closer to the
                // doorway center `[door_x, door_y]` (with deterministic `oi < idx` tie-breaker!), briefly hold
                // back along the hallway so teammates file smoothly one-by-one instead of deadlocking head-on!
                let mut yield_for_door = false;
                if in_bc_door_zone {
                    let (door_x, door_y) = if my_pos[0] > 14.0 { (21.55f32, 13.75f32) } else { (6.50f32, 13.79f32) };
                    let my_d2 = (my_pos[0] - door_x) * (my_pos[0] - door_x) + (my_pos[1] - door_y) * (my_pos[1] - door_y);
                    for oi in 0..MAX_BIPEDS {
                        if oi == idx || !self.bipeds[oi].active || self.bipeds[oi].health <= 0.0 {
                            continue;
                        }
                        let op = self.bipeds[oi].pos;
                        let sep2 = (op[0] - my_pos[0]) * (op[0] - my_pos[0]) + (op[1] - my_pos[1]) * (op[1] - my_pos[1]);
                        if sep2 < 0.90 * 0.90 || (friendly_carrier_idx == Some(oi) && sep2 < 1.85 * 1.85) {
                            let od2 = (op[0] - door_x) * (op[0] - door_x) + (op[1] - door_y) * (op[1] - door_y);
                            if friendly_carrier_idx == Some(oi)
                                || od2 + 0.02 < my_d2
                                || ((od2 - my_d2).abs() <= 0.02 && oi < idx)
                            {
                                yield_for_door = true;
                                break;
                            }
                        }
                    }
                }
                if yield_for_door {
                    // Step slightly aside / wait 1 beat while the leading teammate clears the doorway
                    let door_y = if my_pos[0] > 14.0 { 13.75f32 } else { 13.79f32 };
                    dx = 0.0;
                    dy = if my_pos[1] >= door_y { 0.45 } else { -0.45 };
                    spd *= 0.35;
                } else if in_bc_door_tunnel {
                    // Inside the narrow Battle Creek trapezoidal base doorway: lock onto exact doorway centerline!
                    let door_y = if my_pos[0] > 14.0 { 13.75 } else { 13.79 };
                    let y_err = door_y - my_pos[1];
                    let out_x = if my_pos[0] > 14.0 { -1.0f32 } else { 1.0f32 };
                    let want_x = if (waypoint[0] - my_pos[0]).abs() > 0.15 {
                        if waypoint[0] < my_pos[0] { -1.0 } else { 1.0 }
                    } else {
                        out_x
                    };
                    dx = if y_err.abs() > 0.05 { want_x * 0.20 } else { want_x };
                    dy = (y_err * 9.0).clamp(-1.8, 1.8);
                } else if self.ai[idx].stuck_ticks >= 6 {
                    let st = self.ai[idx].stuck_ticks;
                    let crossed_6 = prev_stuck < 6 && st >= 6;
                    let crossed_18 = prev_stuck < 18 && st >= 18;
                    if crossed_6 || crossed_18 {
                        self.ai[idx].strafe_dir = -self.ai[idx].strafe_dir;
                        if crossed_18 {
                            if is_mp_bot {
                                self.ai[idx].patrol_wp = self.ai[idx].patrol_wp.wrapping_add(1);
                                if new_behavior == AiBehavior::MoveToFiringPos
                                    && best_seen.is_none()
                                    && self.ai[idx].target_idx >= 0
                                {
                                    self.ai[idx].alert_ticks = 0;
                                    self.ai[idx].target_idx = -1;
                                }
                            }
                            self.ai[idx].has_waypoint = false;
                            self.ai[idx].nav_node = -1;
                        }
                    }
                    let side = self.ai[idx].strafe_dir as f32;
                    let tx = -dy * side;
                    let ty = dx * side;
                    dx = dx * 0.25 + tx * 1.35;
                    dy = dy * 0.25 + ty * 1.35;
                    // Jump once at tick 9 WITHOUT zeroing `stuck_ticks` so tick 12 (`nav_node = -1`)
                    // and tick 18 (`patrol_wp += 1`) actually fire if the MP Spartan bot is blocked on a rail/curb!
                    // Retail Halo CE (`actor_moving.c`): Covenant & Campaign AI NEVER vertical-hop on obstacles.
                    let crossed_jump = (prev_stuck < 9 && st >= 9) || (prev_stuck < 22 && st >= 22);
                    if actor_kind == ACTOR_SPARTAN_BOT
                        && self.bipeds[idx].on_ground
                        && crossed_jump
                    {
                        self.bipeds[idx].vel[2] = 3.05;
                        self.bipeds[idx].on_ground = false;
                    }
                    if st >= 26 {
                        self.ai[idx].stuck_ticks = 0;
                    }
                }

                let fl = sqrtf_approx(dx * dx + dy * dy).max(1e-4);
                let mut nx = dx / fl;
                let mut ny = dy / fl;
                // Bottomless-chasm / lethal cliff guard: only needed on maps with lethal open voids
                // (e.g. Damnation's hydro chasm or campaign); skips 2 BSP raycasts/bot/tick on enclosed MP maps!
                let need_abyss_guard = ((self.tick_count as usize + idx) & 1) == 0
                    && (self.script_vm.mission_id == pack_format::campaign::DAMNATION_MISSION_ID
                        || !pack_format::campaign::MpMatchConfig::is_mp_mission(self.script_vm.mission_id));
                if need_abyss_guard && self.bipeds[idx].on_ground && !self.bipeds[idx].on_ladder && !in_bc_door_tunnel && !col.tris.is_empty() {
                    let bsp_only = col.without_props();
                    let is_abyss_step = |ux: f32, uy: f32| -> bool {
                        let px = my_pos[0] + ux * 0.85;
                        let py = my_pos[1] + uy * 0.85;
                        if crate::collision::check_wall_segment(my_pos, [px, py, my_pos[2]], bsp_only).is_some() {
                            return false; // Solid wall/curb/ramp side — not a bottomless chasm!
                        }
                        crate::collision::raycast_world(
                            [px, py, my_pos[2] + 1.35],
                            [0.0, 0.0, -1.0],
                            6.00,
                            bsp_only,
                        )
                        .is_none()
                    };
                    if is_abyss_step(nx, ny) {
                        let cands = [
                            (-ny, nx),
                            (ny, -nx),
                            (-nx * 0.7 - ny * 0.7, -ny * 0.7 + nx * 0.7),
                            (-nx * 0.7 + ny * 0.7, -ny * 0.7 - nx * 0.7),
                            (-nx, -ny),
                        ];
                        let mut found = false;
                        for &(cx, cy) in &cands {
                            if !is_abyss_step(cx, cy) {
                                nx = cx;
                                ny = cy;
                                found = true;
                                break;
                            }
                        }
                        if !found {
                            nx = -nx;
                            ny = -ny;
                            spd *= 0.45;
                            self.ai[idx].nav_node = -1;
                            self.ai[idx].has_waypoint = false;
                        } else if self.ai[idx].stuck_ticks >= 10 {
                            self.ai[idx].nav_node = -1;
                            self.ai[idx].has_waypoint = false;
                        }
                    }
                }
                self.apply_ai_horizontal_velocity(idx, actor_kind, nx, ny, spd, dt_scale);
                if self.bipeds[idx].on_ladder {
                    // Actively climb/descend ladders instead of hovering motionless with gravity disabled!
                    self.bipeds[idx].vel[2] = if waypoint[2] >= my_pos[2] - 0.15 { 1.95 } else { -1.65 };
                }
                self.bipeds[idx].wake();

                if new_behavior == AiBehavior::Flee && prev_behavior != AiBehavior::Flee {
                    if actor_kind == ACTOR_GRUNT {
                        self.audio_queue.push_3d(pack_format::SoundId::GruntFlee, self.bipeds[idx].pos, 0.9);
                    } else if actor_kind == ACTOR_JACKAL {
                        self.audio_queue.push_3d(pack_format::SoundId::JackalPain, self.bipeds[idx].pos, 0.85);
                    }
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
                // When holding an overwatch / home-base screen with no visible threat yet,
                // face outward toward the enemy flag / approach lane and scan left-right!
                if is_mp_bot
                    && best_seen.is_none()
                    && matches!(
                        obj_plan.role,
                        crate::objective::BotObjectiveRole::CtfEscortCarrier
                            | crate::objective::BotObjectiveRole::CtfDefendHome
                    )
                {
                    let ebase = self.mp_objective.flags[1 - (my_team as usize).min(1)].base_pos;
                    let base_yaw = lib_atan2(ebase[1] - my_pos[1], ebase[0] - my_pos[0]);
                    let sweep = sim_sin_cos((self.tick_count as f32) * 0.055 + (idx as f32) * 1.7).0 * 0.85;
                    let want_yaw = wrap_angle_pi(base_yaw + sweep);
                    let dyaw = wrap_angle_pi(want_yaw - self.bipeds[idx].yaw);
                    let max_turn = 0.22 * (dt_scale as f32);
                    self.bipeds[idx].yaw = wrap_angle_pi(self.bipeds[idx].yaw + dyaw.clamp(-max_turn, max_turn));
                }
            }
        }
        self.ai[idx].prev_pos = my_pos;

        if let Some((ti, dist, _tpos)) = best_seen {
            let target_veh = self.biped_vehicle(ti).map(|(vi, _)| vi);
            let target_in_banshee = target_veh
                .is_some_and(|vi| self.vehicles[vi].kind == crate::vehicle::VehicleKind::Banshee);
            let target_koth_veh_holder = is_mp_bot
                && self.mp_config.mode.is_koth()
                && target_veh.is_some()
                && (obj_plan.priority_enemy == Some(ti)
                    || self.mp_objective.active_hill(self.script_vm.mission_id).contains_point(self.bipeds[ti].pos));
            let t_eye = target_veh.map_or(self.bipeds[ti].eye_pos(), |vi| self.vehicles[vi].com_world());
            let t_vel = target_veh.map_or(self.bipeds[ti].vel, |vi| self.vehicles[vi].vel);
            let vs_player = ti == self.player_index;

            // Authentic Halo CE Covenant & Flood combat chatter!
            if !is_mp_bot && dist < 30.0 && ((self.tick_count.wrapping_add((idx as u32) * 53)) % 240) == 0 {
                match actor_kind {
                    ACTOR_ELITE => self.audio_queue.push_3d(pack_format::SoundId::EliteAlert, my_pos, 0.92),
                    ACTOR_GRUNT => self.audio_queue.push_3d(pack_format::SoundId::GruntAlert, my_pos, 0.84),
                    ACTOR_JACKAL => self.audio_queue.push_3d(pack_format::SoundId::JackalAlert, my_pos, 0.84),
                    ACTOR_FLOOD_COMBAT_HUMAN | ACTOR_FLOOD_COMBAT_ELITE => {
                        self.audio_queue.push_3d(pack_format::SoundId::FloodCombatAlert, my_pos, 0.92);
                    }
                    ACTOR_FLOOD_CARRIER => {
                        self.audio_queue.push_3d(pack_format::SoundId::FloodCarrierAlert, my_pos, 0.90);
                    }
                    ACTOR_FLOOD_INFECTION => {
                        self.audio_queue.push_3d(pack_format::SoundId::FloodInfectionMove, my_pos, 0.65);
                    }
                    _ => {}
                }
            }

            // Species/Weapon burst profile:
            // - MP Spartan Bots (`is_mp_bot`): exact tuned MP Utility AI cadences (zero regression!)
            // - Campaign AI (`!is_mp_bot`): retail Bungie Halo CE `a10`/`a30`/`b30` `actv` cadences!
            let (burst_len, shot_interval, base_pause_cd, bolt_speed, base_spread, species_lead) = if is_mp_bot {
                let (bl, si, bp, bs, sp) = match weapon_kind {
                    6 => (1u8, 30u8, 86u8, 12.0f32, 0.085f32), // AI M41 SPNKr Rocket Launcher (12 wu/s retail, single shot)
                    7 => (1u8, 28u8, 42u8, 34.0f32, 0.145f32), // AI M90 Shotgun (single pump blast)
                    4 => (1u8, 22u8, 78u8, 46.0f32, 0.105f32),
                    5 => (3u8, 6u8, 74u8, 12.0f32, 0.200f32),
                    2 => (3u8, 6u8, 58u8, if vs_player { 13.5f32 } else { 14.5f32 }, if vs_player { 0.175f32 } else { 0.210f32 }),
                    3 => (2u8, 9u8, 64u8, if vs_player { 11.5f32 } else { 13.0f32 }, if vs_player { 0.185f32 } else { 0.220f32 }),
                    0 => (if vs_player { 4u8 } else { 3u8 }, if vs_player { 4u8 } else { 5u8 }, 56u8, 26.0f32, if vs_player { 0.170f32 } else { 0.210f32 }),
                    1 => (if vs_player { 3u8 } else { 2u8 }, if vs_player { 8u8 } else { 10u8 }, 58u8, 30.0f32, if vs_player { 0.125f32 } else { 0.165f32 }),
                    _ => (3u8, 7u8, 56u8, if vs_player { 16.0f32 } else { 24.0f32 }, 0.200f32),
                };
                (bl, si, bp, bs, sp, 0.78f32)
            } else {
                match (actor_kind, weapon_kind) {
                    (ACTOR_HUNTER, _) => (1u8, 20u8, 68u8, 12.5f32, 0.075f32, 0.28f32),
                    (ACTOR_FLOOD_COMBAT_HUMAN | ACTOR_FLOOD_COMBAT_ELITE, 6) => (1u8, 45u8, 128u8, 14.5f32, 0.200f32, 0.14f32), // Iconic CE M41 Rocket Flood (slow, readable, dodgeable!)
                    (ACTOR_FLOOD_COMBAT_HUMAN | ACTOR_FLOOD_COMBAT_ELITE, 7) => (1u8, 36u8, 92u8, 28.0f32, 0.380f32, 0.10f32), // Flood M90 Shotgun (wild erratic hip-fire)
                    (ACTOR_FLOOD_COMBAT_HUMAN, 1) => (2u8, 11u8, 84u8, 24.0f32, 0.390f32, 0.10f32), // Flood Human Pistol (unsteady zombie aim)
                    (ACTOR_FLOOD_COMBAT_HUMAN, _) => (3u8, 5u8, 80u8, 20.0f32, 0.440f32, 0.10f32), // Flood Human AR wild hip spray
                    (ACTOR_FLOOD_COMBAT_ELITE, 5) => (3u8, 7u8, 86u8, 10.0f32, 0.410f32, 0.10f32), // Flood Elite Needler
                    (ACTOR_FLOOD_COMBAT_ELITE, _) => (3u8, 7u8, 82u8, if vs_player { 9.8f32 } else { 12.5f32 }, 0.400f32, 0.10f32), // Flood Elite Plasma Rifle (loose spray)
                    (ACTOR_ELITE, 5) => (4u8, 5u8, 52u8, 11.0f32, 0.210f32, 0.56f32), // Elite Needler
                    (ACTOR_ELITE, _) => (4u8, 5u8, 42u8, if vs_player { 10.0f32 } else { 13.0f32 }, 0.165f32, 0.50f32), // Elite Plasma Rifle
                    (ACTOR_GRUNT, 5) => (4u8, 6u8, 50u8, 10.5f32, 0.220f32, 0.44f32), // Grunt Needler
                    (ACTOR_GRUNT, _) => (3u8, 7u8, 52u8, if vs_player { 8.8f32 } else { 11.5f32 }, 0.255f32, 0.38f32), // Grunt Plasma Pistol
                    (ACTOR_JACKAL, _) => (3u8, 6u8, 50u8, if vs_player { 9.2f32 } else { 12.0f32 }, 0.180f32, 0.55f32), // Jackal Plasma Pistol
                    (_, 4) => (1u8, 24u8, 72u8, 46.0f32, 0.065f32, 0.95f32), // Marine Sniper Rifle
                    (ACTOR_CAPTAIN | ACTOR_CREWMAN, 1) => (2u8, 8u8, 36u8, 22.0f32, 0.140f32, 0.58f32), // Keyes / Security Pistol
                    _ => (3u8, 3u8, 34u8, if vs_player { 18.0f32 } else { 24.0f32 }, 0.165f32, 0.74f32), // Marine / Sgt. Johnson AR (`10 rps`)
                }
            };

            let diff_lead = if vs_player {
                if is_mp_bot {
                    match self.difficulty {
                        pack_format::campaign::Difficulty::Easy => 0.32f32,
                        pack_format::campaign::Difficulty::Normal => 0.72f32,
                        pack_format::campaign::Difficulty::Heroic => 0.86f32,
                        pack_format::campaign::Difficulty::Legendary => 0.96f32,
                    }
                } else {
                    match self.difficulty {
                        pack_format::campaign::Difficulty::Easy => 0.14f32,
                        pack_format::campaign::Difficulty::Normal => 0.25f32,
                        pack_format::campaign::Difficulty::Heroic => 0.65f32,
                        pack_format::campaign::Difficulty::Legendary => 0.92f32,
                    }
                }
            } else {
                0.88f32
            };
            let lead_skill = if !vs_player && is_mp_bot {
                0.90 * diff_lead
            } else {
                species_lead * diff_lead
            };
            let lead_cap = if target_in_banshee { 1.30f32 } else { 0.75f32 };
            let lead_t = (dist / bolt_speed).clamp(0.0, lead_cap) * lead_skill;
            let aim_x = t_eye[0] + t_vel[0] * lead_t;
            let aim_y = t_eye[1] + t_vel[1] * lead_t;
            let aim_z = if target_in_banshee {
                t_eye[2] + t_vel[2] * lead_t * 0.85
            } else {
                (t_eye[2] - 0.10) + t_vel[2] * lead_t * 0.5
            };
            let dx = aim_x - my_eye[0];
            let dy = aim_y - my_eye[1];
            let dz = aim_z - my_eye[2];

            let want_yaw = lib_atan2(dy, dx);
            let dyaw = wrap_angle_pi(want_yaw - self.bipeds[idx].yaw);
            // Hunters turn heavily/deliberately; Jackals snap shield facing cleanly onto shooter!
            let turn_rate = if actor_kind == ACTOR_HUNTER {
                0.16
            } else if actor_kind == ACTOR_JACKAL {
                0.52
            } else {
                0.42
            };
            let max_turn = turn_rate * (dt_scale as f32);
            self.bipeds[idx].yaw = wrap_angle_pi(self.bipeds[idx].yaw + dyaw.clamp(-max_turn, max_turn));

            // OpenCE `_actor_grenade_stimulus_seek_cover` (`actions.c:4326-4332`):
            // When diving into `TakeCover` under fire, Elites/Grunts/Marines may toss a defensive parting grenade!
            let cover_grens = if is_cov_actor { self.bipeds[idx].plasma_grenades } else { self.bipeds[idx].grenades };
            if !is_mp_bot
                && !is_unarmed_crew
                && new_behavior == AiBehavior::TakeCover
                && prev_behavior != AiBehavior::TakeCover
                && cover_grens > 0
                && self.ai[idx].grenade_cd == 0
                && !matches!(actor_kind, ACTOR_JACKAL | ACTOR_HUNTER)
                && dist >= 2.8
                && dist <= 15.0
            {
                let tp = self.bipeds[ti].pos;
                let mut ally_near = false;
                for oi in 0..MAX_BIPEDS {
                    if oi != idx && self.bipeds[oi].active && self.bipeds[oi].health > 0.0 && self.bipeds[oi].team == my_team {
                        if dist_sq_3(self.bipeds[oi].pos, tp) < 2.6 * 2.6 {
                            ally_near = true;
                            break;
                        }
                    }
                }
                let def_g_chance = match self.difficulty {
                    pack_format::campaign::Difficulty::Easy => 4u32,
                    pack_format::campaign::Difficulty::Normal => 10u32,
                    pack_format::campaign::Difficulty::Heroic => 24u32,
                    pack_format::campaign::Difficulty::Legendary => 38u32,
                };
                if !ally_near && (self.next_rand_u32() % 100) < def_g_chance {
                    if is_cov_actor {
                        self.bipeds[idx].plasma_grenades = self.bipeds[idx].plasma_grenades.saturating_sub(1);
                    } else {
                        self.bipeds[idx].grenades = self.bipeds[idx].grenades.saturating_sub(1);
                    }
                    self.ai[idx].grenade_cd = match self.difficulty {
                        pack_format::campaign::Difficulty::Easy => 840,
                        pack_format::campaign::Difficulty::Normal => 660,
                        pack_format::campaign::Difficulty::Heroic => 480,
                        pack_format::campaign::Difficulty::Legendary => 360,
                    };
                    let inv_d = 1.0 / dist.max(0.1);
                    let speed = (dist * 1.15).clamp(4.8, 8.6);
                    let gpos = [my_eye[0] + dx * inv_d * 0.35, my_eye[1] + dy * inv_d * 0.35, my_eye[2] + 0.1];
                    let gvel = [dx * inv_d * speed, dy * inv_d * speed, (dz * inv_d * speed) + 1.85];
                    let gkind = if is_cov_actor || (my_team == TEAM_COVENANT && actor_kind != ACTOR_SPARTAN_BOT) {
                        ProjectileKind::PlasmaGrenade
                    } else {
                        ProjectileKind::FragGrenade
                    };
                    let _ = self.spawn_projectile(gkind, idx as u16, gpos, gvel, 70);
                    self.bipeds[idx].throw_anim_ticks = 15;
                    self.emit_sound(gpos, 10.0, my_team);
                    stats.grenades_thrown += 1;
                    return;
                }
            }

            if new_behavior == AiBehavior::Attack && !is_unarmed_crew && !self.ai[idx].blind_panic {
                // 0. Flood Carrier Form: retail `c20.map` `prox_berserk=2.00..2.60`, `suicide_sensing_dist=3.70`
                //    visible ~0.6s swell windup (`ANIM_CLIP_MELEE_RIFLE = 38` + `FloodCarrierSwell`) -> belly-flop pop!
                if actor_kind == ACTOR_FLOOD_CARRIER && !is_mp_bot {
                    let close_det = dist <= 2.60 && dz.abs() <= 1.40;
                    let wounded_det =
                        my_health < self.bipeds[idx].max_health * 0.25 && dist <= 3.70 && dz.abs() <= 1.60;
                    if close_det || wounded_det {
                        self.ai[idx].carrier_swell_ticks = 18;
                        self.bipeds[idx].melee_cooldown = 22;
                        self.bipeds[idx].anim_clip = pack_format::ANIM_CLIP_MELEE_RIFLE;
                        self.bipeds[idx].anim_phase = 0.0;
                        self.audio_queue.push_3d(pack_format::SoundId::FloodCarrierSwell, my_pos, 1.0);
                    }
                    return;
                }

                // 1. Hunter committed Matador Shield-Bash Lunge & Fuel Rod Cannon (`actor_type_hunter.c`)!
                if actor_kind == ACTOR_HUNTER && !is_mp_bot {
                    let lunge_trigger_r = if self.bipeds[idx].berserk { 8.5f32 } else { 4.5f32 };
                    if dist <= lunge_trigger_r && self.ai[idx].melee_cd == 0 && dyaw.abs() < 0.65 {
                        self.ai[idx].lunge_yaw = want_yaw;
                        self.ai[idx].lunge_ticks = if self.bipeds[idx].berserk { 24 } else { 18 };
                        self.bipeds[idx].melee_cooldown = 36;
                        self.ai[idx].charge_windup_ticks = 0;
                        self.audio_queue.push_3d(pack_format::SoundId::HunterPain, my_pos, 0.98);
                        return;
                    }
                    // Fuel Rod Cannon charge & release (> 4.5 wu)
                    if self.ai[idx].charge_windup_ticks > 0 {
                        let muzzle = [
                            my_eye[0] + cy * 0.55,
                            my_eye[1] + sy * 0.55,
                            my_eye[2] - 0.05,
                        ];
                        self.spawn_particle(muzzle, [0.0, 0.0, 0.16], 0xD038_FF58, 0.075, 2);
                        if self.ai[idx].charge_windup_ticks <= dt_u8 {
                            self.ai[idx].charge_windup_ticks = 0;
                            let len = sqrtf_approx(dx * dx + dy * dy + dz * dz).max(0.1);
                            let fdir = [dx / len, dy / len, dz / len];
                            if self.raycast_all_blocked(my_eye, fdir, (len - 0.25).max(0.1), col) {
                                self.ai[idx].seen_target = false;
                                return;
                            }
                            let fvel = [
                                fdir[0] * 12.5,
                                fdir[1] * 12.5,
                                fdir[2] * 12.5 + (dist * 0.13).clamp(0.3, 2.4),
                            ];
                            if let Ok(safe_m) = self.safe_muzzle_pos(my_eye, fdir, 0.55, 0.05, col) {
                                let _ = self.spawn_projectile(ProjectileKind::FuelRod, idx as u16, safe_m, fvel, 110);
                            }
                            self.bipeds[idx].fire_anim_ticks = 12;
                            self.audio_queue.push_3d(pack_format::SoundId::PlasmaRifleFire, muzzle, 1.0);
                            self.emit_sound(muzzle, 24.0, my_team);
                            stats.shots_fired += 1;
                            if vs_player {
                                stats.player_shots_fired += 1;
                            }
                            self.ai[idx].fire_cd = 56 + (self.next_rand_u32() % 18) as u8;
                        } else {
                            self.ai[idx].charge_windup_ticks -= dt_u8;
                        }
                        return;
                    }
                    if self.ai[idx].fire_cd == 0
                        && self.ai[idx].react_ticks == 0
                        && self.ai[idx].surprise_ticks == 0
                        && dist > lunge_trigger_r * 0.9
                        && dist <= 24.0
                        && dyaw.abs() < 0.48
                    {
                        self.ai[idx].charge_windup_ticks = 22;
                        self.audio_queue.push_3d(pack_format::SoundId::PlasmaPistolFire, my_eye, 0.85);
                        return;
                    }
                    return;
                }

                // 2. Melee attacks — parity with human player reach (`lib.rs:4471` / `units.c:8940`):
                //    MP Spartan bots match human `1.20 wu` (`1.22` flag), Elites `1.35 wu`, Marines `1.15 wu`,
                //    strictly requiring frontal facing (`|dyaw| <= 1.05`), vertical overlap (`|dz| <= 0.95`),
                //    and unobstructed LOS so bots never smack across rooms or through walls!
                let carrying_flag = self.mp_objective.is_carrying_objective_weapon(idx);
                let flood_leaping = is_flood_combat_actor(actor_kind) && self.ai[idx].flood_leap_ticks > 0;
                let melee_reach = if carrying_flag {
                    1.22f32
                } else if is_mp_bot {
                    1.20f32
                } else if is_flood_combat_actor(actor_kind) {
                    if flood_leaping { 1.85f32 } else { 1.65f32 } // Iconic Halo CE Flood Combat whip / leap-melee reach!
                } else if actor_kind == ACTOR_FLOOD_INFECTION {
                    1.22f32 // Flood Infection Form leap-bite latch!
                } else if actor_kind == ACTOR_ELITE {
                    1.35f32
                } else if matches!(actor_kind, ACTOR_MARINE | ACTOR_MARINE_UNARMORED | ACTOR_JOHNSON | ACTOR_CAPTAIN) {
                    1.15f32
                } else {
                    0.0f32 // Grunts, Jackals & Carriers NEVER standard-melee!
                };
                let max_melee_dz = if flood_leaping { 1.45f32 } else { 1.05f32 };
                let melee_los_clear = if melee_reach > 0.0
                    && dist <= melee_reach
                    && dz.abs() <= max_melee_dz
                    && dyaw.abs() <= 1.15
                    && self.ai[idx].melee_cd == 0
                {
                    if dist > 0.45 {
                        let inv_m = 1.0 / dist.max(0.05);
                        let mdir = [dx * inv_m, dy * inv_m, dz * inv_m];
                        !self.raycast_all_blocked(my_eye, mdir, (dist - 0.25).max(0.1), col)
                    } else {
                        true
                    }
                } else {
                    false
                };
                if melee_los_clear {
                    self.ai[idx].melee_cd = if carrying_flag {
                        crate::FLAG_MELEE_COOLDOWN_TICKS
                    } else if actor_kind == ACTOR_FLOOD_INFECTION {
                        match self.difficulty {
                            pack_format::campaign::Difficulty::Easy => 28,
                            pack_format::campaign::Difficulty::Normal => 24,
                            pack_format::campaign::Difficulty::Heroic => 20,
                            pack_format::campaign::Difficulty::Legendary => 17,
                        }
                    } else if is_flood_combat_actor(actor_kind) {
                        match self.difficulty {
                            pack_format::campaign::Difficulty::Easy => 64,
                            pack_format::campaign::Difficulty::Normal => 54,
                            pack_format::campaign::Difficulty::Heroic => 44,
                            pack_format::campaign::Difficulty::Legendary => 34,
                        }
                    } else {
                        match self.difficulty {
                            pack_format::campaign::Difficulty::Easy => 52,
                            pack_format::campaign::Difficulty::Normal => 44,
                            pack_format::campaign::Difficulty::Heroic => 36,
                            pack_format::campaign::Difficulty::Legendary => 30,
                        }
                    };
                    if carrying_flag {
                        self.bipeds[idx].melee_cooldown = crate::FLAG_MELEE_COOLDOWN_TICKS;
                        self.audio_queue.push_3d(pack_format::SoundId::FlagMelee, my_eye, 0.90);
                    } else if is_flood_combat_actor(actor_kind) {
                        self.bipeds[idx].melee_cooldown = 40;
                        self.audio_queue.push_3d(pack_format::SoundId::FloodCombatMelee, my_eye, 0.98);
                    } else if actor_kind == ACTOR_FLOOD_INFECTION {
                        self.bipeds[idx].melee_cooldown = 24;
                        self.audio_queue.push_3d(pack_format::SoundId::FloodInfectionMelee, my_eye, 0.85);
                    } else {
                        // Retail per-weapon `fp.antr` melee recovery (25-39 ticks) instead of a flat 20.
                        self.bipeds[idx].melee_cooldown =
                            crate::weapon_melee_cooldown_ticks(self.bipeds[idx].weapons[0].kind);
                        if actor_kind == ACTOR_ELITE {
                            self.audio_queue.push_3d(pack_format::SoundId::EliteMelee, my_eye, 0.95);
                        }
                    }
                    let target_shielded = self.bipeds[ti].shield > 0.5;
                    let target_is_player = self.bipeds[ti].is_player;
                    let dmg = if carrying_flag {
                        crate::FLAG_MELEE_DAMAGE
                    } else if actor_kind == ACTOR_FLOOD_INFECTION {
                        if target_is_player {
                            // Retail Halo CE: popping against active shields drains a chunk & resets recharge;
                            // unshielded Spartans suffer direct latched flesh bites!
                            (if target_shielded { 2.4 } else { 2.2 }) * self.enemy_damage_multiplier()
                        } else {
                            8.0
                        }
                    } else if is_flood_combat_actor(actor_kind) {
                        if target_is_player {
                            11.0 * self.enemy_damage_multiplier()
                        } else {
                            42.0
                        }
                    } else if target_is_player {
                        let scale = if actor_kind == ACTOR_SPARTAN_BOT {
                            self.difficulty.enemy_damage_scale().clamp(0.65, 1.75)
                        } else {
                            self.enemy_damage_multiplier()
                        };
                        26.0 * scale
                    } else {
                        52.0
                    };
                    let ps = self.bipeds[ti].shield;
                    let ph = self.bipeds[ti].health;
                    self.bipeds[ti].apply_damage_ext(dmg, false);
                    let inv_d = 1.0 / dist.max(0.1);
                    if carrying_flag {
                        self.bipeds[ti].vel[0] += dx * inv_d * 1.35;
                        self.bipeds[ti].vel[1] += dy * inv_d * 1.35;
                    } else if actor_kind == ACTOR_FLOOD_INFECTION {
                        self.bipeds[ti].vel[0] += dx * inv_d * 0.55;
                        self.bipeds[ti].vel[1] += dy * inv_d * 0.55;
                        // Authentic Halo CE Infection Form shield-pop: leaping onto active MJOLNIR shields
                        // violently pops the parasite on impact (draining shield & triggering popcorn burst)!
                        if target_shielded && self.bipeds[ti].is_player {
                            self.bipeds[idx].health = 0.0;
                            self.audio_queue.push_3d(pack_format::SoundId::FloodInfectionPop, my_pos, 0.88);
                            self.record_kill_and_blood(ti, idx, col);
                        }
                    } else if is_flood_combat_actor(actor_kind) {
                        self.bipeds[ti].vel[0] += dx * inv_d * 2.60;
                        self.bipeds[ti].vel[1] += dy * inv_d * 2.60;
                        self.bipeds[ti].vel[2] += 0.45;
                    } else {
                        self.bipeds[ti].vel[0] += dx * inv_d * 2.8;
                        self.bipeds[ti].vel[1] += dy * inv_d * 2.8;
                        self.bipeds[ti].vel[2] += 0.45;
                    }
                    if ti == self.player_index {
                        self.last_damage_dir = [-dx * inv_d, -dy * inv_d];
                        self.last_damage_ticks = 24;
                    } else {
                        self.notify_ai_damaged(ti, idx, dmg, ps);
                    }
                    self.emit_damage_audio(ti, ps, ph);
                    self.audio_queue.push_3d(pack_format::SoundId::MeleeImpact, t_eye, 0.95);
                    if ph > 0.0 && self.bipeds[ti].health <= 0.0 {
                        self.record_kill_and_blood(idx, ti, col);
                    } else if self.bipeds[ti].shield <= 0.0 {
                        self.spawn_blood_splatter_for(ti, t_eye, false, col);
                    }
                    self.bipeds[idx].fire_anim_ticks = 12;
                    return;
                }
                // Retail Halo CE: flag carriers, Flood Infection Forms, and unarmed Flood Combat Forms cannot fire guns or throw grenades!
                if carrying_flag
                    || actor_kind == ACTOR_FLOOD_INFECTION
                    || (is_flood_combat_actor(actor_kind) && (weapon_kind > 7 || self.ai[idx].flood_leap_ticks > 0))
                {
                    return;
                }

                // 3. Jackal Overcharged Green Plasma Pistol EMP Bolt (`actv`: `special_fire_mode = 1`, `delay = 5.0s`)!
                if actor_kind == ACTOR_JACKAL && !is_mp_bot {
                    if self.ai[idx].charge_windup_ticks > 0 {
                        let muzzle = [
                            my_eye[0] + cy * 0.38,
                            my_eye[1] + sy * 0.38,
                            my_eye[2] - 0.06,
                        ];
                        self.spawn_particle(muzzle, [0.0, 0.0, 0.10], 0xD048_FF70, 0.060, 2);
                        if self.ai[idx].charge_windup_ticks <= dt_u8 {
                            self.ai[idx].charge_windup_ticks = 0;
                            let len = sqrtf_approx(dx * dx + dy * dy + dz * dz).max(0.1);
                            let odir = [dx / len, dy / len, dz / len];
                            if self.raycast_all_blocked_ignoring_vehicle(my_eye, odir, (len - 0.25).max(0.1), col, target_veh) {
                                self.ai[idx].seen_target = false;
                                return;
                            }
                            let ovel = [odir[0] * 8.4, odir[1] * 8.4, odir[2] * 8.4];
                            if let Ok(safe_m) = self.safe_muzzle_pos(my_eye, odir, 0.38, 0.06, col) {
                                let _ = self.spawn_projectile(ProjectileKind::OverchargedPlasma, idx as u16, safe_m, ovel, 115);
                            }
                            self.bipeds[idx].fire_anim_ticks = 10;
                            self.audio_queue.push_3d(pack_format::SoundId::PlasmaPistolFire, muzzle, 0.95);
                            self.emit_sound(muzzle, 16.0, my_team);
                            stats.shots_fired += 1;
                            if vs_player {
                                stats.player_shots_fired += 1;
                            }
                            self.ai[idx].special_fire_cd = 150;
                            self.ai[idx].fire_cd = 42;
                        } else {
                            self.ai[idx].charge_windup_ticks -= dt_u8;
                        }
                        return;
                    }
                    if self.ai[idx].special_fire_cd == 0
                        && self.ai[idx].fire_cd == 0
                        && self.ai[idx].react_ticks == 0
                        && self.ai[idx].surprise_ticks == 0
                        && self.bipeds[idx].flinch_ticks == 0
                        && dist >= 3.5
                        && dist <= 18.0
                        && dyaw.abs() < 0.45
                    {
                        let oc_chance = match self.difficulty {
                            pack_format::campaign::Difficulty::Easy => 16u32,
                            pack_format::campaign::Difficulty::Normal => 24u32,
                            pack_format::campaign::Difficulty::Heroic => 32u32,
                            pack_format::campaign::Difficulty::Legendary => 40u32,
                        };
                        if (self.next_rand_u32() % 100) < oc_chance {
                            self.ai[idx].charge_windup_ticks = 22;
                            self.audio_queue.push_3d(pack_format::SoundId::PlasmaPistolFire, my_eye, 0.72);
                            return;
                        } else {
                            self.ai[idx].special_fire_cd = 45;
                        }
                    }
                }

                // 4. Ballistic Grenade Throws (Plasma for Elites/Grunts, Frag for Marines/Johnson/MP Bots)
                // Escalate heavily against vehicles (especially any vehicle actively controlling a KotH hill!).
                let max_gren_d = if target_koth_veh_holder {
                    18.5f32
                } else if is_mp_bot && target_veh.is_some() {
                    16.5f32
                } else {
                    15.0f32
                };
                let gren_chance = if is_mp_bot {
                    if target_koth_veh_holder {
                        48u32
                    } else if target_veh.is_some() {
                        38u32
                    } else {
                        18u32
                    }
                } else {
                    match self.difficulty {
                        pack_format::campaign::Difficulty::Easy => 8u32,
                        pack_format::campaign::Difficulty::Normal => 20u32,
                        pack_format::campaign::Difficulty::Heroic => 28u32,
                        pack_format::campaign::Difficulty::Legendary => 38u32,
                    }
                };
                let mut ally_near_blast = false;
                let atk_grens = if is_cov_actor { self.bipeds[idx].plasma_grenades } else { self.bipeds[idx].grenades };
                if atk_grens > 0 && self.ai[idx].grenade_cd == 0 && dist >= 2.8 && dist <= max_gren_d {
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
                let ban_too_high = target_in_banshee && dz > if target_koth_veh_holder { 5.5 } else { 2.0 };
                if !ally_near_blast
                    && !ban_too_high
                    && atk_grens > 0
                    && self.ai[idx].grenade_cd == 0
                    && self.ai[idx].surprise_ticks == 0
                    && (self.ai[idx].react_ticks == 0 || !is_mp_bot || target_koth_veh_holder)
                    && dist >= 2.8
                    && dist <= max_gren_d
                {
                    let roll = self.next_rand_u32() % 100;
                    if roll < gren_chance {
                        if is_cov_actor {
                            self.bipeds[idx].plasma_grenades = self.bipeds[idx].plasma_grenades.saturating_sub(1);
                        } else {
                            self.bipeds[idx].grenades = self.bipeds[idx].grenades.saturating_sub(1);
                        }
                        self.ai[idx].grenade_cd = if target_koth_veh_holder {
                            match self.difficulty {
                                pack_format::campaign::Difficulty::Easy => 180,
                                pack_format::campaign::Difficulty::Normal => 135,
                                pack_format::campaign::Difficulty::Heroic => 105,
                                pack_format::campaign::Difficulty::Legendary => 85,
                            }
                        } else if is_mp_bot && target_veh.is_some() {
                            match self.difficulty {
                                pack_format::campaign::Difficulty::Easy => 300,
                                pack_format::campaign::Difficulty::Normal => 210,
                                pack_format::campaign::Difficulty::Heroic => 150,
                                pack_format::campaign::Difficulty::Legendary => 120,
                            }
                        } else {
                            match self.difficulty {
                                pack_format::campaign::Difficulty::Easy => 720,
                                pack_format::campaign::Difficulty::Normal => 600,
                                pack_format::campaign::Difficulty::Heroic => 420,
                                pack_format::campaign::Difficulty::Legendary => 300,
                            }
                        };
                        let gkind = if is_cov_actor
                            || (my_team == TEAM_COVENANT && actor_kind != ACTOR_SPARTAN_BOT)
                            || (is_mp_bot && target_koth_veh_holder)
                        {
                            ProjectileKind::PlasmaGrenade
                        } else {
                            ProjectileKind::FragGrenade
                        };
                        let inv_d = 1.0 / dist.max(0.1);
                        let (speed, vz, fuse) = if is_mp_bot && target_veh.is_some() {
                            let g_grav = if gkind == ProjectileKind::PlasmaGrenade {
                                crate::GRAVITY * 0.65
                            } else {
                                crate::GRAVITY * 0.52
                            };
                            let spd = (dist * 1.05).clamp(5.4, 9.2);
                            let hdist = sqrtf_approx(dx * dx + dy * dy).max(0.5);
                            let t_flight = (hdist / spd).clamp(0.25, 2.0);
                            let v_z = ((dz / t_flight) - 0.5 * g_grav * t_flight).clamp(-2.0, 7.5);
                            let f = ((t_flight * 30.0) as u16 + 24).clamp(60, 120);
                            (spd, v_z, f)
                        } else {
                            let spd = (dist * 1.15).clamp(4.8, 8.6);
                            (spd, (dz * inv_d * spd) + 1.85, 70u16)
                        };
                        let gpos = [
                            my_eye[0] + dx * inv_d * 0.35,
                            my_eye[1] + dy * inv_d * 0.35,
                            my_eye[2] + 0.1,
                        ];
                        let gvel = [
                            dx * inv_d * speed,
                            dy * inv_d * speed,
                            vz,
                        ];
                        let _ = self.spawn_projectile(gkind, idx as u16, gpos, gvel, fuse);
                        self.bipeds[idx].throw_anim_ticks = 15;
                        self.audio_queue.push_3d(pack_format::SoundId::FragThrow, gpos, 0.80);
                        match actor_kind {
                            ACTOR_ELITE => self.audio_queue.push_3d(pack_format::SoundId::EliteGrenade, my_eye, 0.92),
                            ACTOR_GRUNT => self.audio_queue.push_3d(pack_format::SoundId::GruntGrenade, my_eye, 0.88),
                            _ => {}
                        }
                        self.emit_sound(gpos, 10.0, my_team);
                        stats.grenades_thrown += 1;
                        return;
                    } else {
                        self.ai[idx].grenade_cd = if target_koth_veh_holder { 20 } else if is_mp_bot { 45 } else { 15 };
                    }
                }

                // 5. Burst Weapon Fire (OpenCE `actor_combat.c` + retail `actv` + weapon max firing range!)
                // Unarmed / weapon-arm-disarmed Flood Combat Forms (`weapon_kind > 7`) strictly melee-rush!
                if weapon_kind > 7 {
                    return;
                }
                let max_weapon_fire_wu = match weapon_kind {
                    0 => 20.0f32,     // Tightened AR close-to-mid firing envelope
                    1 => 24.0f32,     // Tightened Pistol mid-range firing envelope
                    2 | 3 => 36.0f32, // Plasma Rifle & Pistol
                    5 => 20.0f32,     // Retail Needler `.proj maximum_range = 20.0 wu`
                    6 => 80.0f32,     // M41 SPNKr Rocket Launcher
                    7 => 12.0f32,     // M90 Shotgun CQB envelope
                    4 => 180.0f32,    // Retail Sniper Rifle cross-map reach
                    _ => 36.0f32,
                };
                let eff_ai_fire_wu = if target_in_banshee || (is_mp_bot && target_veh.is_some()) {
                    match weapon_kind {
                        0 => 38.0f32,
                        1 => 46.0f32,
                        2 => 44.0f32,
                        3 => 40.0f32,
                        6 => 68.0f32,
                        4 => 96.0f32,
                        7 => 14.0f32,
                        5 => 22.0f32,
                        _ => 38.0f32,
                    }
                } else if is_mp_bot && self.ai[idx].revenge_idx == ti as i16 && dz > 1.8 {
                    max_weapon_fire_wu + 14.0
                } else if is_flood_combat_actor(actor_kind) {
                    max_weapon_fire_wu * 0.72
                } else {
                    max_weapon_fire_wu
                };
                if self.ai[idx].fire_cd == 0
                    && self.ai[idx].react_ticks == 0
                    && self.ai[idx].surprise_ticks == 0
                    && self.bipeds[idx].flinch_ticks == 0
                    && dist <= eff_ai_fire_wu
                    && dyaw.abs() < 0.55
                {
                    let max_p_shots = if is_mp_bot {
                        if target_koth_veh_holder {
                            // Player is armored inside a vehicle scoring the active hill: allow real focus-fire!
                            match self.difficulty {
                                pack_format::campaign::Difficulty::Easy => 3usize,
                                pack_format::campaign::Difficulty::Normal => 6usize,
                                pack_format::campaign::Difficulty::Heroic => 8usize,
                                pack_format::campaign::Difficulty::Legendary => 10usize,
                            }
                        } else {
                            match self.difficulty {
                                pack_format::campaign::Difficulty::Easy => 1usize,
                                pack_format::campaign::Difficulty::Normal => 2usize,
                                pack_format::campaign::Difficulty::Heroic => 4usize,
                                pack_format::campaign::Difficulty::Legendary => 5usize,
                            }
                        }
                    } else {
                        match self.difficulty {
                            pack_format::campaign::Difficulty::Easy => 1usize,
                            pack_format::campaign::Difficulty::Normal => 2usize,
                            pack_format::campaign::Difficulty::Heroic => 3usize,
                            pack_format::campaign::Difficulty::Legendary => 4usize,
                        }
                    };
                    if ti == self.player_index && stats.player_shots_fired >= max_p_shots {
                        self.ai[idx].fire_cd = 8 + (self.next_rand_u32() % 10) as u8;
                        return;
                    }
                    let (mut spread_mul, mut pause_mul, mut extra_burst) = if ti == self.player_index {
                        if is_mp_bot {
                            // Balanced Halo CE MP bot duels: Normal is fair & approachable while Heroic/Legendary bite hard!
                            let mut tup = match self.difficulty {
                                pack_format::campaign::Difficulty::Easy => (1.55f32, 1.25f32, 0u8),
                                pack_format::campaign::Difficulty::Normal => (0.94f32, 0.92f32, 0u8),
                                pack_format::campaign::Difficulty::Heroic => (0.50f32, 0.56f32, 2u8),
                                pack_format::campaign::Difficulty::Legendary => (0.32f32, 0.42f32, 2u8),
                            };
                            // Still challenge elevated/long-range campers without turning Normal bots into laser beams!
                            if dz > 1.2 || dist > 20.0 {
                                tup.0 *= 0.78;
                                tup.1 *= 0.88;
                            }
                            tup
                        } else {
                            match self.difficulty {
                                pack_format::campaign::Difficulty::Easy => (2.10f32, 1.85f32, 0u8),
                                pack_format::campaign::Difficulty::Normal => (1.68f32, 1.52f32, 0u8),
                                pack_format::campaign::Difficulty::Heroic => (0.96f32, 0.95f32, 1u8),
                                pack_format::campaign::Difficulty::Legendary => (0.64f32, 0.66f32, 1u8),
                            }
                        }
                    } else if is_mp_bot {
                        // Balanced brisk MP Bot-vs-Bot duel tuning (never rapid-fire Sniper/Rocket/Shotgun!).
                        if matches!(weapon_kind, 4 | 6 | 7) {
                            (0.28f32, if weapon_kind == 6 { 0.92f32 } else { 0.65f32 }, 0u8)
                        } else {
                            (0.24f32, 0.36f32, 3u8)
                        }
                    } else {
                        // Campaign AI-vs-AI (Marines vs Covenant): authentic paced Halo CE firefights
                        // so Marines on b30 beach & a30 canyon survive and fight alongside Chief!
                        if my_team == TEAM_COVENANT {
                            (1.18f32, 1.25f32, 0u8)
                        } else {
                            (0.85f32, 0.92f32, 0u8)
                        }
                    };
                    if target_koth_veh_holder {
                        // Pour sustained, accurate fire into any armored vehicle controlling the active KotH hill!
                        spread_mul *= 0.55;
                        pause_mul *= 0.58;
                        extra_burst = extra_burst.saturating_add(2);
                    }
                    // Never add rapid extra_burst shots or compress cooldowns on single-shot power weapons!
                    let extra_burst = if matches!(weapon_kind, 4 | 6 | 7) { 0u8 } else { extra_burst };
                    let pause_mul = if weapon_kind == 6 { pause_mul.max(0.85) } else { pause_mul };
                    // MP bots MUST obey real finite magazine + reserve ammo + reload times (no infinite rockets!).
                    if is_mp_bot {
                        let w0 = self.bipeds[idx].weapons[0];
                        if w0.mag_ammo == 0 {
                            if w0.reserve_ammo > 0 {
                                let spec = self.bipeds[idx].current_weapon_spec();
                                let load = w0.reserve_ammo.min(spec.mag_size);
                                self.bipeds[idx].weapons[0].mag_ammo = load;
                                self.bipeds[idx].weapons[0].reserve_ammo -= load;
                                self.ai[idx].fire_cd = spec.reload_ticks.min(255) as u8;
                                self.bipeds[idx].reload_timer = spec.reload_ticks.min(125) as u8;
                                self.ai[idx].burst_rem = 0;
                                self.audio_queue.push_3d(pack_format::SoundId::AssaultRifleReady, my_eye, 0.55);
                            } else {
                                // Out of ammo on current weapon (e.g., all 6 rockets spent) -> fall back to sidearm!
                                let mut backup = self.bipeds[idx].weapons[1];
                                if !matches!(backup.kind, crate::WeaponKind::AssaultRifle | crate::WeaponKind::Pistol)
                                    || (backup.mag_ammo == 0 && backup.reserve_ammo == 0)
                                {
                                    backup = default_mp_bot_slot(1); // Fallback M6D Pistol sidearm
                                }
                                self.bipeds[idx].weapons[0] = backup;
                                self.bipeds[idx].weapons[1] = default_mp_bot_slot(0);
                                self.bipeds[idx].active_weapon = 0;
                                self.ai[idx].weapon_kind = weapon_enum_to_ai_kind(backup.kind);
                                self.ai[idx].fire_cd = 20;
                                self.ai[idx].burst_rem = 0;
                                self.audio_queue.push_3d(pack_format::SoundId::AssaultRifleReady, my_eye, 0.5);
                            }
                            return;
                        }
                    }
                    // OpenCE `actor_combat.c:1259-1281`: playfighting AI skirmishes widen error 2x & shorten bursts 0.6x!
                    let playfight_ai = !vs_player && !is_mp_bot && self.bipeds[idx].playfight;
                    if playfight_ai {
                        spread_mul *= 2.0;
                    }
                    let pause_cd = ((base_pause_cd as f32) * pause_mul).clamp(14.0, 130.0) as u8;
                    if self.ai[idx].burst_rem == 0 {
                        let raw_b = burst_len.saturating_add(extra_burst);
                        self.ai[idx].burst_rem = if playfight_ai { ((raw_b as f32) * 0.6).max(1.0) as u8 } else { raw_b };
                    }

                    // Do not fire Rocket Launcher at self-kill point-blank range (and never fire fake bullets from it!).
                    if weapon_kind == 6 && dist <= 4.2 {
                        self.ai[idx].fire_cd = 12;
                        self.ai[idx].burst_rem = 0;
                        return;
                    }

                    let spread = base_spread * spread_mul;
                    let spread_x = (self.next_rand_f32() - 0.5) * spread;
                    let spread_y = (self.next_rand_f32() - 0.5) * spread;
                    let z_scale = if is_mp_bot && dz.abs() > 1.0 { 0.42 } else { 0.65 };
                    let spread_z = (self.next_rand_f32() - 0.5) * (spread * z_scale);
                    let horiz_d = sqrtf_approx(dx * dx + dy * dy).max(0.1);
                    self.bipeds[idx].pitch = lib_atan2(dz, horiz_d).clamp(-1.15, 1.35);
                    let len = sqrtf_approx(dx * dx + dy * dy + dz * dz).max(0.01);
                    let true_dir = [dx / len, dy / len, dz / len];
                    // Fresh pre-trigger cover check on non-scan ticks (skips duplicate raycast when
                    // `do_los_scan` already proved unobstructed LOS to this exact target on this tick!).
                    if los_verified_tid != Some(ti)
                        && (!col.tris.is_empty() || !col.prop_bytes.is_empty())
                        && self.raycast_all_blocked_ignoring_vehicle(
                            my_eye,
                            true_dir,
                            (len - 0.25).max(0.1),
                            col,
                            target_veh,
                        )
                    {
                        self.ai[idx].seen_target = false;
                        self.ai[idx].burst_rem = 0;
                        return;
                    }
                    let raw_dir = [
                        true_dir[0] + spread_x,
                        true_dir[1] + spread_y,
                        true_dir[2] + spread_z,
                    ];
                    let rlen = sqrtf_approx(raw_dir[0] * raw_dir[0] + raw_dir[1] * raw_dir[1] + raw_dir[2] * raw_dir[2]).max(1e-4);
                    let dir = [raw_dir[0] / rlen, raw_dir[1] / rlen, raw_dir[2] / rlen];

                    let pkind = if weapon_kind == 6 {
                        ProjectileKind::Rocket
                    } else if weapon_kind == 5 {
                        ProjectileKind::Needle
                    } else if weapon_kind == 2 || weapon_kind == 3 {
                        ProjectileKind::PlasmaBolt
                    } else {
                        ProjectileKind::Bullet
                    };
                    let pvel = [dir[0] * bolt_speed, dir[1] * bolt_speed, dir[2] * bolt_speed];
                    let life_ticks: u16 = ((eff_ai_fire_wu / bolt_speed.max(1.0)) * 30.0).clamp(12.0, 180.0) as u16;
                    let muzzle = match self.safe_muzzle_pos(my_eye, dir, 0.35, 0.08, col) {
                        Ok(m) => {
                            if weapon_kind == 7 {
                                // M90 Shotgun: tight 5-pellet CQB spread for Spartans, wider erratic hip-fire for Flood
                                let p_cone = if is_flood_combat_actor(actor_kind) { 0.24 } else { 0.14 };
                                let pz_cone = if is_flood_combat_actor(actor_kind) { 0.16 } else { 0.10 };
                                for _ in 0..5 {
                                    let px = dir[0] + (self.next_rand_f32() - 0.5) * p_cone;
                                    let py = dir[1] + (self.next_rand_f32() - 0.5) * p_cone;
                                    let pz = dir[2] + (self.next_rand_f32() - 0.5) * pz_cone;
                                    let pl = sqrtf_approx(px * px + py * py + pz * pz).max(1e-4);
                                    let pv = [px / pl * bolt_speed, py / pl * bolt_speed, pz / pl * bolt_speed];
                                    let _ = self.spawn_projectile(ProjectileKind::Bullet, idx as u16, m, pv, life_ticks);
                                }
                            } else {
                                let _ = self.spawn_projectile(pkind, idx as u16, m, pvel, life_ticks);
                            }
                            m
                        }
                        Err(wh) => {
                            self.spawn_particle(
                                wh.point,
                                [wh.normal[0] * 0.8, wh.normal[1] * 0.8, wh.normal[2] * 0.8],
                                0xFFE0_E0E0,
                                0.045,
                                4,
                            );
                            wh.point
                        }
                    };
                    if (self.tick_count & 7) == 0 {
                        self.emit_sound(muzzle, 26.0, my_team);
                    }
                    if weapon_kind == 4 {
                        let trail_cap = self.raycast_all(muzzle, dir, 16.0, col).map_or(16.0, |h| h.t);
                        for si in 1..=5usize {
                            let d_s = (si as f32) * 3.0;
                            if d_s >= trail_cap {
                                break;
                            }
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
                        6 => pack_format::SoundId::RocketFire,
                        7 => pack_format::SoundId::ShotgunFire,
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

                    // Deduct authentic magazine/battery ammo for MP bots; enforce real reload delay & sidearm fallback!
                    if is_mp_bot {
                        let cost = if matches!(weapon_kind, 2 | 3) { 3u16 } else { 1u16 };
                        let w0 = &mut self.bipeds[idx].weapons[0];
                        w0.mag_ammo = w0.mag_ammo.saturating_sub(cost);
                        if w0.mag_ammo == 0 {
                            let w0_copy = *w0;
                            if w0_copy.reserve_ammo > 0 {
                                let spec = self.bipeds[idx].current_weapon_spec();
                                let load = w0_copy.reserve_ammo.min(spec.mag_size);
                                self.bipeds[idx].weapons[0].mag_ammo = load;
                                self.bipeds[idx].weapons[0].reserve_ammo -= load;
                                self.ai[idx].fire_cd = spec.reload_ticks.min(255) as u8;
                                self.bipeds[idx].reload_timer = spec.reload_ticks.min(125) as u8;
                                self.ai[idx].burst_rem = 0;
                                self.audio_queue.push_3d(pack_format::SoundId::AssaultRifleReady, muzzle, 0.55);
                            } else {
                                // Magazine & reserve completely dry -> swap back to backup AR/Pistol!
                                let mut backup = self.bipeds[idx].weapons[1];
                                if !matches!(backup.kind, crate::WeaponKind::AssaultRifle | crate::WeaponKind::Pistol)
                                    || (backup.mag_ammo == 0 && backup.reserve_ammo == 0)
                                {
                                    backup = default_mp_bot_slot(1);
                                }
                                self.bipeds[idx].weapons[0] = backup;
                                self.bipeds[idx].weapons[1] = default_mp_bot_slot(0);
                                self.bipeds[idx].active_weapon = 0;
                                self.ai[idx].weapon_kind = weapon_enum_to_ai_kind(backup.kind);
                                self.ai[idx].fire_cd = 20;
                                self.ai[idx].burst_rem = 0;
                            }
                        }
                    }
                }
            }
        }
    }

    /// OpenCE `actor_firing_position.c`: species-aware combat range scoring + cheap LOS occlusion evaluation!
    fn pick_firing_pos(
        &self,
        idx: usize,
        target_pos: [f32; 3],
        fps: &[PackFiringPos],
        want_cover: bool,
        col: CollisionWorld<'_>,
    ) -> Option<usize> {
        let start = self.ai[idx].fp_slice_start as usize;
        let count = self.ai[idx].fp_slice_count as usize;
        if count == 0 || start >= fps.len() {
            return None;
        }
        let end = (start + count).min(fps.len());
        // Hysteresis cache: keep the already-chosen firing/cover position for 24 ticks (~0.8s)
        // unless another squadmate claimed it (cuts 30-60 redundant full-map BSP LOS raycasts/tick on b30!).
        let cur_fp = self.ai[idx].chosen_fp;
        if cur_fp >= start as i16 && (cur_fp as usize) < end && ((self.tick_count as usize + idx * 7) % 25) != 0 {
            let mut stolen = false;
            for oi in 0..MAX_BIPEDS {
                if oi != idx && self.bipeds[oi].active && self.bipeds[oi].health > 0.0 && self.ai[oi].chosen_fp == cur_fp {
                    stolen = true;
                    break;
                }
            }
            if !stolen {
                return Some(cur_fp as usize);
            }
        }
        let my_pos = self.bipeds[idx].pos;
        let ak = self.ai[idx].actor_kind;
        let wk = self.ai[idx].weapon_kind;
        let ideal_d = if wk == 4 {
            18.0f32
        } else {
            match ak {
                ACTOR_GRUNT => 4.2f32,
                ACTOR_JACKAL => 5.5f32,
                ACTOR_ELITE => 6.5f32,
                ACTOR_HUNTER => 9.5f32,
                _ => 6.0f32,
            }
        };
        let ideal_d2 = ideal_d * ideal_d;

        // Collect top-4 geometric candidates, then test true BSP LOS occlusion cheaply (<=4 rays)!
        let mut top: [(usize, f32); 4] = [(usize::MAX, f32::MAX); 4];
        let step = ((end - start) / 32).max(1);
        let mut fi = start;
        while fi < end {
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
                let score = if want_cover {
                    d_me * 0.55 - d_tgt * 0.35
                } else {
                    d_me * 0.40 + (d_tgt - ideal_d2).abs() * 0.65
                };
                if score < top[3].1 {
                    for slot in 0..4 {
                        if score < top[slot].1 {
                            let mut k = 3;
                            while k > slot {
                                top[k] = top[k - 1];
                                k -= 1;
                            }
                            top[slot] = (fi, score);
                            break;
                        }
                    }
                }
            }
            fi += step;
        }

        let mut best: Option<(usize, f32)> = None;
        let los_col = col.without_props();
        let do_los = !los_col.tris.is_empty();
        let t_eye = [target_pos[0], target_pos[1], target_pos[2] + 0.62];
        let max_check = if self.script_vm.mission_id == 3 {
            if want_cover { 2 } else { 1 }
        } else if want_cover {
            4
        } else {
            2
        };
        for (ci, &(cand_i, base_score)) in top.iter().enumerate() {
            if cand_i == usize::MAX {
                break;
            }
            let mut score = base_score;
            if do_los && ci < max_check {
                let p = fps[cand_i].pos;
                let c_eye = [p[0], p[1], p[2] + if want_cover { 0.48 } else { 0.62 }];
                let cdx = t_eye[0] - c_eye[0];
                let cdy = t_eye[1] - c_eye[1];
                let cdz = t_eye[2] - c_eye[2];
                let cd = sqrtf_approx(cdx * cdx + cdy * cdy + cdz * cdz).max(0.1);
                let occluded = raycast_blocked_world(c_eye, [cdx / cd, cdy / cd, cdz / cd], (cd - 0.3).max(0.1), los_col);
                if want_cover && occluded {
                    score -= 32.0; // Strongly prefer genuinely LOS-occluded cover!
                } else if !want_cover && occluded {
                    score += 18.0; // Prefer firing positions with clear line-of-fire!
                }
            }
            if best.map_or(true, |(_, bs)| score < bs) {
                best = Some((cand_i, score));
            }
        }
        best.map(|(i, _)| i)
    }

    /// Authentic Halo CE Flood Carrier Form spore detonation (after proximity or lethal swell windup):
    /// bursts in a toxic green spore cloud, deals retail `c20.map` radial splash damage (stagger-chaining
    /// nearby Carriers and preventing Flood Combat resurrection), and launches 4–6 live Flood Infection Forms
    /// outward in an energetic ballistic arc inside walkable bounds!
    pub fn detonate_flood_carrier(&mut self, carrier_idx: usize, col: CollisionWorld<'_>) {
        if carrier_idx >= MAX_BIPEDS || self.ai[carrier_idx].carrier_detonated {
            return;
        }
        self.ai[carrier_idx].carrier_detonated = true;
        self.ai[carrier_idx].carrier_swell_ticks = 0;
        let cpos = self.bipeds[carrier_idx].pos;
        let cteam = self.bipeds[carrier_idx].team;
        let blast_pos = [cpos[0], cpos[1], cpos[2] + 0.45];
        self.bipeds[carrier_idx].health = 0.0;
        self.bipeds[carrier_idx].death_ticks = self.bipeds[carrier_idx].death_ticks.max(195);

        self.audio_queue.push_3d(pack_format::SoundId::FloodCarrierPop, blast_pos, 1.0);
        self.emit_sound(blast_pos, 26.0, cteam);
        self.spawn_blood_splatter_for(carrier_idx, blast_pos, true, col);

        // Toxic green spore cloud particles
        for k in 0..16usize {
            let ang = (k as f32) * (core::f32::consts::TAU / 16.0) + self.next_rand_f32() * 0.35;
            let (sa, ca) = sim_sin_cos(ang);
            let spd = 1.8 + self.next_rand_f32() * 2.5;
            let vz = 1.3 + self.next_rand_f32() * 2.1;
            // Authentic Halo CE Carrier spore burst: translucent sickly olive-ochre-brown mist!
            let col_abgr = if (k & 1) == 0 { 0xB82A_6054u32 } else { 0xA034_6E66u32 };
            self.spawn_particle(
                blast_pos,
                [ca * spd, sa * spd, vz],
                col_abgr,
                0.11 + (k as f32 % 3.0) * 0.03,
                16,
            );
        }

        // Camera rumble for nearby player
        {
            let pp = self.bipeds[self.player_index].pos;
            let pd = sqrtf_approx(dist_sq_3(pp, blast_pos));
            if pd < 7.0 {
                self.hs_vm.add_explosion_shake((1.0 - pd / 7.0) * 0.75);
            }
        }

        // Radial spore-blast splash damage (computed BEFORE spawning fresh Infection Forms!)
        const BLAST_R: f32 = 2.80;
        const CORE_R: f32 = 1.00;
        let bsp_only = col.without_props();
        for bi in 0..MAX_BIPEDS {
            if bi == carrier_idx || !self.bipeds[bi].active {
                continue;
            }
            if self.bipeds[bi].health <= 0.0 {
                // Carrier blast also permanently shreds nearby feigning Flood Combat corpses!
                if self.ai[bi].flood_feign_ticks > 0 {
                    let bpos = self.bipeds[bi].pos;
                    let (dx, dy, dz) = (bpos[0] - blast_pos[0], bpos[1] - blast_pos[1], bpos[2] - blast_pos[2]);
                    if dx * dx + dy * dy + dz * dz < BLAST_R * BLAST_R {
                        self.mutilate_feigning_flood_corpse(carrier_idx, bi, bpos, col);
                    }
                }
                continue;
            }
            let bpos = self.bipeds[bi].pos;
            let dx = bpos[0] - blast_pos[0];
            let dy = bpos[1] - blast_pos[1];
            let dz = (bpos[2] + 0.35) - blast_pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 >= BLAST_R * BLAST_R {
                continue;
            }
            let d = sqrtf_approx(d2);
            if d > 0.35 && !bsp_only.tris.is_empty() {
                let inv_d = 1.0 / d;
                if raycast_blocked_world(blast_pos, [dx * inv_d, dy * inv_d, dz * inv_d], (d - 0.25).max(0.05), bsp_only) {
                    continue;
                }
            }
            let falloff = if d <= CORE_R {
                1.0
            } else {
                let t = ((BLAST_R - d) / (BLAST_R - CORE_R)).clamp(0.0, 1.0);
                t * (0.60 + 0.40 * t)
            };
            let dmg = if self.bipeds[bi].is_player {
                42.0 * self.enemy_damage_multiplier() * falloff
            } else {
                110.0 * falloff
            };
            let ps = self.bipeds[bi].shield;
            let ph = self.bipeds[bi].health;
            self.ai[bi].flood_perma_kill = true;
            // Staggered Carrier-to-Carrier domino chain-detonation (5-tick cascade)!
            if self.ai[bi].actor_kind == ACTOR_FLOOD_CARRIER && !self.ai[bi].carrier_detonated {
                self.bipeds[bi].health = 0.0;
                if self.ai[bi].carrier_swell_ticks == 0 || self.ai[bi].carrier_swell_ticks > 5 {
                    self.ai[bi].carrier_swell_ticks = 5;
                }
                self.bipeds[bi].melee_cooldown = 18;
                self.bipeds[bi].anim_clip = pack_format::ANIM_CLIP_MELEE_RIFLE;
                self.bipeds[bi].anim_phase = 0.0;
                self.audio_queue.push_3d(pack_format::SoundId::FloodCarrierSwell, bpos, 0.95);
                if ph > 0.0 {
                    self.record_kill_and_blood(carrier_idx, bi, col);
                }
                continue;
            }
            self.bipeds[bi].apply_damage_ext(dmg, false);
            let inv_d = if d > 0.05 { 1.0 / d } else { 0.0 };
            let imp = 4.0 * falloff;
            self.bipeds[bi].vel[0] += dx * inv_d * imp;
            self.bipeds[bi].vel[1] += dy * inv_d * imp;
            self.bipeds[bi].vel[2] += (dz * inv_d + 0.45) * imp;
            self.bipeds[bi].on_ground = false;
            if bi == self.player_index {
                self.last_damage_dir = [-dx * inv_d, -dy * inv_d];
                self.last_damage_ticks = 26;
            }
            self.emit_damage_audio(bi, ps, ph);
            if ph > 0.0 && self.bipeds[bi].health <= 0.0 {
                if bi != self.player_index {
                    self.launch_explosive_death(bi, blast_pos, 0.85, 0.92);
                }
                self.record_kill_and_blood(carrier_idx, bi, col);
            }
        }

        // Eject 4–6 live Flood Infection Forms radially outward in an energetic retail `c20.map` arc (`3.0..5.4 wu/s`)!
        // `BLOATED` skull (Round 3+ on `ff_spark`): +2 extra Infection Forms per Carrier detonation (`6..=8`)!
        let bloated = self.firefight.is_flood_firefight()
            && self.firefight.has_skull(crate::firefight::FF_SKULL_CATCH);
        let want_parasites = 4 + ((self.next_rand_u32() % 3) as usize) + if bloated { 2 } else { 0 };
        let (target_pi, ppos) = if self.firefight.coop_online {
            self.nearest_firefight_human(cpos)
        } else {
            (self.player_index, self.bipeds[self.player_index].pos)
        };
        let base_ang = self.next_rand_f32() * core::f32::consts::TAU;
        for k in 0..want_parasites {
            // Respect PSP-3000 concurrency ceiling (allow small overflow for popped Carrier swarms)
            let alive_flood = (1..MAX_BIPEDS)
                .filter(|&i| self.bipeds[i].active && self.bipeds[i].health > 0.0 && self.bipeds[i].team == cteam)
                .count();
            if self.firefight.active && alive_flood >= crate::firefight::FF_MAX_CONCURRENT_ENEMIES + 6 {
                break;
            }
            let ang = base_ang + (k as f32) * (core::f32::consts::TAU / (want_parasites as f32));
            let (sa, ca) = sim_sin_cos(ang);
            let mut spos = [cpos[0] + ca * 0.45, cpos[1] + sa * 0.45, cpos[2] + 0.35];
            if !bsp_only.tris.is_empty()
                && crate::collision::check_wall_segment(cpos, spos, bsp_only).is_some()
            {
                spos = [cpos[0], cpos[1], cpos[2] + 0.35];
            }
            if self.firefight.is_flood_firefight() {
                spos[0] = spos[0].clamp(
                    crate::firefight::FF_C10_X_MIN + 0.75,
                    crate::firefight::FF_C10_X_MAX - 0.75,
                );
                spos[1] = spos[1].clamp(
                    crate::firefight::FF_C10_Y_MIN + 0.75,
                    crate::firefight::FF_C10_Y_MAX - 0.75,
                );
            }
            let spawned = match self.spawn_ai_actor(ACTOR_FLOOD_INFECTION, cteam, 255, spos, ang, 0, 0) {
                Ok(i) => Some(i),
                Err(_) => {
                    if self.reclaim_oldest_dead_ai() {
                        self.spawn_ai_actor(ACTOR_FLOOD_INFECTION, cteam, 255, spos, ang, 0, 0).ok()
                    } else {
                        None
                    }
                }
            };
            if let Some(ii) = spawned {
                let spd = 3.0 + self.next_rand_f32() * 2.4;
                let vz = 2.2 + self.next_rand_f32() * 1.1;
                self.bipeds[ii].vel = [ca * spd, sa * spd, vz];
                self.bipeds[ii].on_ground = false;
                self.bipeds[ii].sleeping = false;
                self.bipeds[ii].dropship_safe_fall_ticks = 60;
                self.ai[ii].seen_target = true;
                self.ai[ii].target_idx = target_pi as i16;
                self.ai[ii].last_known_pos = ppos;
                self.ai[ii].alert_ticks = 240;
            }
        }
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


/// Prefer nearby connected ground with a clear shot to the last known target.
/// Only the authoritative Firefight simulation searches, staggered by actor.
fn fort_firing_position(
    from: [f32; 3], target: [f32; 3], nodes: &[PackNavNode], col: CollisionWorld<'_>,
) -> Option<usize> {
    let mut best = None;
    let mut cost = f32::MAX;
    for (index, node) in nodes.iter().enumerate() {
        let p = node.centroid;
        if node.neighbor_count == 0 || (p[2] - from[2]).abs() > 1.5 { continue; }
        let dx = target[0] - p[0];
        let dy = target[1] - p[1];
        let range2 = dx * dx + dy * dy;
        if !(36.0..=256.0).contains(&range2) { continue; }
        let score = dist_sq_3(from, p) + 0.25 * range2;
        if score >= cost { continue; }
        let dz = target[2] + 0.55 - (p[2] + 0.4);
        let d = sqrtf_approx(range2 + dz * dz);
        if !raycast_blocked_world([p[0], p[1], p[2] + 0.4], [dx/d, dy/d, dz/d], d - 0.1, col) {
            cost = score;
            best = Some(index);
        }
    }
    best
}
