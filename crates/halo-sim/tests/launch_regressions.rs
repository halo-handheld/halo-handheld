use halo_sim::{checkpoint::*, collision::CollisionWorld, controls::ControlValues, World};
use pack_format::campaign::*;

#[test]
fn validate_checkpoint_before_map_change() {
    let w = World::new([0.; 3], 0.);
    let mut bytes = vec![0; CHECKPOINT_MAX_BYTES + 1];
    let n = save_checkpoint(&w, 1, 1, &mut bytes).unwrap();
    assert_eq!(checkpoint_meta(&bytes[..n]).unwrap().map_id, 1);
    assert!(checkpoint_meta(&bytes).is_none());
    assert!(checkpoint_meta(&bytes[..n - 1]).is_none());
    // Reject a v1 save even with a valid checksum and the v2 byte length.
    bytes[4..6].copy_from_slice(&1u16.to_le_bytes());
    let crc = halo_sim::controls::crc32_ieee(&bytes[..n - 4]);
    bytes[n - 4..n].copy_from_slice(&crc.to_le_bytes());
    assert!(checkpoint_meta(&bytes[..n]).is_none());
    save_checkpoint(&w, 1, 1, &mut bytes).unwrap();
    bytes[6] ^= 1;
    assert!(checkpoint_meta(&bytes[..n]).is_none());
    for (map, bsp) in [(BLOOD_GULCH_MISSION_ID, 0), (255, 0), (1, 16)] {
        save_checkpoint(&w, map, bsp, &mut bytes).unwrap();
        assert!(checkpoint_meta(&bytes[..n]).is_none());
    }
}

#[test]
fn full_scoreboard_has_distinct_names_and_select_preserves_flashlight() {
    for id in [
        BLOOD_GULCH_MISSION_ID,
        BATTLE_CREEK_MISSION_ID,
        HANG_EM_HIGH_MISSION_ID,
        CHILL_OUT_MISSION_ID,
        WIZARD_MISSION_ID,
        DAMNATION_MISSION_ID,
    ] {
        let mut w = World::new([0.; 3], 0.);
        w.script_vm.mission_id = id;
        w.mp_config.team1_bots = 8;
        w.mp_config.team2_bots = 8;
        let count = if id == BLOOD_GULCH_MISSION_ID {
            w.spawn_bloodgulch_bots()
        } else if id == BATTLE_CREEK_MISSION_ID {
            w.spawn_battlecreek_bots()
        } else if id == HANG_EM_HIGH_MISSION_ID {
            w.spawn_hangemhigh_bots()
        } else if id == CHILL_OUT_MISSION_ID {
            w.spawn_chillout_bots()
        } else if id == WIZARD_MISSION_ID {
            w.spawn_wizard_bots()
        } else {
            w.spawn_damnation_bots()
        };
        assert_eq!(count, 16);
        let mut names: Vec<_> = w.bipeds.iter()
            .filter(|b| b.active)
            .map(|b| MP_BOT_NAMES[b.name_id as usize])
            .collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 17);
        let before = w.player().flashlight;
        let input = ControlValues { flashlight: true, ..Default::default() };
        w.tick_controls_world(input, CollisionWorld::EMPTY);
        assert_eq!(w.player().flashlight, before);
    }
}

#[test]
fn campaign_spawn_respects_independent_tag_scalars() {
    for diff in Difficulty::ALL {
        let mut w = World::new([0.; 3], 0.);
        w.difficulty = diff;
        w.gameplay.diff_enemy_vitality[diff as usize] = 0.75;
        w.gameplay.diff_enemy_shield[diff as usize] = 1.5;
        let i = w.spawn_ai_actor(2, 1, 2, [0.; 3], 0., 0, 0).unwrap();
        let actor = &w.bipeds[i];
        assert_eq!((actor.health, actor.max_health), (56.25, 56.25));
        assert_eq!((actor.shield, actor.max_shield), (112.5, 112.5));
    }
}

#[test]
fn prop_collision_grid_matches_linear_scan_on_b30_pack() {
    use halo_sim::collision::{
        raycast_props, raycast_props_blocked, raycast_props_blocked_grid, raycast_props_grid,
        PropCollisionGrid, MAX_CACHED_SOLID_PROPS,
    };
    let home = std::env::var("HOME").unwrap_or_default();
    let pack_path = format!("{}/.config/ppsspp/PSP/GAME/HALO/packs/b30/props.hpak", home);
    let Ok(raw) = std::fs::read(&pack_path) else {
        return;
    };
    let mut aligned: Vec<u32> = vec![0; (raw.len() + 3) / 4];
    let prop_bytes: &[u8] = unsafe {
        let dst = aligned.as_mut_ptr() as *mut u8;
        core::ptr::copy_nonoverlapping(raw.as_ptr(), dst, raw.len());
        core::slice::from_raw_parts(dst, raw.len())
    };
    let mut grid = PropCollisionGrid::EMPTY;
    grid.rebuild(prop_bytes, 1);
    assert!(grid.valid, "b30 BSP0 PropCollisionGrid should build cleanly without overflow");
    assert!(grid.prop_count > 100 && grid.prop_count < MAX_CACHED_SOLID_PROPS);

    let origins: [[f32; 3]; 3] = [
        [-57.5, 35.0, 2.2],
        [-59.0, 27.0, 2.2],
        [-64.0, 18.0, 1.8],
    ];
    let dirs: [[f32; 3]; 4] = [
        [0.0, -1.0, -0.05],
        [-0.4, -0.9, -0.05],
        [0.6, -0.8, 0.0],
        [0.0, 0.0, -1.0],
    ];
    let mut lin_hits = 0usize;
    let mut grd_hits = 0usize;
    for &o in &origins {
        for &d in &dirs {
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            let nd = [d[0] / len, d[1] / len, d[2] / len];
            let mut t1 = 40.0f32;
            let mut h1 = None;
            raycast_props(o, nd, &mut t1, &mut h1, prop_bytes, 1);
            let mut t2 = 40.0f32;
            let mut h2 = None;
            raycast_props_grid(o, nd, &mut t2, &mut h2, prop_bytes, 1, Some(&grid));
            if h1.is_some() { lin_hits += 1; }
            if h2.is_some() { grd_hits += 1; }
            if let (Some(a), Some(b)) = (h1, h2) {
                assert!((a.t - b.t).abs() < 0.5, "hit distance mismatch: lin={} grd={}", a.t, b.t);
            }
            let blk1 = raycast_props_blocked(o, nd, 40.0, prop_bytes, 1);
            let blk2 = raycast_props_blocked_grid(o, nd, 40.0, prop_bytes, 1, Some(&grid));
            assert_eq!(blk1, blk2, "occlusion mismatch for o={:?} d={:?}", o, nd);
        }
    }
    assert_eq!(lin_hits, grd_hits, "hit count mismatch between linear and gridded prop raycasts");
}


#[test]
fn bloodgulch_real_map_warthog_drives_bounces_and_never_clips() {
    use halo_sim::collision::{raycast_world, CollisionWorld, PropCollisionGrid};
    use halo_sim::controls::ControlValues;
    use halo_sim::vehicle::VehicleKind;
    use halo_sim::World;

    let home = std::env::var("HOME").unwrap_or_default();
    let lvl_path = format!("{}/.config/ppsspp/PSP/GAME/HALO/packs/bloodgulch/bsp0.hpak", home);
    let prop_path = format!("{}/.config/ppsspp/PSP/GAME/HALO/packs/bloodgulch/props.hpak", home);
    let Ok(lvl_raw) = std::fs::read(&lvl_path) else {
        return;
    };
    let mut lvl_aligned: Vec<u32> = vec![0; (lvl_raw.len() + 3) / 4];
    let lvl_bytes: &[u8] = unsafe {
        let dst = lvl_aligned.as_mut_ptr() as *mut u8;
        core::ptr::copy_nonoverlapping(lvl_raw.as_ptr(), dst, lvl_raw.len());
        core::slice::from_raw_parts(dst, lvl_raw.len())
    };
    let hdr = pack_format::parse_header(lvl_bytes).expect("valid bloodgulch bsp0.hpak");
    let (chdr, cells, tris) = pack_format::pack_collision(lvl_bytes, hdr).expect("valid collision");

    let prop_raw = std::fs::read(&prop_path).unwrap_or_default();
    let mut prop_aligned: Vec<u32> = vec![0; (prop_raw.len() + 3) / 4];
    let prop_bytes: &[u8] = if !prop_raw.is_empty() {
        unsafe {
            let dst = prop_aligned.as_mut_ptr() as *mut u8;
            core::ptr::copy_nonoverlapping(prop_raw.as_ptr(), dst, prop_raw.len());
            core::slice::from_raw_parts(dst, prop_raw.len())
        }
    } else {
        &[]
    };
    let mut pgrid = PropCollisionGrid::EMPTY;
    if !prop_bytes.is_empty() {
        pgrid.rebuild(prop_bytes, 0xFFFF);
    }
    let mut col = CollisionWorld::from_pack(chdr, cells, tris);
    if !prop_bytes.is_empty() {
        col = col.with_props(prop_bytes, 0xFFFF);
        if pgrid.valid {
            col = col.with_prop_grid(&pgrid);
        }
    }

    // Check ground heights at Blood Gulch Red & Blue Warthog spawns + parked settling!
    for &(sx, sy) in &[(88.5f32, -145.5f32), (49.5f32, -90.5f32), (82.0f32, -142.0f32), (56.0f32, -96.0f32)] {
        let gz = raycast_world([sx, sy, 8.0], [0.0, 0.0, -1.0], 20.0, col).map(|h| h.point[2]);
        eprintln!("[BG_GROUND] ({sx}, {sy}) -> ground_z={gz:?}");
    }

    // Drive down the open Blood Gulch valley from [56.0, -96.0] toward Blue Base [86.0, -142.0]!
    let start_z = raycast_world([56.0, -96.0, 8.0], [0.0, 0.0, -1.0], 20.0, col)
        .map_or(0.5, |h| h.point[2] + 0.08);
    let drive_yaw = (-142.0f32 - (-96.0)).atan2(86.0 - 56.0);
    let mut w = World::new([56.0, -96.0, start_z], drive_yaw);
    let vi = w.spawn_vehicle(VehicleKind::Warthog, [56.0, -96.0, start_z], drive_yaw).unwrap();
    w.vehicles[vi].seats[0] = 0;
    w.bipeds[0].yaw = drive_yaw;

    let mut max_spd = 0.0f32;
    let mut max_pitch = 0.0f32;
    let mut max_roll = 0.0f32;
    let mut air_ticks = 0u32;
    let mut susp_events = 0u32;
    let start_pos = w.vehicles[vi].pos;

    for t in 0..210 {
        // Test planted driving across hills AND gentle S-turn weaving so it never tumbles/flies!
        if t >= 90 && t < 135 {
            w.bipeds[0].yaw = drive_yaw + 0.55;
        } else if t >= 135 && t < 180 {
            w.bipeds[0].yaw = drive_yaw - 0.45;
        } else {
            w.bipeds[0].yaw = drive_yaw;
        }
        w.tick_controls_world(ControlValues { move_forward: 1.0, ..Default::default() }, col);
        let v = &w.vehicles[vi];
        assert!(v.pos[0].is_finite() && v.pos[1].is_finite() && v.pos[2].is_finite(), "NaN pos at t={t}");
        assert!(v.pos[2] > -8.0 && v.pos[2] < 40.0, "Warthog fell out of Blood Gulch at t={t}: pos={:?}", v.pos);
        assert!(!v.is_flipped(), "Warthog must not flip during normal Blood Gulch driving/turns at t={t}! up={:?}", v.up);
        let spd = (v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]).sqrt();
        if spd > max_spd { max_spd = spd; }
        if v.pitch.abs() > max_pitch { max_pitch = v.pitch.abs(); }
        if v.roll.abs() > max_roll { max_roll = v.roll.abs(); }
        if !v.on_ground && t > 15 { air_ticks += 1; }
        if w.audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::WarthogSuspension) {
            susp_events += 1;
        }

    }
    let end_pos = w.vehicles[vi].pos;
    let dist = ((end_pos[0] - start_pos[0]).powi(2) + (end_pos[1] - start_pos[1]).powi(2)).sqrt();
    eprintln!(
        "[BG_HOG] dist={dist:.1}wu max_spd={max_spd:.2}wu/s max_pitch={max_pitch:.2}rad max_roll={max_roll:.2}rad air_ticks={air_ticks} susp={susp_events} end_pos={end_pos:?}"
    );
    assert!(max_spd >= 5.5 && max_spd <= 8.2, "Blood Gulch Warthog should cruise heavier/slower (5.5..8.2 wu/s), got {max_spd:.2}");
    assert!(dist >= 28.0, "Blood Gulch Warthog must cross >= 28 wu in 7s! got {dist:.1}");
    assert!(max_pitch > 0.06, "Blood Gulch terrain must pitch the Warthog chassis naturally! max_pitch={max_pitch:.3}");
    assert!(max_roll < 0.75, "Warthog must lean realistically without rolling uncontrollably! max_roll={max_roll:.3}");
    assert!(air_ticks <= 25, "Warthog must stay planted rather than flying skyward on hills! air_ticks={air_ticks}");

    // Verify ALL 8 Blood Gulch MP vehicles (Warthogs, Ghosts, Scorpions, Banshees) spawn strictly
    // on open ground — NEVER on top of Red/Blue Base roofs (z >= 1.50) or overlapping each other!
    let mut vw = World::new([65.0, -118.0, 2.0], 0.0);
    vw.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
    vw.spawn_bloodgulch_mp_vehicles();
    for (vi, (kind, sp, _yaw)) in halo_sim::vehicle::BLOOD_GULCH_MP_VEHICLES.iter().enumerate() {
        let sky_hit = raycast_world([sp[0], sp[1], 12.0], [0.0, 0.0, -1.0], 24.0, col)
            .expect("Blood Gulch vehicle spawn must have solid ground below");
        let local_hit = raycast_world([sp[0], sp[1], sp[2] + 0.8], [0.0, 0.0, -1.0], 6.0, col)
            .expect("Blood Gulch vehicle spawn must hit ground locally");
        eprintln!(
            "[BG_VEH {vi}] {kind:?} spawn=({:.2},{:.2},{:.2}) sky_z={:.2} local_z={:.2}",
            sp[0], sp[1], sp[2], sky_hit.point[2], local_hit.point[2]
        );
        assert!(
            (sky_hit.point[2] - local_hit.point[2]).abs() < 0.08,
            "Vehicle {vi} ({kind:?}) at {:?} must be under open sky (not under/on roof! sky={:.2} local={:.2})",
            sp, sky_hit.point[2], local_hit.point[2]
        );
        assert!(
            sky_hit.point[2] < 1.15,
            "Vehicle {vi} ({kind:?}) at {:?} must spawn on open ground (z<1.15), NOT on a base rooftop (sky_z={:.2})!",
            sp, sky_hit.point[2]
        );
        if *kind == VehicleKind::Ghost {
            for &(ox, oy) in &[(1.0f32, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                let ring_z = raycast_world([sp[0] + ox, sp[1] + oy, 12.0], [0.0, 0.0, -1.0], 24.0, col)
                    .map(|h| h.point[2])
                    .unwrap_or(99.0);
                assert!(
                    ring_z < 1.15,
                    "Ghost {vi} perimeter ({:.2},{:.2}) hits high structure/roof z={ring_z:.2}!",
                    sp[0] + ox, sp[1] + oy
                );
            }
        }
    }
    for _ in 0..90 {
        vw.step_vehicles(ControlValues::default(), col);
    }
    for (vi, v) in vw.vehicles.iter().enumerate() {
        if !v.active {
            continue;
        }
        eprintln!(
            "[BG_VEH_SETTLED {vi}] {:?} pos=({:.2},{:.2},{:.2}) ground_z={:.2} on_ground={}",
            v.kind, v.pos[0], v.pos[1], v.pos[2], v.ground_z, v.on_ground
        );
        assert!(
            v.pos[2] < 1.35 && v.pos[2] > -2.0,
            "Settled Blood Gulch vehicle {vi} ({:?}) must rest on ground (not roof/void), got pos={:?}",
            v.kind, v.pos
        );
        let sp = halo_sim::vehicle::BLOOD_GULCH_MP_VEHICLES[vi].1;
        let drift = ((v.pos[0] - sp[0]).powi(2) + (v.pos[1] - sp[1]).powi(2)).sqrt();
        assert!(
            drift < 1.5,
            "Parked vehicle {vi} ({:?}) drifted {:.2} wu off spawn {:?}",
            v.kind, drift, sp
        );
    }
    for i in 0..halo_sim::vehicle::BLOOD_GULCH_MP_VEHICLES.len() {
        for j in (i + 1)..halo_sim::vehicle::BLOOD_GULCH_MP_VEHICLES.len() {
            let a = vw.vehicles[i].pos;
            let b = vw.vehicles[j].pos;
            let d = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
            assert!(
                d >= 3.5,
                "Blood Gulch vehicles {i} ({:?}) and {j} ({:?}) too close ({d:.2} wu)!",
                vw.vehicles[i].kind, vw.vehicles[j].kind
            );
        }
    }
}
