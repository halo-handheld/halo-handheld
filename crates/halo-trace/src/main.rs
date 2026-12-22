//! Mac-side tick-by-tick golden state trace exporter for `halo-sim` (Option 1 Oracle Diff).
//!
//! Emits the exact same per-tick JSONL schema as `.oracle/opence/port/linux/game/oracle_trace.c`
//! so `tools/oracle_diff.py` can pin down the exact first diverging tick against OpenCE.

use halo_sim::ai::AiViewParams;
use halo_sim::collision::CollisionWorld;
use halo_sim::World;
use pack_format::campaign::Difficulty;
use pack_format::prop_pack::{parse_prop_header, prop_names, prop_placements};
use pack_format::{
    pack_collision, pack_pathfinding, parse_header, parse_script_audio_header, parse_shared_header,
    shared_encounters, shared_scripts, InputTick,
};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

fn mission_id_for_map(map: &str) -> u8 {
    match map {
        "a10" => 0,
        "a30" => 1,
        "a50" => 2,
        "b30" => 3,
        "bloodgulch" => 10,
        "beavercreek" => 11,
        "hangemhigh" => 12,
        "chillout" => 13,
        "wizard" => 14,
        "damnation" => 15,
        _ => 0,
    }
}

fn parse_u32_auto(s: &str) -> u32 {
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).unwrap_or(0xDEADBEEF)
    } else {
        s.parse::<u32>().unwrap_or(0xDEADBEEF)
    }
}

fn load_bsp_bytes<'a>(map_dir: &Path, bsp_idx: u16, cache: &'a mut HashMap<u16, Vec<u8>>) -> Option<&'a [u8]> {
    if !cache.contains_key(&bsp_idx) {
        let p = map_dir.join(format!("bsp{}.hpak", bsp_idx));
        if let Ok(bytes) = fs::read(&p) {
            cache.insert(bsp_idx, bytes);
        }
    }
    cache.get(&bsp_idx).map(|v| v.as_slice())
}

fn decode_replay(path: &Path) -> Vec<InputTick> {
    let Ok(raw) = fs::read(path) else { return Vec::new() };
    let n = raw.len() / 8;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let off = i * 8;
        let buttons = u32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]);
        out.push(InputTick {
            buttons,
            lx: raw[off + 4],
            ly: raw[off + 5],
            _pad: [raw[off + 6], raw[off + 7]],
        });
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut map = String::from("a10");
    let mut packs_root = PathBuf::from("<HOME>/.config/ppsspp/PSP/GAME/HALO/packs");
    let mut replay_path: Option<PathBuf> = None;
    let mut out_path = PathBuf::from("/tmp/port_trace.jsonl");
    let mut seed: u32 = 0xDEADBEEF;
    let mut ticks: u32 = 600;
    let mut diff = Difficulty::Normal;
    let mut skip_cin_at: Option<u32> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--map" if i + 1 < args.len() => { map = args[i + 1].clone(); i += 2; }
            "--packs" if i + 1 < args.len() => { packs_root = PathBuf::from(&args[i + 1]); i += 2; }
            "--replay" if i + 1 < args.len() => { replay_path = Some(PathBuf::from(&args[i + 1])); i += 2; }
            "--out" if i + 1 < args.len() => { out_path = PathBuf::from(&args[i + 1]); i += 2; }
            "--seed" if i + 1 < args.len() => { seed = parse_u32_auto(&args[i + 1]); i += 2; }
            "--ticks" if i + 1 < args.len() => { ticks = args[i + 1].parse().unwrap_or(600); i += 2; }
            "--skip-cin-at" if i + 1 < args.len() => { skip_cin_at = args[i + 1].parse().ok(); i += 2; }
            "--difficulty" if i + 1 < args.len() => {
                diff = match args[i + 1].to_ascii_lowercase().as_str() {
                    "easy" => Difficulty::Easy,
                    "heroic" => Difficulty::Heroic,
                    "legendary" => Difficulty::Legendary,
                    _ => Difficulty::Normal,
                };
                i += 2;
            }
            _ => { i += 1; }
        }
    }

    let map_dir = packs_root.join(&map);
    let mut bsp_cache: HashMap<u16, Vec<u8>> = HashMap::new();
    let bsp0 = fs::read(map_dir.join("bsp0.hpak"))
        .unwrap_or_else(|e| panic!("failed to read {}/bsp0.hpak: {}", map_dir.display(), e));
    let (spawn_pos, spawn_facing) = parse_header(&bsp0)
        .and_then(|h| pack_collision(&bsp0, h))
        .map(|(ch, _, _)| (ch.spawn_pos, ch.spawn_facing))
        .unwrap_or(([0.0, 0.0, 1.0], 0.0));
    bsp_cache.insert(0, bsp0);

    let sh_bytes = fs::read(map_dir.join("shared.hpak")).unwrap_or_default();
    let pr_bytes = fs::read(map_dir.join("props.hpak")).unwrap_or_default();
    let sc_bytes = fs::read(map_dir.join("scripts.hpak")).unwrap_or_default();
    let sa_bytes = fs::read(map_dir.join("script_audio.hpak")).unwrap_or_default();

    let replay = replay_path.as_deref().map(decode_replay).unwrap_or_default();

    let mut world = World::new(spawn_pos, spawn_facing);
    world.script_vm.mission_id = mission_id_for_map(&map);
    world.difficulty = diff;
    world.rng_state = seed;
    world.hs_vm.rng_state = seed;

    if !sc_bytes.is_empty() {
        world.load_script_pack(&sc_bytes);
        world.hs_vm.rng_state = seed;
    }
    let is_mp = matches!(map.as_str(), "bloodgulch" | "beavercreek" | "hangemhigh" | "chillout" | "wizard" | "damnation");
    if !pr_bytes.is_empty() {
        world.load_props_pack(&pr_bytes, !is_mp);
    }

    let sh_hdr = if !sh_bytes.is_empty() { parse_shared_header(&sh_bytes) } else { None };
    let (encs, squads, spawns, fps) = sh_hdr
        .and_then(|h| shared_encounters(&sh_bytes, h))
        .unwrap_or((&[], &[], &[], &[]));
    let (triggers, cameras, switches, rules) = sh_hdr
        .and_then(|h| shared_scripts(&sh_bytes, h))
        .unwrap_or((&[], &[], &[], &[]));
    let phdr = if !pr_bytes.is_empty() { parse_prop_header(&pr_bytes) } else { None };
    let obj_names = phdr.map(|h| prop_names(&pr_bytes, h)).unwrap_or(&[]);
    let prop_pls = phdr.map(|h| prop_placements(&pr_bytes, h)).unwrap_or(&[]);
    let sa_entries = if !sa_bytes.is_empty() {
        parse_script_audio_header(&sa_bytes).map(|(_, e)| e).unwrap_or(&[])
    } else {
        &[]
    };

    let out_file = File::create(&out_path)
        .unwrap_or_else(|e| panic!("failed to create {}: {}", out_path.display(), e));
    let mut out = BufWriter::new(out_file);

    let mut active_bsp: u16 = 0;
    let mut prev_start = false;

    for tick in 0..=ticks {
        let pad_tick = replay.get(tick as usize).copied().unwrap_or(InputTick {
            buttons: 0,
            lx: 128,
            ly: 128,
            _pad: [0; 2],
        });
        let start_held = (pad_tick.buttons & 0x0008) != 0;
        let start_edge = (start_held && !prev_start) || (skip_cin_at == Some(tick));
        prev_start = start_held;

        // 1. Legacy BSP triggers + Retail HaloScript VM
        let hs_in_cutscene_pre = world.hs_vm.loaded && (world.hs_vm.cinematic_active || world.hs_vm.camera_control);
        let mut switch_target: Option<u16> = None;
        if !hs_in_cutscene_pre && !triggers.is_empty() {
            let leg_rules = if world.hs_vm.loaded { &[][..] } else { rules };
            let sres = world.step_scripts(
                start_edge, triggers, cameras, switches, leg_rules, encs, squads, spawns, fps,
            );
            switch_target = sres.switch_to_bsp;
        }
        if !sc_bytes.is_empty() {
            let was_in_cin = world.hs_vm.cinematic_active || world.hs_vm.letterbox || world.hs_vm.camera_control;
            let do_skip = start_edge && (world.hs_vm.ticks_executed >= 6 || skip_cin_at == Some(tick));
            let hs_acts = world.step_hs_vm_with_motion(
                &sc_bytes, encs, squads, spawns, fps, obj_names, prop_pls, &pr_bytes, sa_entries, 16, do_skip,
            );
            if let Some(sw) = hs_acts.switch_bsp {
                if sw != active_bsp && switch_target.is_none() {
                    switch_target = Some(sw);
                }
            } else if do_skip && was_in_cin && active_bsp != 0 && world.hs_vm.ticks_executed < 5000 {
                switch_target = Some(0);
            }
        }
        if let Some(tb) = switch_target {
            if tb != active_bsp && load_bsp_bytes(&map_dir, tb, &mut bsp_cache).is_some() {
                active_bsp = tb;
                world.script_vm.complete_bsp_switch(tb);
            }
        }

        // 2. Build active BSP CollisionWorld + navmesh
        let active_pack = bsp_cache.get(&active_bsp).map(|v| v.as_slice()).unwrap_or(&[]);
        let cur_bsp_mask = 1u16 << (world.script_vm.current_bsp.min(15) as u16);
        let bg_snap = world.broken_glass;
        let bg_cnt = world.broken_glass_count as usize;
        let col_world = parse_header(active_pack)
            .and_then(|h| pack_collision(active_pack, h))
            .map(|(chdr, cells, tris)| CollisionWorld::from_pack(chdr, cells, tris))
            .unwrap_or(CollisionWorld::EMPTY)
            .with_props(&pr_bytes, cur_bsp_mask)
            .with_broken_glass(&bg_snap[..bg_cnt]);
        let nav_nodes = parse_header(active_pack)
            .and_then(|h| pack_pathfinding(active_pack, h))
            .map(|(_, nodes, _)| nodes)
            .unwrap_or(&[]);

        // 3. AI + Command Lists + Cutscene/Rider Snapping + Player Pad Physics
        let cutscene_freezes = world.hs_vm.loaded && (world.hs_vm.cinematic_active || world.hs_vm.camera_control);
        if !cutscene_freezes {
            if !sc_bytes.is_empty() {
                world.step_command_lists(&sc_bytes, nav_nodes);
            }
            let ai_view = AiViewParams::from_player(&world);
            world.step_ai(col_world, nav_nodes, fps, ai_view, true);
        }
        world.snap_hs_bipeds_and_riders(&col_world, &sc_bytes, prop_pls);
        if !cutscene_freezes {
            world.tick_pad(pad_tick, col_world);
            world.step_multiplayer_slayer_with_col(Some(col_world));
        }
        // Mirror halo-psp `player_in_cryotube` scripted seat tracking (e.g. b30 Echo 419 `p-riderlf`)
        if world.hs_vm.loaded && world.hs_vm.player_in_cryotube && world.hs_vm.cryotube_name_idx >= 0 {
            let cidx = world.hs_vm.cryotube_name_idx as u16;
            if let Some((vpos, vyaw)) = world.hs_vm.resolve_obj_world_pose(cidx, prop_pls) {
                let pi = world.player_index;
                if world.script_vm.mission_id == 3 {
                    let (pfwd, pup) = world.hs_vm.get_obj_override(cidx)
                        .filter(|o| o.plane_init)
                        .map(|o| (o.plane_fwd, o.plane_up))
                        .unwrap_or_else(|| {
                            let (sy, cy) = vyaw.sin_cos();
                            ([cy, sy, 0.0], [0.0, 0.0, 1.0])
                        });
                    let pleft = [
                        pup[1]*pfwd[2] - pup[2]*pfwd[1],
                        pup[2]*pfwd[0] - pup[0]*pfwd[2],
                        pup[0]*pfwd[1] - pup[1]*pfwd[0],
                    ];
                    let off = [0.510f32, 0.575f32, 1.060f32];
                    let eye = [
                        vpos[0] + pfwd[0]*off[0] + pleft[0]*off[1] + pup[0]*off[2],
                        vpos[1] + pfwd[1]*off[0] + pleft[1]*off[1] + pup[1]*off[2],
                        vpos[2] + pfwd[2]*off[0] + pleft[2]*off[1] + pup[2]*off[2],
                    ];
                    world.bipeds[pi].pos = [eye[0], eye[1], (eye[2] - 0.62).max(vpos[2])];
                    world.bipeds[pi].vel = [0.0; 3];
                    world.bipeds[pi].on_ground = true;
                    // Look aft out the open troop-bay ramp
                    let lf = [-0.946f32, -0.313f32, -0.100f32];
                    let wf = [
                        pfwd[0]*lf[0] + pleft[0]*lf[1] + pup[0]*lf[2],
                        pfwd[1]*lf[0] + pleft[1]*lf[1] + pup[1]*lf[2],
                        pfwd[2]*lf[0] + pleft[2]*lf[1] + pup[2]*lf[2],
                    ];
                    world.bipeds[pi].yaw = wf[1].atan2(wf[0]);
                    world.bipeds[pi].pitch = wf[2].clamp(-0.99, 0.99).asin();
                } else {
                    world.bipeds[pi].pos = vpos;
                    world.bipeds[pi].yaw = vyaw;
                    world.bipeds[pi].vel = [0.0; 3];
                }
            }
        }

        // 4. Emit golden JSONL row matching OpenCE oracle_trace.c schema 1:1
        let pl = &world.bipeds[world.player_index];
        let cin_active = if world.hs_vm.cinematic_active { 1 } else { 0 };
        let lb_active = if world.hs_vm.letterbox { 1 } else { 0 };
        let inp_en = if world.hs_vm.input_enabled && !world.hs_vm.player_suspended { 1 } else { 0 };

        let (cam_pos, cam_fwd, cam_fov) = if world.hs_vm.camera_control {
            // Exact OpenCE `matrix4x3_rotation_from_angles` (matrix_math.c:674-685, matching halo-psp/src/main.rs:2033)
            let cy = world.hs_vm.cam_orient[0];
            let cp = world.hs_vm.cam_orient[1];
            let cr = world.hs_vm.cam_orient[2];
            let (sy, cya) = cy.sin_cos();
            let (sp, cpa) = cp.sin_cos();
            let (sr, cra) = cr.sin_cos();
            let f = [cya * cpa, sy * cra - cya * sp * sr, cya * sp * cra + sy * sr];
            (world.hs_vm.cam_pos, f, world.hs_vm.cam_fov)
        } else {
            let eye_h = if pl.crouching { 0.38 } else { 0.62 };
            let f = [pl.pitch.cos() * pl.yaw.cos(), pl.pitch.cos() * pl.yaw.sin(), pl.pitch.sin()];
            ([pl.pos[0], pl.pos[1], pl.pos[2] + eye_h], f, if pl.scoped { 35.0 } else { 70.0 })
        };
        let in_veh = if world.hs_vm.player_in_cryotube || world.vehicles.iter().any(|v| v.active && v.seats.contains(&(world.player_index as i16))) { 1 } else { 0 };

        write!(
            out,
            "{{\"tick\":{},\"rng_seed\":{},\"bsp\":{},\"cin\":{},\"lb\":{},\"inp\":{},\
            \"wall_crossings\":{},\"wall_blocks\":{},\
            \"cam\":{{\"pos\":[{:.4},{:.4},{:.4}],\"fwd\":[{:.4},{:.4},{:.4}],\"fov\":{:.2}}},\
            \"player\":{{\"pos\":[{:.4},{:.4},{:.4}],\"vel\":[{:.4},{:.4},{:.4}],\"yaw\":{:.4},\"pitch\":{:.4},\"hp\":{:.2},\"sh\":{:.2},\"crouch\":{},\"veh\":{}}},\"globals\":[",
            tick,
            world.rng_state,
            active_bsp,
            cin_active,
            lb_active,
            inp_en,
            world.wall_crossings,
            world.wall_blocks,
            cam_pos[0], cam_pos[1], cam_pos[2],
            cam_fwd[0], cam_fwd[1], cam_fwd[2],
            cam_fov,
            pl.pos[0], pl.pos[1], pl.pos[2],
            pl.vel[0], pl.vel[1], pl.vel[2],
            pl.yaw, pl.pitch,
            pl.health, pl.shield,
            if pl.crouching { 1 } else { 0 },
            in_veh,
        ).unwrap();

        let gcnt = (world.hs_vm.global_count as usize).min(128);
        for gi in 0..gcnt {
            if gi > 0 {
                out.write_all(b",").unwrap();
            }
            write!(out, "{}", world.hs_vm.globals[gi] as i32).unwrap();
        }
        out.write_all(b"],\"bipeds\":[").unwrap();

        let mut first_b = true;
        // Emit simulation bipeds (NPCs/AI)
        for (idx, b) in world.bipeds.iter().enumerate() {
            if !b.active || idx == world.player_index {
                continue;
            }
            if !first_b {
                out.write_all(b",").unwrap();
            }
            first_b = false;
            let ai_code = if world.ai[idx].enabled { world.ai[idx].behavior as i32 } else { -1 };
            write!(
                out,
                "{{\"slot\":{},\"name\":-1,\"pos\":[{:.3},{:.3},{:.3}],\"vel\":[{:.3},{:.3},{:.3}],\"yaw\":{:.3},\"hp\":{:.1},\"sh\":{:.1},\"team\":{},\"ai\":{}}}",
                idx,
                b.pos[0], b.pos[1], b.pos[2],
                b.vel[0], b.vel[1], b.vel[2],
                b.yaw, b.health, b.shield, b.team, ai_code
            ).unwrap();
        }
        // Emit scripted cutscene/named biped overrides (e.g. Keyes, Cortana, Cryo Tech, Johnson)
        for (oi, ov) in world.hs_vm.obj_overrides.iter().enumerate() {
            if ov.name_idx == u16::MAX || !ov.has_pos {
                continue;
            }
            if !first_b {
                out.write_all(b",").unwrap();
            }
            first_b = false;
            write!(
                out,
                "{{\"slot\":{},\"name\":{},\"pos\":[{:.3},{:.3},{:.3}],\"vel\":[0.000,0.000,0.000],\"yaw\":{:.3},\"hp\":75.0,\"sh\":0.0,\"team\":2,\"ai\":-1}}",
                1000 + oi,
                ov.name_idx,
                ov.pos[0], ov.pos[1], ov.pos[2],
                ov.yaw
            ).unwrap();
        }
        out.write_all(b"]}\n").unwrap();
    }
    out.flush().unwrap();
    eprintln!(
        "[halo-trace] map={} ticks={} final_bsp={} wall_crossings={} wall_blocks={} out={}",
        map, ticks + 1, active_bsp, world.wall_crossings, world.wall_blocks, out_path.display()
    );
}
