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
