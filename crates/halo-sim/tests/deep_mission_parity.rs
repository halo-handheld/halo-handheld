//! Deep End-to-End Halo CE Parity Regression Suite (`a10` Tutorial + Mission, `a30` Audio & Death Poses).

use halo_sim::{controls::ControlValues, World};
use pack_format::campaign::Difficulty;
use pack_format::prop_pack::{fnv1a_lower, parse_prop_header, prop_models, prop_names, prop_placements, PackObjectName, PROP_MODEL_BILLBOARD_LAST, PROP_MODEL_BIPED};
use pack_format::script_pack::{cut_anim_key_hash, parse_script_header, script_cut_anims, script_hud_messages, PackHudMessage};
use pack_format::{parse_header, parse_script_audio_header, parse_shared_header, shared_encounters, pack_collision, pack_pathfinding};
use std::path::Path;

const PACKS_ROOT: &str = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs";

fn read_pack(rel: &str) -> Option<Vec<u8>> {
    std::fs::read(Path::new(PACKS_ROOT).join(rel)).ok()
}

fn hmt_str(m: &PackHudMessage) -> &str {
    let end = m.text.iter().position(|&b| b == 0).unwrap_or(m.text.len());
    core::str::from_utf8(&m.text[..end]).unwrap_or("")
}

fn obj_name_str(n: &PackObjectName) -> &str {
    let end = n.name.iter().position(|&b| b == 0).unwrap_or(n.name.len());
    core::str::from_utf8(&n.name[..end]).unwrap_or("")
}

fn aim_at(from: [f32; 3], to: [f32; 3]) -> (f32, f32) {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let dz = to[2] - (from[2] + 0.62);
    let horiz = (dx * dx + dy * dy).sqrt().max(1e-4);
    (dy.atan2(dx), dz.atan2(horiz))
}

#[test]
fn deep_a10_full_tutorial_and_bridge_progression() {
    let Some(sc_bytes) = read_pack("a10/scripts.hpak") else { return };
    let Some(pr_bytes) = read_pack("a10/props.hpak") else { return };
    let Some(sh_bytes) = read_pack("a10/shared.hpak") else { return };
    let Some(sa_bytes) = read_pack("a10/script_audio.hpak") else { return };
    let Some(bsp0_bytes) = read_pack("a10/bsp0.hpak") else { return };

    // 1. Verify HMT tutorial prompt button labels match PSP Default preset (NEVER backwards `[Face Btns]` move!)
    let shdr = parse_script_header(&sc_bytes).expect("a10 script hdr");
    let hmts = script_hud_messages(&sc_bytes, shdr);
    let mut found_cryo_prompt = false;
    let mut found_look_prompt = false;
    for h in hmts {
        let msg = hmt_str(h);
        assert!(
            !msg.contains("[D-Left] to exit"),
            "Legacy [D-Left] cryo exit label leaked into HMT: {:?}",
            msg
        );
        if msg.contains("cryo-tube") {
            assert!(msg.contains("[D-Right]"), "Expected [D-Right] cryo exit prompt, got {:?}", msg);
            found_cryo_prompt = true;
        }
        if msg.contains("[Stick]") && msg.contains("look") {
            found_look_prompt = true;
        }
    }
    assert!(found_cryo_prompt && found_look_prompt, "a10 HMT prompts missing cryo or look text");

    // 2. Verify `a10_cryoexit_foley` is ONE-SHOT (is_loop == 0) and `a10_01` music is LOOPING (>= 25s)
    let (_, sa_entries) = parse_script_audio_header(&sa_bytes).expect("a10 script_audio");
    let h_cryo_foley = fnv1a_lower(b"sound\\sinomatixx_foley\\a10_cryoexit_foley");
    let h_a10_music1 = fnv1a_lower(b"levels\\a10\\music\\a10_01");
    let e_foley = sa_entries.iter().find(|e| e.name_hash == h_cryo_foley).expect("cryoexit foley");
    let e_m1 = sa_entries.iter().find(|e| e.name_hash == h_a10_music1).expect("a10_01 music");
    assert_eq!(e_foley.is_loop, 0, "a10_cryoexit_foley MUST be one-shot (is_loop=0), never infinite loop!");
    assert_eq!(e_m1.is_loop, 1, "levels\\a10\\music\\a10_01 must loop");
    assert!(e_m1.duration_ticks >= 750, "a10_01 music too short ({} ticks) — must be real loop track!", e_m1.duration_ticks);

    // 3. Boot World on `a10` Normal difficulty, skip `x10` opening cutscene cleanly, then PLAY ENTIRE TUTORIAL!
    let sh_hdr = parse_shared_header(&sh_bytes).expect("a10 shared hdr");
    let (encs, squads, spawns, fps) = shared_encounters(&sh_bytes, sh_hdr).expect("a10 encs");
    let bsp_hdr = parse_header(&bsp0_bytes).expect("a10 bsp0 hdr");
    let (ch, cc, ct) = pack_collision(&bsp0_bytes, bsp_hdr).expect("a10 col");
    let nav_nodes = pack_pathfinding(&bsp0_bytes, bsp_hdr).map(|(_, n, _)| n).unwrap_or(&[]);
    let col_world = halo_sim::collision::CollisionWorld::from_pack(ch, cc, ct);
    let phdr = parse_prop_header(&pr_bytes).expect("a10 prop hdr");
    let obj_names = prop_names(&pr_bytes, phdr);
    let prop_pls = prop_placements(&pr_bytes, phdr);

    let mut w = World::new([-55.43, 0.80, 0.0], 0.0);
    w.script_vm.mission_id = 0;
    w.difficulty = Difficulty::Normal;
    assert!(w.load_script_pack(&sc_bytes));
    w.load_props_pack(&pr_bytes, true);

    // Verify unarmed starting profile blocks weapon swap & 2X scope zoom!
    assert!(w.fp_weapon.unarmed, "a10 must start unarmed");
    let mut cv_scope = ControlValues::default();
    cv_scope.scope_zoom = true;
    cv_scope.change_weapon = true;
    w.tick_controls_world(cv_scope, halo_sim::collision::CollisionWorld::EMPTY);
    assert!(!w.player().scoped && w.player().zoom_level == 0, "Unarmed Cryo Bay player must NOT open 2x scope!");
    assert_eq!(w.player().active_weapon, 0, "Unarmed player must NOT swap weapons!");

    // Step 10 ticks into x10, then press START to skip x10 opening cutscene
    for t in 0..10 {
        w.step_hs_vm_with_motion(&sc_bytes, encs, squads, spawns, fps, obj_names, prop_pls, &pr_bytes, sa_entries, 16, t == 9);
    }
    assert!(!w.hs_vm.cinematic_active, "START skip must exit x10 cutscene");

    let gbool = |w: &World, gi: usize| (w.hs_vm.globals[gi] & 0xFF) != 0;

    // Locate the 5 Cryo Bay looking panels (`name_index` 0..4)
    let panel_pos: Vec<(u16, [f32; 3])> = (0u16..5)
        .filter_map(|ni| prop_pls.iter().find(|p| p.name_index == ni as i16).map(|p| (ni, p.pos)))
        .collect();
    assert_eq!(panel_pos.len(), 5, "a10 props.hpak must contain all 5 looking_panel_* beacons");

    let mut reached_intro = false;
    let mut reached_looking = false;
    let mut reached_health = false;
    let mut reached_action = false;
    let mut reached_moving1 = false;
    let mut reached_targeted = false;
    let mut reached_choose = false;
    let mut reached_moving2 = false;
    let mut reached_shield = false;
    let mut reached_asst_kill = false;
    let mut reached_tut_done = false;
    let mut reached_cryo_door_open = false;
    let mut reached_bridge_x20 = false;
    let mut reached_pistol_handoff = false;
    let mut saw_legacy_music_event = false;

    let cryo_door3_idx = obj_names.iter().position(|n| obj_name_str(n) == "cryo_explosion_door_3").map(|i| i as i16).unwrap_or(-1);
    assert!(cryo_door3_idx >= 0, "cryo_explosion_door_3 must exist in a10 object_names");

    let mut panel_cursor = 0usize;
    for tick in 0..8500u32 {
        let mut cv = ControlValues::default();

        if gbool(&w, 42) && !gbool(&w, 43) {
            // tutorial_looking: look left, right, up, down
            match (tick / 8) % 4 {
                0 => cv.look_yaw = 1.0,
                1 => cv.look_yaw = -1.0,
                2 => cv.look_pitch = 1.0,
                _ => cv.look_pitch = -1.0,
            }
        } else if gbool(&w, 44) && !gbool(&w, 45) && w.hs_vm.input_enabled && w.hs_vm.player_in_cryotube {
            // tutorial_action: press [D-Right] Action to trigger retail cryo-tube exit!
            if (tick % 6) == 0 {
                cv.use_action = true;
            }
        } else if gbool(&w, 45) && !gbool(&w, 46) {
            // tutorial_moving_1: walk to red_square and look at tech
            let pi = w.player_index;
            w.bipeds[pi].pos = [-57.35, -2.40, 0.04];
            if let Some(tb) = w.bipeds.iter().find(|b| b.active && !b.is_player) {
                let (ty, tp) = aim_at(w.bipeds[pi].pos, [tb.pos[0], tb.pos[1], tb.pos[2] + 0.55]);
                w.bipeds[pi].yaw = ty;
                w.bipeds[pi].pitch = tp;
            }
        } else if gbool(&w, 46) && !gbool(&w, 47) {
            // tutorial_looking_targeted: first look up at cryo_tech/tech (enc=0, sq=0) when G19==0, then aim at active looking_panel_*!
            let pi = w.player_index;
            w.bipeds[pi].pos = [-57.35, -2.40, 0.04];
            if (w.hs_vm.globals[19] & 0xFFFF) == 0 {
                if let Some(tb) = w.bipeds.iter().find(|b| b.active && !b.is_player && b.encounter_idx == 0 && b.squad_idx == 0) {
                    let (ty, tp) = aim_at(w.bipeds[pi].pos, [tb.pos[0], tb.pos[1], tb.pos[2] + 0.55]);
                    w.bipeds[pi].yaw = ty;
                    w.bipeds[pi].pitch = tp;
                }
            } else if let Some((_ni, ppos)) = panel_pos.iter().find(|(ni, _)| w.hs_vm.is_object_created(*ni)) {
                let (ty, tp) = aim_at(w.bipeds[pi].pos, *ppos);
                w.bipeds[pi].yaw = ty;
                w.bipeds[pi].pitch = tp;
            } else {
                let (_, ppos) = panel_pos[panel_cursor % 5];
                let (ty, tp) = aim_at(w.bipeds[pi].pos, ppos);
                w.bipeds[pi].yaw = ty;
                w.bipeds[pi].pitch = tp;
                if (tick % 10) == 0 { panel_cursor += 1; }
            }
        } else if gbool(&w, 47) && !gbool(&w, 48) {
            // tutorial_looking_choose: test inverted look + panels + press Accept ([D-Up] = jump)
            let pi = w.player_index;
            w.bipeds[pi].pos = [-57.35, -2.40, 0.04];
            if let Some((_ni, ppos)) = panel_pos.iter().find(|(ni, _)| w.hs_vm.is_object_created(*ni)) {
                let (ty, tp) = aim_at(w.bipeds[pi].pos, *ppos);
                w.bipeds[pi].yaw = ty;
                w.bipeds[pi].pitch = tp;
            } else if w.hs_vm.show_help_text {
                if (tick % 15) == 0 {
                    cv.jump = true; // ACT_ACCEPT = [D-Up]
                } else {
                    cv.look_pitch = if (tick & 4) == 0 { 1.0 } else { -1.0 };
                }
            }
        } else if gbool(&w, 48) && !gbool(&w, 49) {
            // tutorial_moving_2: walk to yellow_square
            let pi = w.player_index;
            w.bipeds[pi].pos = [-57.30, 2.35, 0.04];
            if let Some(tb) = w.bipeds.iter().find(|b| b.active && !b.is_player) {
                let (ty, tp) = aim_at(w.bipeds[pi].pos, [tb.pos[0], tb.pos[1], tb.pos[2] + 0.55]);
                w.bipeds[pi].yaw = ty;
                w.bipeds[pi].pitch = tp;
            }
        } else if gbool(&w, 49) && !gbool(&w, 50) {
            // tutorial_hud_shield: stand in yellow_square and press Accept ([D-Up] = jump)
            let pi = w.player_index;
            w.bipeds[pi].pos = [-57.30, 2.35, 0.04];
            if (tick % 12) == 0 {
                cv.jump = true;
            }
        } else if gbool(&w, 41) && !reached_cryo_door_open {
            if w.device_get_position(cryo_door3_idx) > 0.8 {
                reached_cryo_door_open = true;
            }
        } else if reached_cryo_door_open && !gbool(&w, 27) && !gbool(&w, 26) {
            // Walk down corridor into Bridge outer trigger volume vol[28] (-13.10, -4.20, 0.20)
            let pi = w.player_index;
            w.bipeds[pi].pos = [-13.10, -4.20, 0.20];
            w.bipeds[pi].vel = [0.0; 3];
        } else if gbool(&w, 26) && !gbool(&w, 27) {
            // Step onto the Bridge deck vol[31] (0.19, 0.00, 0.20) to meet Captain Keyes & trigger x20
            let pi = w.player_index;
            w.bipeds[pi].pos = [0.19, 0.00, 0.20];
            w.bipeds[pi].vel = [0.0; 3];
        } else if gbool(&w, 27) && !gbool(&w, 57) {
            // Leave the Bridge past vol[83] (-4.44, -0.09) -> vol[85] (-11.23, -4.17) for Pistol handoff!
            let pi = w.player_index;
            w.bipeds[pi].pos = if (tick & 32) == 0 { [-4.44, -0.09, 0.20] } else { [-11.23, -4.17, 0.20] };
            w.bipeds[pi].vel = [0.0; 3];
        }

        w.step_command_lists(&sc_bytes, nav_nodes);
        w.tick_controls_world(cv, col_world);
        if w.audio_queue.events[..w.audio_queue.count].iter().any(|e| e.sound_id == pack_format::SoundId::MusicLoop) {
            saw_legacy_music_event = true;
        }
        let skip_x20 = w.hs_vm.cinematic_active && gbool(&w, 28) && !gbool(&w, 27);
        let _acts = w.step_hs_vm_with_motion(
            &sc_bytes, encs, squads, spawns, fps, obj_names, prop_pls, &pr_bytes, sa_entries, 16, skip_x20,
        );

        if gbool(&w, 42) { reached_intro = true; }
        if gbool(&w, 43) { reached_looking = true; }
        if gbool(&w, 44) { reached_health = true; }
        if gbool(&w, 45) { reached_action = true; }
        if gbool(&w, 46) { reached_moving1 = true; }
        if gbool(&w, 47) { reached_targeted = true; }
        if gbool(&w, 48) { reached_choose = true; }
        if gbool(&w, 49) { reached_moving2 = true; }
        if gbool(&w, 50) { reached_shield = true; }
        if gbool(&w, 51) { reached_asst_kill = true; }
        if gbool(&w, 41) { reached_tut_done = true; }
        if gbool(&w, 27) { reached_bridge_x20 = true; }
        if gbool(&w, 57) && !w.fp_weapon.unarmed {
            reached_pistol_handoff = true;
            // Run 30 more ticks so encounter 9 (first Covenant squad) places cleanly!
            for _ in 0..30 {
                w.step_hs_vm_with_motion(&sc_bytes, encs, squads, spawns, fps, obj_names, prop_pls, &pr_bytes, sa_entries, 16, false);
            }
            let cov_alive = w.bipeds.iter().filter(|b| b.active && !b.is_player && b.team == 1 && b.health > 0.0).count();
            assert!(cov_alive >= 1, "Expected Covenant encounter 9 to spawn after Pistol handoff, got {}!", cov_alive);
            std::println!("  [PASS] Full a10 tutorial -> Bridge x20 -> Pistol handoff + {} Covenant enemies at tick {}!", cov_alive, tick);
            break;
        }
    }

    std::println!(
        "a10 progression: intro={} look={} health={} cryo_exit={} move1={} 5panels={} invert={} move2={} shield={} sam_kill={} tut_done={} door3_open={} x20={} pistol={}",
        reached_intro, reached_looking, reached_health, reached_action,
        reached_moving1, reached_targeted, reached_choose, reached_moving2,
        reached_shield, reached_asst_kill, reached_tut_done, reached_cryo_door_open,
        reached_bridge_x20, reached_pistol_handoff
    );

    assert!(!saw_legacy_music_event, "Legacy Phase-7 MusicLoop MUST NOT fire while retail hs_vm is loaded!");
    assert!(reached_intro, "Stuck before tutorial_introduction!");
    assert!(reached_looking, "Stuck in tutorial_looking!");
    assert!(reached_health, "Stuck in tutorial_hud_health!");
    assert!(reached_action, "Stuck in tutorial_action (cryo exit)!");
    assert!(reached_moving1, "Stuck in tutorial_moving_1 (red square)!");
    assert!(reached_targeted, "Stuck in tutorial_looking_targeted (5 Cryo calibration panels)!");
    assert!(reached_choose, "Stuck in tutorial_looking_choose (invert choice)!");
    assert!(reached_moving2, "Stuck in tutorial_moving_2 (yellow square)!");
    assert!(reached_shield, "Stuck in tutorial_hud_shield (shield recharge)!");
    assert!(reached_asst_kill, "Stuck in tutorial_asst_kill!");
    assert!(reached_tut_done, "Stuck before mark_tutorial_setup!");
    assert!(reached_cryo_door_open, "cryo_explosion_door_3 never opened after tutorial!");
    assert!(reached_bridge_x20, "Bridge x20 cutscene never completed!");
    assert!(reached_pistol_handoff, "Keyes Bridge Pistol handoff / mission_shoot never fired!");
    assert_eq!(w.wall_crossings, 0, "Zero players or NPCs may EVER cross solid BSP walls during a10 tutorial!");
}

#[test]
fn deep_a30_music_tracks_and_death_poses_parity() {
    let Some(sa_bytes) = read_pack("a30/script_audio.hpak") else { return };
    let Some(sc_bytes) = read_pack("a30/scripts.hpak") else { return };

    let (_, sa) = parse_script_audio_header(&sa_bytes).expect("a30 script_audio");
    for (path, min_ticks, want_loop) in [
        ("levels\\a30\\music\\a30_01", 900u16, 1u8),
        ("levels\\a30\\music\\a30_03", 900, 1),
        ("levels\\a30\\music\\a30_05", 1500, 1),
        ("sound\\sinomatixx\\a30_insertion_foley", 300, 0),
        ("sound\\sinomatixx\\a30_insertion_music", 500, 0),
    ] {
        let h = fnv1a_lower(path.as_bytes());
        let e = sa.iter().find(|x| x.name_hash == h).unwrap_or_else(|| panic!("missing {}", path));
        assert_eq!(e.is_loop, want_loop, "{}: wrong is_loop={}", path, e.is_loop);
        assert!(
            e.duration_ticks >= min_ticks,
            "{}: duration_ticks={} < {} (cooked wrong track!)",
            path, e.duration_ticks, min_ticks
        );
    }

    let shdr = parse_script_header(&sc_bytes).expect("a30 script hdr");
    let anims = script_cut_anims(&sc_bytes, shdr);
    for (antr, anim) in [
        ("cinematics\\animations\\marines\\x30\\x30", "death_pose_1"),
        ("cinematics\\animations\\marines\\x30\\x30", "death_pose_2"),
        ("cinematics\\animations\\pilot\\x30\\x30", "death_pose"),
    ] {
        let kh = cut_anim_key_hash(fnv1a_lower(antr.as_bytes()), fnv1a_lower(anim.as_bytes()));
        assert!(
            anims.iter().any(|c| c.key_hash == kh && c.frame_count >= 1),
            "Missing 1-frame death pose {}:{} in a30/scripts.hpak!",
            antr, anim
        );
    }
}

#[test]
fn deep_prop_lod_and_foliage_thresholds_parity() {
    // 1. Indoor `a10` compact room props (< 900 tris) MUST stay single-level crisp LOD0 (no synthetic 25% blobs!).
    if let Some(a10_pr) = read_pack("a10/props.hpak") {
        let hdr = parse_prop_header(&a10_pr).expect("a10 prop hdr");
        let models = prop_models(&a10_pr, hdr);
        for (mi, m) in models.iter().enumerate() {
            assert_eq!(m.flags & PROP_MODEL_BILLBOARD_LAST, 0, "a10 indoor model[{}] must NEVER be a 2D billboard!", mi);
            if (m.flags & PROP_MODEL_BIPED) != 0 && m.lod_count > 1 {
                assert!(
                    m.lods[0].min_px <= 26.0,
                    "a10 character model[{}] LOD0 min_px={:.1} is too aggressive (>26px drops near player!)",
                    mi, m.lods[0].min_px
                );
            }
            if m.lods[0].tri_count < 900 && (m.flags & PROP_MODEL_BIPED) == 0 && m.lod_count > 1 {
                // Only allow genuine retail multi-LOD meshes if their cutoff is tiny (far away), never aggressive indoor LODs
                assert!(
                    m.lods[0].min_px <= 18.0,
                    "a10 compact indoor prop[{}] ({} tris) has aggressive min_px={:.1}!",
                    mi, m.lods[0].tri_count, m.lods[0].min_px
                );
            }
        }
    }

    // 2. Outdoor `a30`, `b30`, `bloodgulch`: small bushes (<220 tris or radius < 1.8 wu) MUST NOT be 2D billboards;
    // large billboarded trees MUST only drop to 2D at far horizon (last-1 LOD min_px <= 10.0 px, >= 140 wu!).
    for map in ["a30", "b30", "bloodgulch"] {
        let Some(pr) = read_pack(&format!("{}/props.hpak", map)) else { continue };
        let hdr = parse_prop_header(&pr).expect("prop hdr");
        let models = prop_models(&pr, hdr);
        for (mi, m) in models.iter().enumerate() {
            if (m.flags & PROP_MODEL_BIPED) != 0 && m.lod_count > 1 {
                assert!(
                    m.lods[0].min_px <= 26.0,
                    "{} character model[{}] LOD0 min_px={:.1} too high!",
                    map, mi, m.lods[0].min_px
                );
            }
            if (m.flags & PROP_MODEL_BILLBOARD_LAST) != 0 {
                assert!(
                    m.lods[0].tri_count >= 220 && m.radius >= 1.8,
                    "{} small bush model[{}] (tris={}, r={:.2}) must stay 3D, never a spinning billboard!",
                    map, mi, m.lods[0].tri_count, m.radius
                );
                let lc = (m.lod_count as usize).max(1);
                if lc >= 2 {
                    let bb_px = m.lods[lc - 2].min_px.max(0.1);
                    let bb_dist_wu = (2.0 * m.radius * 216.0) / bb_px;
                    assert!(
                        bb_dist_wu >= 82.0,
                        "{} tree model[{}] billboard cutoff dist={:.1}wu (r={:.2}, min_px={:.1}) too close (<82 wu)!",
                        map, mi, bb_dist_wu, m.radius, bb_px
                    );
                }
            }
        }
    }
}

#[test]
fn deep_zero_wall_clipping_for_player_and_npcs() {
    use pack_format::PackCollisionTri;
    // Thin interior bulkhead wall at x = 2.0 (spanning y in [-4, 4], z in [0, 3]) + floor at z = 0
    // + orthogonal corner wall at y = 2.0 (spanning x in [-4, 4], z in [0, 3])
    let tris = [
        // Floor
        PackCollisionTri { v0: [-6.0, -6.0, 0.0], v1: [6.0, -6.0, 0.0], v2: [6.0, 6.0, 0.0], normal: [0.0, 0.0, 1.0], d: 0.0, flags: 0, _p1: 0.0, _p2: 0.0 },
        PackCollisionTri { v0: [-6.0, -6.0, 0.0], v1: [6.0, 6.0, 0.0], v2: [-6.0, 6.0, 0.0], normal: [0.0, 0.0, 1.0], d: 0.0, flags: 0, _p1: 0.0, _p2: 0.0 },
        // Thin vertical wall at x = 2.0 (facing -X)
        PackCollisionTri { v0: [2.0, -4.0, 0.0], v1: [2.0, 4.0, 0.0], v2: [2.0, 4.0, 3.0], normal: [-1.0, 0.0, 0.0], d: 2.0, flags: 0, _p1: 0.0, _p2: 0.0 },
        PackCollisionTri { v0: [2.0, -4.0, 0.0], v1: [2.0, 4.0, 3.0], v2: [2.0, -4.0, 3.0], normal: [-1.0, 0.0, 0.0], d: 2.0, flags: 0, _p1: 0.0, _p2: 0.0 },
        // Corner wall at y = 2.0 (facing -Y)
        PackCollisionTri { v0: [-4.0, 2.0, 0.0], v1: [4.0, 2.0, 3.0], v2: [4.0, 2.0, 0.0], normal: [0.0, -1.0, 0.0], d: 2.0, flags: 0, _p1: 0.0, _p2: 0.0 },
        PackCollisionTri { v0: [-4.0, 2.0, 0.0], v1: [-4.0, 2.0, 3.0], v2: [4.0, 2.0, 3.0], normal: [0.0, -1.0, 0.0], d: 2.0, flags: 0, _p1: 0.0, _p2: 0.0 },
    ];
    let col = halo_sim::collision::CollisionWorld::from_flat(&tris);
    let mut w = World::new([1.2, 1.2, 0.0], 0.0);
    // Spawn an NPC running straight into the 90-degree corner at high speed (6 wu/s!)
    let npc = w.spawn_ai_actor(0, 0, 0, [1.4, 1.4, 0.0], 0.785, 0, 0).expect("spawn npc");
    w.bipeds[npc].sleeping = false;
    w.ai[npc].enabled = false;

    for _ in 0..90 {
        w.bipeds[npc].vel[0] = 6.0;
        w.bipeds[npc].vel[1] = 6.0;
        let mut cv = ControlValues::default();
        cv.move_forward = 1.0;
        cv.move_right = 1.0;
        w.tick_controls_world(cv, col);
        assert!(w.player().pos[0] < 1.85 && w.player().pos[1] < 1.85, "Player clipped through corner wall: {:?}", w.player().pos);
        assert!(w.bipeds[npc].pos[0] < 1.85 && w.bipeds[npc].pos[1] < 1.85, "NPC clipped through corner wall: {:?}", w.bipeds[npc].pos);
    }
    assert_eq!(w.wall_crossings, 0, "Zero wall crossings allowed for Player or NPC!");
}

#[test]
fn deep_blam_prng_matches_chupathingyce() {
    // Exact ChupathingyCE `source/math/random_math.c:198`: `*seed = *seed * 1664525 + 1013904223; return *seed >> 16;`
    let mut seed = 0x1357_9BDFu32;
    let r0 = halo_sim::blam_seed_random(&mut seed);
    let expect_s0 = 0x1357_9BDFu32.wrapping_mul(1664525).wrapping_add(1013904223);
    assert_eq!(seed, expect_s0);
    assert_eq!(r0, (expect_s0 >> 16) as u16);

    let mut w = World::new([0.0, 0.0, 0.0], 0.0);
    w.rng_state = 0x1357_9BDF;
    assert_eq!(w.next_rand_u32(), r0 as u32);
    assert_eq!(w.rng_state, expect_s0);
}
