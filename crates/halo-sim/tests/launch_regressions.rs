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
    for id in [BLOOD_GULCH_MISSION_ID, BATTLE_CREEK_MISSION_ID, HANG_EM_HIGH_MISSION_ID] {
        let mut w = World::new([0.; 3], 0.);
        w.script_vm.mission_id = id;
        w.mp_config.team1_bots = 8;
        w.mp_config.team2_bots = 8;
        let count = if id == BLOOD_GULCH_MISSION_ID {
            w.spawn_bloodgulch_bots()
        } else if id == BATTLE_CREEK_MISSION_ID {
            w.spawn_battlecreek_bots()
        } else {
            w.spawn_hangemhigh_bots()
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
