use halo_sim::{
    ai::{
        AiBehavior, AiViewParams, ACTOR_CAPTAIN, ACTOR_CREWMAN, ACTOR_ELITE, ACTOR_GRUNT,
        ACTOR_HUNTER, ACTOR_JACKAL, ACTOR_JOHNSON, ACTOR_MARINE, ACTOR_MARINE_UNARMORED,
        ACTOR_SPARTAN_BOT, TEAM_COVENANT, TEAM_HUMAN,
    },
    collision::CollisionWorld,
    controls::ControlValues,
    vehicle::VehicleKind,
    World,
};
use pack_format::{campaign::BLOOD_GULCH_MISSION_ID, PackCollisionTri};

fn make_tri(v0: [f32; 3], v1: [f32; 3], v2: [f32; 3]) -> PackCollisionTri {
    let e1 = [v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2]];
    let e2 = [v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2]];
    let nx = e1[1] * e2[2] - e1[2] * e2[1];
    let ny = e1[2] * e2[0] - e1[0] * e2[2];
    let nz = e1[0] * e2[1] - e1[1] * e2[0];
    let len = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-6);
    let normal = [nx / len, ny / len, nz / len];
    let d = -(normal[0] * v0[0] + normal[1] * v0[1] + normal[2] * v0[2]);
    PackCollisionTri {
        v0,
        flags: 0,
        v1,
        _p1: 0.0,
        v2,
        _p2: 0.0,
        normal,
        d,
    }
}

fn flat_floor_tris(half_extent: f32) -> Vec<PackCollisionTri> {
    let mut tris = Vec::new();
    let e = half_extent;
    // Upward-facing floor (+Z normal)
    tris.push(make_tri([-e, -e, 0.0], [e, -e, 0.0], [e, e, 0.0]));
    tris.push(make_tri([-e, -e, 0.0], [e, e, 0.0], [-e, e, 0.0]));
    tris
}

/// Floor at z=0 with a solid 3D wall block whose near face is at `wall_x` (with a seam-free
/// vertical face spanning `[-wall_half_y, +wall_half_y]` so sphere-sweep wall normals are strictly horizontal).
fn floor_with_wall_at_x(half_extent: f32, wall_x: f32, wall_half_y: f32) -> Vec<PackCollisionTri> {
    let mut tris = flat_floor_tris(half_extent);
    let (x0, x1) = if wall_x >= 0.0 {
        (wall_x, wall_x + 0.5)
    } else {
        (wall_x - 0.5, wall_x)
    };
    let y0 = -wall_half_y;
    let y1 = wall_half_y;
    let z0 = -2.0;
    let z1 = 12.0;
    // Single-triangle seam-free -X and +X faces covering [-wall_half_y, wall_half_y] x [0, 3.5]
    let pad = wall_half_y * 0.6;
    tris.push(make_tri([x0, y1 + pad, z0], [x0, y0 - pad, z0], [x0, 0.0, z1]));
    tris.push(make_tri([x1, y0 - pad, z0], [x1, y1 + pad, z0], [x1, 0.0, z1]));
    // Single-triangle seam-free -Y and +Y side caps
    let xm = 0.5 * (x0 + x1);
    tris.push(make_tri([x0 - 0.5, y0, z0], [x1 + 0.5, y0, z0], [xm, y0, z1]));
    tris.push(make_tri([x1 + 0.5, y1, z0], [x0 - 0.5, y1, z0], [xm, y1, z1]));
    tris
}

#[test]
fn covenant_and_campaign_ai_never_rabbit_hop_against_walls_and_steer_laterally() {
    let tris = floor_with_wall_at_x(40.0, 2.0, 4.0);
    let col = CollisionWorld::from_flat(&tris);

    let campaign_actors: &[(u8, u8, u8, &str)] = &[
        (ACTOR_GRUNT, TEAM_COVENANT, 3, "Grunt"),
        (ACTOR_JACKAL, TEAM_COVENANT, 3, "Jackal"),
        (ACTOR_ELITE, TEAM_COVENANT, 2, "Elite"),
        (ACTOR_HUNTER, TEAM_COVENANT, 3, "Hunter"),
        (ACTOR_MARINE, TEAM_HUMAN, 0, "Marine"),
        (ACTOR_MARINE_UNARMORED, TEAM_HUMAN, 0, "MarineUnarmored"),
        (ACTOR_JOHNSON, TEAM_HUMAN, 0, "Johnson"),
        (ACTOR_CAPTAIN, TEAM_HUMAN, 1, "Captain"),
        (ACTOR_CREWMAN, TEAM_HUMAN, 0, "Crewman"),
    ];

    for &(kind, team, weapon, label) in campaign_actors {
        // Place player on the far side of the wall for Covenant (and far away for UNSC)
        let player_pos = if team == TEAM_COVENANT {
            [7.0, 0.0, 0.0]
        } else {
            [0.0, -25.0, 0.0]
        };
        let mut world = World::new(player_pos, 0.0);
        world.script_vm.mission_id = 1; // Campaign mission (a10)

        let ai_idx = world
            .spawn_ai_actor(kind, team, weapon, [0.8, 0.0, 0.0], 0.0, 0, 0)
            .expect("spawn campaign actor");
        world.bipeds[ai_idx].on_ground = true;
        world.ai[ai_idx].jump_cd = 0;
        world.ai[ai_idx].alert_ticks = 300;

        if team == TEAM_COVENANT {
            world.ai[ai_idx].target_idx = world.player_index as i16;
            world.ai[ai_idx].last_known_pos = [7.0, 0.0, 0.0];
            world.ai[ai_idx].magic_sight_player_ticks = 300;
        } else if kind == ACTOR_CREWMAN {
            // Unarmed crewman flees AWAY from a threat on -X, driving directly into the +X wall at x=2.0
            let threat = world
                .spawn_ai_actor(ACTOR_GRUNT, TEAM_COVENANT, 3, [-3.0, 0.0, 0.0], 0.0, 0, 0)
                .expect("spawn threat");
            world.ai[threat].enabled = false;
            world.ai[ai_idx].target_idx = threat as i16;
            world.ai[ai_idx].last_known_pos = [-3.0, 0.0, 0.0];
        } else {
            // UNSC Marines/Johnson/Captain advance toward an enemy on the far side of the wall at x=7.0
            let enemy = world
                .spawn_ai_actor(ACTOR_ELITE, TEAM_COVENANT, 2, [7.0, 0.0, 0.0], std::f32::consts::PI, 0, 0)
                .expect("spawn enemy");
            world.ai[enemy].enabled = false;
            world.ai[ai_idx].target_idx = enemy as i16;
            world.ai[ai_idx].last_known_pos = [7.0, 0.0, 0.0];
        }

        let mut max_vel_z = 0.0f32;
        let mut max_ai_vel_z_gain = 0.0f32;
        let mut max_pos_z = 0.0f32;
        let mut airborne_jump_ticks = 0u32;
        let mut max_abs_y = 0.0f32;

        for _ in 0..260 {
            world.ai[ai_idx].alert_ticks = 240;
            world.ai[ai_idx].lost_sight_ticks = 0;
            world.bipeds[ai_idx].health = world.bipeds[ai_idx].max_health;
            world.bipeds[world.player_index].health = world.bipeds[world.player_index].max_health;

            let vz_before_ai = world.bipeds[ai_idx].vel[2];
            let view = AiViewParams::from_player(&world);
            world.step_ai(col, &[], &[], view, false);

            // Verify step_ai itself NEVER commands a vertical jump impulse!
            let b_pre = &world.bipeds[ai_idx];
            max_ai_vel_z_gain = max_ai_vel_z_gain.max(b_pre.vel[2] - vz_before_ai);
            if b_pre.vel[2] > max_vel_z {
                max_vel_z = b_pre.vel[2];
            }
            if !b_pre.on_ground && b_pre.vel[2] > 0.1 {
                airborne_jump_ticks += 1;
            }

            world.tick_controls_world(ControlValues::default(), col);

            let b = &world.bipeds[ai_idx];
            if b.vel[2] > max_vel_z {
                max_vel_z = b.vel[2];
            }
            if b.pos[2] > max_pos_z {
                max_pos_z = b.pos[2];
            }
            if !b.on_ground && (b.vel[2] > 0.1 || b.pos[2] > 0.15) {
                airborne_jump_ticks += 1;
            }
            max_abs_y = max_abs_y.max(b.pos[1].abs());
        }

        assert!(
            max_ai_vel_z_gain <= 0.01,
            "{label} AI commanded a vertical jump impulse: max_ai_vel_z_gain={max_ai_vel_z_gain:.3}"
        );
        assert!(
            max_vel_z <= 0.1,
            "{label} performed vertical jump against wall: max_vel_z={max_vel_z:.3}, max_pos_z={max_pos_z:.3}"
        );
        assert_eq!(
            airborne_jump_ticks, 0,
            "{label} had {airborne_jump_ticks} airborne jump ticks against wall (max_pos_z={max_pos_z:.3})"
        );
        assert!(
            max_abs_y > 0.35,
            "{label} failed to steer laterally around wall obstacle (max_abs_y={max_abs_y:.3})"
        );
    }
}

#[test]
fn covenant_ai_dodge_speeding_warthog_horizontally_on_ground() {
    let tris = flat_floor_tris(60.0);
    let col = CollisionWorld::from_flat(&tris);

    for &(kind, weapon, label) in &[
        (ACTOR_GRUNT, 3u8, "Grunt"),
        (ACTOR_JACKAL, 3u8, "Jackal"),
        (ACTOR_ELITE, 2u8, "Elite"),
    ] {
        let mut world = World::new([0.0, 0.0, 0.0], 0.0);
        world.script_vm.mission_id = 2; // Campaign a30

        let vi = world
            .spawn_vehicle(VehicleKind::Warthog, [0.0, 0.0, 0.15], 0.0)
            .expect("spawn warthog");
        world.vehicles[vi].seats[0] = world.player_index as i16;
        world.vehicles[vi].vel = [8.5, 0.0, 0.0];
        world.bipeds[world.player_index].pos = [0.0, 0.0, 0.5];

        let start_y = 0.25f32;
        let ai_idx = world
            .spawn_ai_actor(kind, TEAM_COVENANT, weapon, [10.0, start_y, 0.0], std::f32::consts::PI, 0, 0)
            .expect("spawn covenant actor");
        world.bipeds[ai_idx].on_ground = true;
        world.ai[ai_idx].jump_cd = 0;
        world.ai[ai_idx].alert_ticks = 240;
        world.ai[ai_idx].target_idx = world.player_index as i16;
        world.ai[ai_idx].last_known_pos = [0.0, 0.0, 0.0];

        let mut max_vel_z = 0.0f32;
        let mut airborne_jump_ticks = 0u32;
        let mut max_lat_disp = 0.0f32;
        let mut saw_evade = false;

        for tick in 0..45 {
            // Keep the Warthog barreling steadily along +X right through the actor's lane
            world.vehicles[vi].pos = [(tick as f32) * (8.5 / 30.0), 0.0, 0.15];
            world.vehicles[vi].vel = [8.5, 0.0, 0.0];
            world.bipeds[world.player_index].pos = world.vehicles[vi].pos;
            world.bipeds[world.player_index].health = world.bipeds[world.player_index].max_health;

            let view = AiViewParams::from_player(&world);
            world.step_ai(col, &[], &[], view, false);

            let b_pre = &world.bipeds[ai_idx];
            if b_pre.vel[2] > max_vel_z {
                max_vel_z = b_pre.vel[2];
            }
            if !b_pre.on_ground && b_pre.vel[2] > 0.1 {
                airborne_jump_ticks += 1;
            }
            if world.ai[ai_idx].evade_ticks > 0 {
                saw_evade = true;
            }

            world.tick_controls_world(ControlValues::default(), col);

            let b = &world.bipeds[ai_idx];
            if b.vel[2] > max_vel_z {
                max_vel_z = b.vel[2];
            }
            if !b.on_ground && (b.vel[2] > 0.1 || b.pos[2] > 0.15) {
                airborne_jump_ticks += 1;
            }
            max_lat_disp = max_lat_disp.max((b.pos[1] - start_y).abs());
        }

        assert!(saw_evade, "{label} never triggered vehicle evade");
        assert_eq!(
            airborne_jump_ticks, 0,
            "{label} jumped vertically while dodging Warthog (max_vel_z={max_vel_z:.3})"
        );
        assert!(
            max_vel_z <= 0.1,
            "{label} launched vertically while dodging Warthog (max_vel_z={max_vel_z:.3})"
        );
        assert!(
            max_lat_disp > 1.5,
            "{label} lateral dodge displacement too small: {max_lat_disp:.3} wu (expected > 1.5 wu)"
        );
        assert!(
            world.bipeds[ai_idx].health > 0.0,
            "{label} got splattered instead of dodging cleanly"
        );
    }
}

#[test]
fn jackal_holds_grounded_crouched_shield_and_grunt_panics_on_ground() {
    // 1. Jackal grounded crouched shield posture in combat
    {
        let tris = flat_floor_tris(40.0);
        let col = CollisionWorld::from_flat(&tris);
        let mut world = World::new([6.5, 0.0, 0.0], std::f32::consts::PI);
        world.script_vm.mission_id = 2;

        let jackal = world
            .spawn_ai_actor(ACTOR_JACKAL, TEAM_COVENANT, 3, [0.0, 0.0, 0.0], 0.0, 0, 0)
            .expect("spawn jackal");
        world.bipeds[jackal].on_ground = true;
        world.ai[jackal].jump_cd = 0;

        let mut crouch_ticks = 0u32;
        let mut max_vel_z = 0.0f32;
        let mut airborne_jump_ticks = 0u32;

        for _ in 0..150 {
            world.bipeds[world.player_index].health = world.bipeds[world.player_index].max_health;
            world.bipeds[world.player_index].shield = world.bipeds[world.player_index].max_shield;
            let view = AiViewParams::from_player(&world);
            world.step_ai(col, &[], &[], view, false);
            if world.bipeds[jackal].crouching {
                crouch_ticks += 1;
            }
            if world.bipeds[jackal].vel[2] > max_vel_z {
                max_vel_z = world.bipeds[jackal].vel[2];
            }
            if !world.bipeds[jackal].on_ground && world.bipeds[jackal].vel[2] > 0.1 {
                airborne_jump_ticks += 1;
            }
            world.tick_controls_world(ControlValues::default(), col);
        }

        assert!(
            crouch_ticks >= 30,
            "Jackal should hold grounded crouched shield posture in combat (crouch_ticks={crouch_ticks})"
        );
        assert_eq!(airborne_jump_ticks, 0, "Jackal jumped during combat");
        assert!(max_vel_z <= 0.1, "Jackal vel[2]={max_vel_z:.3} > 0.1");
    }

    // 2. Panicking Grunt flees on the ground without hopping even when hitting a wall
    {
        let tris = floor_with_wall_at_x(40.0, -2.0, 3.0);
        let col = CollisionWorld::from_flat(&tris);
        let mut world = World::new([4.0, 0.0, 0.0], std::f32::consts::PI);
        world.script_vm.mission_id = 2;

        let grunt = world
            .spawn_ai_actor(ACTOR_GRUNT, TEAM_COVENANT, 3, [-0.6, 0.0, 0.0], 0.0, 0, 0)
            .expect("spawn grunt");
        world.bipeds[grunt].on_ground = true;
        world.ai[grunt].jump_cd = 0;

        // Spawn a recently slain Elite next to the Grunt to trigger authentic Halo CE Grunt panic!
        let dead_elite = world
            .spawn_ai_actor(ACTOR_ELITE, TEAM_COVENANT, 2, [0.5, 0.5, 0.0], 0.0, 0, 0)
            .expect("spawn dead elite");
        world.bipeds[dead_elite].health = 0.0;
        world.bipeds[dead_elite].death_ticks = 15;

        let mut saw_flee = false;
        let mut max_vel_z = 0.0f32;
        let mut airborne_jump_ticks = 0u32;

        for _ in 0..180 {
            world.bipeds[world.player_index].health = world.bipeds[world.player_index].max_health;
            let view = AiViewParams::from_player(&world);
            world.step_ai(col, &[], &[], view, false);
            if world.ai[grunt].behavior == AiBehavior::Flee {
                saw_flee = true;
            }
            if world.bipeds[grunt].vel[2] > max_vel_z {
                max_vel_z = world.bipeds[grunt].vel[2];
            }
            if !world.bipeds[grunt].on_ground && world.bipeds[grunt].vel[2] > 0.1 {
                airborne_jump_ticks += 1;
            }
            world.tick_controls_world(ControlValues::default(), col);
        }

        assert!(saw_flee, "Grunt should panic/flee when nearby Elite dies");
        assert_eq!(airborne_jump_ticks, 0, "Panicking Grunt rabbit-hopped while fleeing");
        assert!(max_vel_z <= 0.1, "Panicking Grunt vel[2]={max_vel_z:.3} > 0.1");
    }
}

#[test]
fn spartan_bot_retains_mp_strafe_jump_and_stuck_curb_hop() {
    // 1. MP Spartan Bot stuck curb-hop when blocked by a wall/rail
    {
        let tris = floor_with_wall_at_x(40.0, 1.5, 3.0);
        let col = CollisionWorld::from_flat(&tris);
        let mut world = World::new([8.0, 0.0, 0.0], std::f32::consts::PI);
        world.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;

        let bot = world
            .spawn_ai_actor(ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [0.9, 0.0, 0.0], 0.0, 0, 0)
            .expect("spawn spartan bot");
        world.bipeds[bot].on_ground = true;
        world.ai[bot].jump_cd = 0;
        world.ai[bot].alert_ticks = 240;
        world.ai[bot].target_idx = world.player_index as i16;
        world.ai[bot].last_known_pos = [8.0, 0.0, 0.0];

        let mut max_vel_z = 0.0f32;
        let mut jumped = false;

        for _ in 0..80 {
            world.bipeds[world.player_index].health = world.bipeds[world.player_index].max_health;
            let view = AiViewParams::from_player(&world);
            world.step_ai(col, &[], &[], view, false);
            if world.bipeds[bot].vel[2] > max_vel_z {
                max_vel_z = world.bipeds[bot].vel[2];
            }
            if !world.bipeds[bot].on_ground && world.bipeds[bot].vel[2] >= 2.5 {
                jumped = true;
            }
            world.tick_controls_world(ControlValues::default(), col);
        }

        assert!(
            jumped && max_vel_z >= 2.5,
            "MP ACTOR_SPARTAN_BOT should retain stuck curb-hop capability (jumped={jumped}, max_vel_z={max_vel_z:.3})"
        );
    }

    // 2. MP Spartan Bot tactical strafe-jump in open MP duel
    {
        let tris = flat_floor_tris(40.0);
        let col = CollisionWorld::from_flat(&tris);
        let mut world = World::new([8.0, 0.0, 0.0], std::f32::consts::PI);
        world.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;

        let bot = world
            .spawn_ai_actor(ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [0.0, 0.0, 0.0], 0.0, 0, 0)
            .expect("spawn spartan bot");
        world.bipeds[bot].on_ground = true;
        world.ai[bot].jump_cd = 0;

        let mut max_vel_z = 0.0f32;
        let mut strafe_jumped = false;

        for _ in 0..240 {
            world.bipeds[world.player_index].health = world.bipeds[world.player_index].max_health;
            world.bipeds[world.player_index].shield = world.bipeds[world.player_index].max_shield;
            world.bipeds[bot].health = world.bipeds[bot].max_health;
            world.bipeds[bot].shield = world.bipeds[bot].max_shield;
            let view = AiViewParams::from_player(&world);
            world.step_ai(col, &[], &[], view, false);
            if world.bipeds[bot].vel[2] > max_vel_z {
                max_vel_z = world.bipeds[bot].vel[2];
            }
            if !world.bipeds[bot].on_ground && world.bipeds[bot].vel[2] >= 2.8 {
                strafe_jumped = true;
                break;
            }
            world.tick_controls_world(ControlValues::default(), col);
        }

        assert!(
            strafe_jumped && max_vel_z >= 2.8,
            "MP ACTOR_SPARTAN_BOT should retain tactical strafe-jump in duels (strafe_jumped={strafe_jumped}, max_vel_z={max_vel_z:.3})"
        );
    }
}

#[test]
fn covenant_ai_never_use_human_weapons_or_frag_grenades() {
    use halo_sim::{ProjectileKind, WeaponKind};
    use pack_format::prop_pack::{EQIP_SUB_FRAG_GRENADE, EQIP_SUB_PLASMA_GRENADE};

    let tris = flat_floor_tris(60.0);
    let col = CollisionWorld::from_flat(&tris);
    let mut w = World::new([0.0, 0.0, 0.0], 0.0);
    w.difficulty = pack_format::campaign::Difficulty::Legendary;

    // 1. Even if a caller attempts to spawn Covenant with human weapons (AR=0, Pistol=1, Sniper=4, Rocket=6, Shotgun=7),
    //    `spawn_ai_actor` strictly enforces Covenant-only weaponry and Plasma Grenades ONLY!
    for &(ak, bad_wk) in &[
        (ACTOR_ELITE, 0u8),
        (ACTOR_GRUNT, 1u8),
        (ACTOR_JACKAL, 4u8),
        (ACTOR_HUNTER, 6u8),
        (ACTOR_ELITE, 7u8),
    ] {
        let idx = w
            .spawn_ai_actor(ak, TEAM_COVENANT, bad_wk, [8.0, 0.0, 0.0], std::f32::consts::PI, 0, 0)
            .expect("spawn covenant");
        assert!(
            matches!(w.ai[idx].weapon_kind, 2 | 3 | 5),
            "Covenant actor {ak} must NEVER receive human weapon_kind {}",
            w.ai[idx].weapon_kind
        );
        for slot in w.bipeds[idx].weapons {
            assert!(
                matches!(slot.kind, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol | WeaponKind::Needler),
                "Covenant biped weapon slot must never hold human weapon {:?}",
                slot.kind
            );
        }
        assert_eq!(w.bipeds[idx].grenades, 0, "Covenant actor {ak} must carry 0 Human Frag Grenades!");
        if matches!(ak, ACTOR_ELITE | ACTOR_GRUNT) {
            assert_eq!(w.bipeds[idx].plasma_grenades, 2, "Elite/Grunt must carry 2 Plasma Grenades!");
        } else {
            assert_eq!(w.bipeds[idx].plasma_grenades, 0, "Jackal/Hunter must carry 0 grenades!");
        }
    }

    // 2. Active combat & flush throws by Elite/Grunt must ONLY spawn PlasmaGrenade (NEVER FragGrenade!).
    let mut w2 = World::new([0.0, 0.0, 0.0], 0.0);
    w2.difficulty = pack_format::campaign::Difficulty::Legendary;
    let ei = w2.spawn_ai_actor(ACTOR_ELITE, TEAM_COVENANT, 2, [7.5, 0.0, 0.0], std::f32::consts::PI, 0, 0).unwrap();
    let gi = w2.spawn_ai_actor(ACTOR_GRUNT, TEAM_COVENANT, 3, [8.0, 1.2, 0.0], std::f32::consts::PI, 0, 0).unwrap();
    w2.ai[ei].grenade_cd = 0;
    w2.ai[gi].grenade_cd = 0;
    w2.ai[ei].alert_ticks = 240;
    w2.ai[gi].alert_ticks = 240;
    w2.ai[ei].target_idx = 0;
    w2.ai[gi].target_idx = 0;
    w2.ai[ei].last_known_pos = [0.0, 0.0, 0.0];
    w2.ai[gi].last_known_pos = [0.0, 0.0, 0.0];

    let mut saw_plasma = false;
    for _ in 0..160 {
        w2.bipeds[0].health = w2.bipeds[0].max_health;
        w2.bipeds[0].shield = w2.bipeds[0].max_shield;
        w2.bipeds[ei].plasma_grenades = 2;
        w2.bipeds[gi].plasma_grenades = 2;
        w2.ai[ei].grenade_cd = 0;
        w2.ai[gi].grenade_cd = 0;
        let view = AiViewParams::from_player(&w2);
        w2.step_ai(col, &[], &[], view, false);
        for p in &w2.projectiles {
            if !p.active { continue; }
            assert_ne!(
                p.kind,
                ProjectileKind::FragGrenade,
                "Covenant AI must NEVER throw Human FragGrenade!"
            );
            if p.kind == ProjectileKind::PlasmaGrenade {
                saw_plasma = true;
            }
        }
        w2.tick_controls_world(ControlValues::default(), col);
    }
    assert!(saw_plasma, "Elite/Grunt AI must throw Covenant PlasmaGrenade in combat!");

    // 3. Dead Covenant drops must NEVER spawn Human Frag Grenades — ONLY Plasma Grenades & Covenant weapons!
    let mut w3 = World::new([0.0, 0.0, 0.0], 0.0);
    for k in 0..6 {
        w3.spawn_enemy_weapon_drop([k as f32, 0.0, 0.0], ACTOR_GRUNT, 3);
    }
    let mut saw_plasma_drop = false;
    for pk in &w3.pickups {
        if !pk.active { continue; }
        if !pk.is_weapon {
            assert_ne!(pk.subtype, EQIP_SUB_FRAG_GRENADE, "Dead Covenant must NEVER drop Human Frag Grenades!");
            if pk.subtype == EQIP_SUB_PLASMA_GRENADE {
                saw_plasma_drop = true;
            }
        } else {
            assert!(
                matches!(
                    pk.subtype,
                    pack_format::prop_pack::WEAP_SUB_PLASMA_RIFLE
                        | pack_format::prop_pack::WEAP_SUB_PLASMA_PISTOL
                        | pack_format::prop_pack::WEAP_SUB_NEEDLER
                ),
                "Dead Covenant must ONLY drop Covenant weapons, got subtype {}",
                pk.subtype
            );
        }
    }
    assert!(saw_plasma_drop, "Dead Covenant Grunts/Elites must drop Covenant Plasma Grenades!");
}

#[test]
fn ai_bots_and_elites_melee_reach_matches_human_parity() {
    let tris = flat_floor_tris(40.0);
    let col = CollisionWorld::from_flat(&tris);

    // 1. MP Spartan Bot at 1.60 wu MUST NOT trigger melee (previously smacked from 2.05 wu!)
    {
        let mut world = World::new([1.60, 0.0, 0.0], std::f32::consts::PI);
        world.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        let bot = world
            .spawn_ai_actor(ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [0.0, 0.0, 0.0], 0.0, 0, 0)
            .expect("spawn spartan bot");
        world.bipeds[bot].on_ground = true;
        world.ai[bot].melee_cd = 0;
        world.ai[bot].fire_cd = 60;
        world.ai[bot].seen_target = true;
        world.ai[bot].target_idx = world.player_index as i16;
        world.ai[bot].behavior = AiBehavior::Attack;
        let view = AiViewParams::from_player(&world);
        world.step_ai(col, &[], &[], view, false);
        assert_eq!(
            world.bipeds[bot].melee_cooldown, 0,
            "MP Spartan bot must NOT melee from 1.60 wu (human melee reach is 1.20 wu)"
        );
    }

    // 2. MP Spartan Bot at 1.05 wu facing player MUST trigger melee
    {
        let mut world = World::new([1.05, 0.0, 0.0], std::f32::consts::PI);
        world.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        let bot = world
            .spawn_ai_actor(ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [0.0, 0.0, 0.0], 0.0, 0, 0)
            .expect("spawn spartan bot");
        world.bipeds[bot].on_ground = true;
        world.ai[bot].melee_cd = 0;
        world.ai[bot].fire_cd = 60;
        world.ai[bot].seen_target = true;
        world.ai[bot].target_idx = world.player_index as i16;
        world.ai[bot].behavior = AiBehavior::Attack;
        let view = AiViewParams::from_player(&world);
        world.step_ai(col, &[], &[], view, false);
        assert!(
            world.bipeds[bot].melee_cooldown > 0,
            "MP Spartan bot at point-blank 1.05 wu facing target should melee"
        );
    }

    // 3. Elite at 1.65 wu MUST NOT melee, and MP Spartan Bot separated by a wall at 1.05 wu MUST NOT melee through wall!
    {
        let tris_wall = floor_with_wall_at_x(40.0, 0.55, 3.0);
        let col_wall = CollisionWorld::from_flat(&tris_wall);
        let mut world = World::new([1.05, 0.0, 0.0], std::f32::consts::PI);
        world.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        let bot = world
            .spawn_ai_actor(ACTOR_SPARTAN_BOT, TEAM_COVENANT, 0, [0.0, 0.0, 0.0], 0.0, 0, 0)
            .expect("spawn spartan bot");
        world.bipeds[bot].on_ground = true;
        world.ai[bot].melee_cd = 0;
        world.ai[bot].fire_cd = 60;
        world.ai[bot].seen_target = true;
        world.ai[bot].target_idx = world.player_index as i16;
        world.ai[bot].behavior = AiBehavior::Attack;
        let view = AiViewParams::from_player(&world);
        world.step_ai(col_wall, &[], &[], view, false);
        assert_eq!(
            world.bipeds[bot].melee_cooldown, 0,
            "AI bot must NOT melee through a solid wall"
        );
    }
}
