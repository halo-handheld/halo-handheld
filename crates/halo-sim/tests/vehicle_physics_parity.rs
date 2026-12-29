//! Retail Halo CE Blam! Vehicle Physics Parity Integration Tests:
//! - Ghost (`update_alien_scout_physics`, `ghost_mp.vehi` / `ghost.phys`)
//! - Banshee (`update_alien_fighter_physics_new`, `banshee.vehi` / `banshee.phys`)
//! - Scorpion (`update_human_tank_physics`, `scorpion_mp.vehi` / `scorpion.phys`)
//! - Warthog (15-mass-point rigid body sanity) + Zero NaN / Zero Wall-Clipping / Wire Sync.

use halo_sim::collision::{make_collision_tri, CollisionWorld};
use halo_sim::controls::ControlValues;
use halo_sim::vehicle::{SeatRole, VehicleKind};
use halo_sim::{ProjectileKind, World};
use pack_format::campaign::BLOOD_GULCH_MISSION_ID;

fn assert_vehicle_finite(w: &World, vi: usize, label: &str) {
    let v = &w.vehicles[vi];
    for c in v.pos.iter().chain(v.vel.iter()).chain(v.forward.iter()).chain(v.up.iter()).chain(v.ang_vel.iter()) {
        assert!(c.is_finite(), "{label}: non-finite vector component in vehicle state: {v:?}");
    }
    assert!(
        v.yaw.is_finite()
            && v.pitch.is_finite()
            && v.roll.is_finite()
            && v.turret_yaw.is_finite()
            && v.turret_pitch.is_finite()
            && v.hover.is_finite()
            && v.drive_speed.is_finite()
            && v.tread_turn.is_finite()
            && v.engine_rpm.is_finite(),
        "{label}: non-finite scalar in vehicle state: {v:?}"
    );
}

#[test]
fn ghost_blam_alien_scout_speed_drift_airborne_hover_and_ce_wheelie_no_h2_boost() {
    let col = CollisionWorld::from_flat(&[]);
    let mut w = World::new([0.0, 0.0, 0.0], 0.0);
    w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
    let gi = w.spawn_vehicle(VehicleKind::Ghost, [1.0, 0.0, 0.26], 0.0).unwrap();

    // 1. Parked low hover (~0.26 wu) -> boarded antigrav levitation (~0.58 wu)
    for _ in 0..20 {
        w.tick_controls_world(ControlValues::default(), col);
    }
    assert!(
        (0.20..=0.34).contains(&w.vehicles[gi].pos[2]),
        "Parked Ghost should rest low near ground, got z={:.3}",
        w.vehicles[gi].pos[2]
    );
    assert!(w.enter_nearest_vehicle(0));
    assert_eq!(w.biped_vehicle(0), Some((gi, SeatRole::Driver)));
    for _ in 0..30 {
        w.tick_controls_world(ControlValues::default(), col);
    }
    let hover_clearance = w.vehicles[gi].pos[2] - w.vehicles[gi].ground_z;
    assert!(
        (0.50..=0.68).contains(&hover_clearance),
        "Piloted Ghost should levitate at ~0.58 wu, got {hover_clearance:.3}"
    );

    // 2. Smooth momentum acceleration up to retail ~6.75 wu/s (NOT instant arcade snap!)
    let mut cv = ControlValues::default();
    cv.move_forward = 1.0;
    for _ in 0..10 {
        w.tick_controls_world(cv, col);
    }
    let spd_10 = w.vehicles[gi].speed_wu();
    assert!(
        spd_10 > 1.3 && spd_10 < 3.0,
        "Ghost should accelerate smoothly with Blam! ~5.40 wu/s^2 inertia, got 10-tick spd={spd_10:.2}"
    );
    for _ in 0..60 {
        w.tick_controls_world(cv, col);
    }
    let cruise_spd = w.vehicles[gi].speed_wu();
    assert!(
        (6.35..=6.85).contains(&cruise_spd),
        "Ghost top speed must match retail 0.225 wu/tick (~6.75 wu/s), got {cruise_spd:.2}"
    );
    let cruise_z = w.vehicles[gi].pos[2];

    // 3. NO Halo-2 boost surge on Jump / Crouch / Grenade! Instead authentic CE nose-lift wheelie:
    //    slows max speed to ~0.80x (~5.40 wu/s), pitches nose UP, adds slight hover lift, boost_cooldown == 0.
    cv.jump = true;
    for _ in 0..45 {
        w.tick_controls_world(cv, col);
        assert_eq!(
            w.vehicles[gi].boost_cooldown, 0,
            "Halo CE Ghost must NEVER activate Halo-2 boost_cooldown!"
        );
    }
    let wheelie_spd = w.vehicles[gi].speed_wu();
    let wheelie_pitch = w.vehicles[gi].pitch;
    let wheelie_z = w.vehicles[gi].pos[2];
    assert!(
        wheelie_spd < cruise_spd * 0.88 && wheelie_spd > 4.6,
        "CE Ghost wheelie must cap speed at ~0.80x (~5.40 wu/s) with ZERO boost surge! cruise={cruise_spd:.2} wheelie={wheelie_spd:.2}"
    );
    assert!(
        wheelie_pitch > 0.08,
        "CE Ghost wheelie must pitch nose clearly UP, got pitch={wheelie_pitch:.3}"
    );
    assert!(
        wheelie_z > cruise_z + 0.03,
        "CE Ghost wheelie must apply upward hover lift (cruise_z={cruise_z:.3}, wheelie_z={wheelie_z:.3})"
    );
    // Also verify Crouch triggers wheelie and throw_grenade does NOT trigger Halo-2 boost
    cv.jump = false;
    cv.throw_grenade = true;
    for _ in 0..45 {
        w.tick_controls_world(cv, col);
    }
    assert!(
        w.vehicles[gi].speed_wu() <= 6.85 && w.vehicles[gi].boost_cooldown == 0,
        "throw_grenade must NOT trigger Halo-2 boost on Ghost (spd={:.2})",
        w.vehicles[gi].speed_wu()
    );

    // 4. Signature Halo CE hover-car drift during a sharp 90-degree turn + quadratic yaw momentum!
    cv.throw_grenade = false;
    w.bipeds[0].yaw = core::f32::consts::FRAC_PI_2; // Whip look 90 deg left
    let mut peak_lat_drift = 0.0f32;
    let mut peak_yaw_rate = 0.0f32;
    for _ in 0..25 {
        w.tick_controls_world(cv, col);
        let v = &w.vehicles[gi];
        let left = v.left();
        let lat = (v.vel[0] * left[0] + v.vel[1] * left[1]).abs();
        peak_lat_drift = peak_lat_drift.max(lat);
        peak_yaw_rate = peak_yaw_rate.max(v.ang_vel[2].abs());
    }
    assert!(
        peak_lat_drift > 2.0,
        "Ghost must carry strong sideways hover-car drift during a 90-deg turn, got peak_lat={peak_lat_drift:.2}"
    );
    assert!(
        peak_yaw_rate > 0.025,
        "Ghost must build real quadratic yaw angular velocity, got peak_wz={peak_yaw_rate:.4}"
    );

    // 5. Airborne `hover` fraction ramps down smoothly off ground -> preserves horizontal momentum in midair
    w.vehicles[gi].pos[2] = 6.0;
    w.vehicles[gi].vel = [6.0, 0.0, 0.0];
    w.vehicles[gi].ang_vel = [0.0; 3];
    w.bipeds[0].yaw = core::f32::consts::PI; // Look 180 deg behind while airborne
    for _ in 0..12 {
        w.tick_controls_world(ControlValues { move_forward: 1.0, ..Default::default() }, col);
    }
    assert!(
        w.vehicles[gi].hover < 0.15,
        "Airborne Ghost hover fraction must ramp down toward 0, got hover={:.2}",
        w.vehicles[gi].hover
    );
    assert!(
        w.vehicles[gi].vel[0] > 3.5,
        "Airborne Ghost must carry momentum naturally instead of snapping on rails, got vx={:.2}",
        w.vehicles[gi].vel[0]
    );
    assert_vehicle_finite(&w, gi, "ghost_end");
}

#[test]
fn banshee_blam_alien_fighter_new_speed_no_boost_no_strafe_bank_and_drift_arc() {
    let col = CollisionWorld::from_flat(&[]);
    let mut w = World::new([0.0, 0.0, 5.0], 0.0);
    w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
    let bi = w.spawn_vehicle(VehicleKind::Banshee, [0.0, 0.0, 6.0], 0.0).unwrap();
    w.vehicles[bi].seats[0] = 0;
    w.bipeds[0].pos = [0.0, 0.0, 6.0];
    w.bipeds[0].yaw = 0.0;
    w.bipeds[0].pitch = -0.2618; // Counteract retail +15 deg pitch_bias for level straight cruise!

    // 1. Accelerate straight to retail 0.220 wu/tick (~6.60 wu/s)
    let mut cv = ControlValues::default();
    cv.move_forward = 1.0;
    for _ in 0..80 {
        w.tick_controls_world(cv, col);
    }
    let cruise_spd = w.vehicles[bi].speed_wu();
    assert!(
        (6.20..=6.80).contains(&cruise_spd),
        "Banshee top speed must match retail 0.220 wu/tick (~6.60 wu/s), got {cruise_spd:.2}"
    );

    // 2. NO Halo-2 speed boost when holding Jump!
    cv.jump = true;
    for _ in 0..35 {
        w.tick_controls_world(cv, col);
    }
    let jump_spd = w.vehicles[bi].speed_wu();
    assert!(
        jump_spd <= 6.80,
        "Halo CE Banshee must have NO Halo-2 speed boost on Jump! got spd={jump_spd:.2}"
    );
    cv.jump = false;

    // 3. NO sideways drone-strafe when holding move_right with straight look yaw!
    let y_before = w.vehicles[bi].pos[1];
    cv.move_right = 1.0;
    for _ in 0..25 {
        w.tick_controls_world(cv, col);
    }
    let lateral_drift = (w.vehicles[bi].pos[1] - y_before).abs();
    assert!(
        lateral_drift < 0.35,
        "Halo CE Banshee must NOT drone-strafe sideways on move_right! drifted y={lateral_drift:.2}"
    );
    cv.move_right = 0.0;

    // 4. Wide drifting flight arc + automatic aerodynamic bank roll during a sharp 90-degree turn!
    let x_turn_start = w.vehicles[bi].pos[0];
    w.bipeds[0].yaw = core::f32::consts::FRAC_PI_2; // Turn 90 deg left (+Y)
    let mut peak_bank_roll = 0.0f32;
    let mut peak_side_slip = 0.0f32;
    for _ in 0..30 {
        w.tick_controls_world(cv, col);
        let v = &w.vehicles[bi];
        peak_bank_roll = peak_bank_roll.max(v.roll.abs());
        // Horizontal sideways drift perpendicular to current hull yaw (not banked 3D left vector!)
        let (sy, cy) = v.yaw.sin_cos();
        let slip_lat = (-v.vel[0] * sy + v.vel[1] * cy).abs();
        peak_side_slip = peak_side_slip.max(slip_lat);
    }
    let forward_carry_x = w.vehicles[bi].pos[0] - x_turn_start;
    assert!(
        peak_bank_roll > 0.20,
        "Banshee must bank aerodynamically into turns from cross2d(desired_fwd, vel), got peak_roll={peak_bank_roll:.3}"
    );
    assert!(
        peak_side_slip > 1.2 && forward_carry_x > 2.0,
        "Banshee momentum must carry through wide drifting flight arcs (peak_side_slip={peak_side_slip:.2}, carry_x={forward_carry_x:.2})"
    );

    // 5. Reverse hover-stall (-0.90 wu/s) & neutral stall gravity sag
    w.vehicles[bi].pos = [0.0, 0.0, 10.0];
    w.bipeds[0].yaw = 0.0;
    w.bipeds[0].pitch = -0.2618;
    let mut rev = ControlValues::default();
    rev.move_forward = -1.0;
    for _ in 0..50 {
        w.tick_controls_world(rev, col);
    }
    assert!(
        w.vehicles[bi].drive_speed < -0.025 && w.vehicles[bi].drive_speed >= -0.031,
        "Banshee reverse must brake to retail -0.030 wu/tick (-0.90 wu/s) hover-stall, got {:.4}",
        w.vehicles[bi].drive_speed
    );
    let z_before_sag = w.vehicles[bi].pos[2];
    for _ in 0..35 {
        w.tick_controls_world(ControlValues::default(), col);
    }
    assert!(
        w.vehicles[bi].pos[2] < z_before_sag - 0.15,
        "Stalled Banshee with neutral throttle must gently sag under gravity (z0={z_before_sag:.2} -> z1={:.2})",
        w.vehicles[bi].pos[2]
    );

    // 6. Weapons (`[R]` twin plasma + `[L]` Fuel Rod) still fire cleanly
    let mut fire_cv = ControlValues::default();
    fire_cv.move_forward = 1.0;
    fire_cv.fire = true;
    fire_cv.throw_grenade = true;
    w.tick_controls_world(fire_cv, col);
    assert!(w.projectiles.iter().any(|p| p.active && p.kind == ProjectileKind::PlasmaBolt));
    assert!(w.projectiles.iter().any(|p| p.active && p.kind == ProjectileKind::FuelRod));
    assert_vehicle_finite(&w, bi, "banshee_end");
}

#[test]
fn scorpion_blam_human_tank_heavy_inertia_differential_treads_and_independent_turret() {
    let col = CollisionWorld::from_flat(&[]);
    let mut w = World::new([0.0, 0.0, 0.0], 0.0);
    w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
    let si = w.spawn_vehicle(VehicleKind::Scorpion, [0.0, 0.0, 0.0], 0.0).unwrap();
    w.vehicles[si].seats[0] = 0;
    w.bipeds[0].yaw = 0.0;
    w.bipeds[0].pitch = 0.0;

    // 1. Heavy 20-ton forward inertia: slow initial ramp (accel=0.002 -> 1.80 wu/s^2), reaches ~4.20 wu/s top speed
    let mut fwd = ControlValues::default();
    fwd.move_forward = 1.0;
    for _ in 0..15 {
        w.tick_controls_world(fwd, col);
    }
    let spd_15 = w.vehicles[si].speed_wu();
    assert!(
        spd_15 > 0.45 && spd_15 < 1.35,
        "Scorpion must accelerate gradually like a 20-ton tank (15-tick spd={spd_15:.2})"
    );
    for _ in 0..85 {
        w.tick_controls_world(fwd, col);
    }
    let top_fwd = w.vehicles[si].speed_wu();
    assert!(
        (3.95..=4.35).contains(&top_fwd),
        "Scorpion top forward speed must match retail 0.140 wu/tick (~4.20 wu/s), got {top_fwd:.2}"
    );

    // 2. Heavy reverse speed (~3.60 wu/s)
    let mut rev = ControlValues::default();
    rev.move_forward = -1.0;
    for _ in 0..110 {
        w.tick_controls_world(rev, col);
    }
    let top_rev = w.vehicles[si].speed_wu();
    assert!(
        (3.35..=3.75).contains(&top_rev),
        "Scorpion top reverse speed must match retail 0.120 wu/tick (~3.60 wu/s), got {top_rev:.2}"
    );

    // 3. Independent turret tracking vs heavy differential-tread hull turning
    w.vehicles[si].vel = [0.0; 3];
    w.vehicles[si].drive_speed = 0.0;
    w.vehicles[si].tread_turn = 0.0;
    w.vehicles[si].ang_vel = [0.0; 3];
    w.vehicles[si].yaw = 0.0;
    w.vehicles[si].turret_yaw = 0.0;
    w.bipeds[0].yaw = 1.20; // Look 69 deg left
    w.bipeds[0].pitch = 0.28;
    // While stationary (no forward/right input), turret slews to aim while heavy hull stays planted!
    for _ in 0..15 {
        w.tick_controls_world(ControlValues::default(), col);
    }
    assert!(
        w.vehicles[si].turret_yaw > 1.05 && w.vehicles[si].turret_pitch > 0.20,
        "Scorpion turret must track camera aim independently while hull is stopped (ty={:.2}, tp={:.2})",
        w.vehicles[si].turret_yaw,
        w.vehicles[si].turret_pitch
    );
    assert!(
        w.vehicles[si].yaw.abs() < 0.02,
        "Stationary Scorpion hull must stay planted when neutral (yaw={:.3})",
        w.vehicles[si].yaw
    );
    // Driving forward turns heavy hull smoothly toward look direction via differential treads (slower than turret)
    for _ in 0..35 {
        w.tick_controls_world(fwd, col);
    }
    assert!(
        w.vehicles[si].yaw > 0.35 && w.vehicles[si].yaw < 1.25,
        "Scorpion differential treads must smoothly turn heavy hull toward camera look (yaw={:.2})",
        w.vehicles[si].yaw
    );
    assert_vehicle_finite(&w, si, "scorpion_end");
}

#[test]
fn all_vehicles_wall_collision_safety_zero_nan_and_arena_wire_roundtrip() {
    // Build a solid box floor + solid vertical wall at x = 8.0 wu
    let floor1 = make_collision_tri([-20.0, -20.0, 0.0], [20.0, -20.0, 0.0], [20.0, 20.0, 0.0]);
    let floor2 = make_collision_tri([-20.0, -20.0, 0.0], [20.0, 20.0, 0.0], [-20.0, 20.0, 0.0]);
    let wall1 = make_collision_tri([8.0, -12.0, -1.0], [8.0, -12.0, 18.0], [8.0, 12.0, 18.0]);
    let wall2 = make_collision_tri([8.0, -12.0, -1.0], [8.0, 12.0, 18.0], [8.0, 12.0, -1.0]);
    let tris = [floor1, floor2, wall1, wall2];
    let col = CollisionWorld::from_flat(&tris);

    for kind in [
        VehicleKind::Ghost,
        VehicleKind::Banshee,
        VehicleKind::Scorpion,
        VehicleKind::Warthog,
    ] {
        let mut w = World::new([0.0, 0.0, 0.2], 0.0);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        let spawn_z = if kind == VehicleKind::Banshee { 2.5 } else { 0.25 };
        let vi = w.spawn_vehicle(kind, [2.0, 0.0, spawn_z], 0.0).unwrap();
        w.vehicles[vi].seats[0] = 0;
        w.bipeds[0].yaw = 0.0;
        w.bipeds[0].pitch = if kind == VehicleKind::Banshee { -0.2618 } else { 0.0 };

        let mut drive = ControlValues::default();
        drive.move_forward = 1.0;
        for _ in 0..90 {
            w.tick_controls_world(drive, col);
            assert_vehicle_finite(&w, vi, "wall_drive");
            assert!(
                w.vehicles[vi].pos[0] < 7.95,
                "{kind:?} clipped through solid wall at x=8.0! pos={:?}",
                w.vehicles[vi].pos
            );
        }

        // Verify ArenaVehicle wire round-trip (zero wire struct changes!)
        let snap = w.snapshot_arena_vehicles();
        assert!(snap.valid(), "{kind:?} ArenaVehicles snapshot must be valid");
        let mut client = World::new([0.0; 3], 0.0);
        client.restore_arena_vehicles_with_col(&snap, col);
        assert_eq!(client.vehicles[vi].kind, kind);
        assert_vehicle_finite(&client, vi, "wire_restore");
        if kind == VehicleKind::Ghost {
            assert_eq!(client.vehicles[vi].boost_cooldown, 0, "Replica Ghost must never fabricate Halo-2 boost");
        }
    }
}

#[test]
fn bloodgulch_real_bsp_all_four_vehicles_drive_and_fly_cleanly() {
    let Ok(packs) = std::env::var("HALO_TEST_PACKS") else {
        return;
    };
    let bsp_path = std::path::Path::new(&packs).join("bloodgulch/bsp0.hpak");
    let props_path = std::path::Path::new(&packs).join("bloodgulch/props.hpak");
    let Ok(bsp) = std::fs::read(&bsp_path) else {
        return;
    };
    let props = std::fs::read(&props_path).unwrap_or_default();
    let hdr = pack_format::validate_bsp(&bsp).unwrap();
    let (ch, cells, tris) = pack_format::pack_collision(&bsp, hdr).unwrap();
    let col = if props.is_empty() {
        CollisionWorld::from_pack(ch, cells, tris)
    } else {
        CollisionWorld::from_pack(ch, cells, tris).with_props(&props, 1)
    };

    for kind in [
        VehicleKind::Ghost,
        VehicleKind::Banshee,
        VehicleKind::Scorpion,
        VehicleKind::Warthog,
    ] {
        let mut w = World::new([68.0, -120.0, 2.0], 0.0);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        w.spawn_bloodgulch_mp_vehicles();
        let vi = w.vehicles.iter().position(|v| v.active && v.kind == kind).unwrap();
        w.bipeds[0].pos = w.vehicles[vi].pos;
        assert!(w.enter_nearest_vehicle(0), "Player must board Blood Gulch {kind:?}");
        w.bipeds[0].yaw = w.vehicles[vi].yaw;
        w.bipeds[0].pitch = if kind == VehicleKind::Banshee { 0.25 } else { 0.0 };

        let start_pos = w.vehicles[vi].pos;
        for t in 0..90 {
            if t == 45 {
                w.bipeds[0].yaw += 0.85; // Carve a turn across Blood Gulch terrain
            }
            let cv = ControlValues {
                move_forward: 1.0,
                jump: kind == VehicleKind::Ghost && t >= 65,
                ..Default::default()
            };
            w.tick_controls_world(cv, col);
            assert_vehicle_finite(&w, vi, "bloodgulch_bsp");
            assert!(
                w.vehicles[vi].pos[2] > -5.0 && w.vehicles[vi].pos[2] <= 23.6,
                "Blood Gulch {kind:?} escaped vertical bounds: pos={:?}",
                w.vehicles[vi].pos
            );
        }
        let dist = ((w.vehicles[vi].pos[0] - start_pos[0]).powi(2)
            + (w.vehicles[vi].pos[1] - start_pos[1]).powi(2))
            .sqrt();
        assert!(
            dist > 3.0,
            "Blood Gulch {kind:?} must cover real canyon ground/air cleanly (dist={dist:.2})"
        );
    }
}
