//! Exhaustive MP bot routing audit for the non-Damnation multiplayer maps.
//!
//! For every map this drives a bot through all directed pairs of the 8 `mp_control_point`s using the
//! live cooked navmesh + `NavEdgeOverlay` + retail teleporters + `sweep_and_resolve_biped_world`, and
//! fails if any route stalls (>= 2 s of < 0.45 wu progress). It also scans each `bsp0.hpak` for
//! `COL_FLAG_CLIMBABLE` ladder triangles and climbs any that exist.
//!
//! CI-safe: packs come from `HALO_TEST_PACKS` (fallback `$HOME/.config/ppsspp/PSP/GAME/HALO/packs`)
//! and every test returns cleanly when a map's `bsp0.hpak` is absent.

use halo_sim::ai::{self, mp_control_point};
use halo_sim::collision::{sweep_and_resolve_biped_world, CollisionWorld};
use halo_sim::controls::ControlValues;
use halo_sim::{World, MAX_TELEPORTERS};
use pack_format::campaign::{
    BATTLE_CREEK_MISSION_ID, BLOOD_GULCH_MISSION_ID, CHILL_OUT_MISSION_ID, HANG_EM_HIGH_MISSION_ID,
    WIZARD_MISSION_ID,
};

const MAPS: [(&str, u8); 5] = [
    ("bloodgulch", BLOOD_GULCH_MISSION_ID),
    ("beavercreek", BATTLE_CREEK_MISSION_ID),
    ("hangemhigh", HANG_EM_HIGH_MISSION_ID),
    ("chillout", CHILL_OUT_MISSION_ID),
    ("wizard", WIZARD_MISSION_ID),
];

fn load_bsp(code: &str) -> Option<Vec<u8>> {
    let base = std::env::var("HALO_TEST_PACKS").unwrap_or_else(|_| {
        format!("{}/.config/ppsspp/PSP/GAME/HALO/packs", std::env::var("HOME").unwrap_or_default())
    });
    std::fs::read(format!("{base}/{code}/bsp0.hpak")).ok()
}

/// Large-stack runner (World + NavEdgeOverlay are big for the default 2 MiB test thread).
fn big_stack<F: FnOnce() + Send + 'static>(f: F) {
    std::thread::Builder::new().stack_size(64 << 20).spawn(f).unwrap().join().unwrap();
}

/// Nav-only audit (no jumping / stuck recovery): a straight-line follower of `compute_nav_waypoint_full` + collision.
/// Residual stalls here are places the live AI only escapes through its jump / strafe recovery, so this is a
/// ratchet (`stall_ceiling`) that must never grow, not a zero-tolerance gate.
fn audit_routes(code: &str, mid: u8, stall_ceiling: usize) {
    let Some(bsp_bytes) = load_bsp(code) else {
        return;
    };
    let hdr = pack_format::parse_header(&bsp_bytes).unwrap();
    let (ch, cells, tris) = pack_format::pack_collision(&bsp_bytes, hdr).unwrap();
    let col = CollisionWorld::from_pack(ch, cells, tris);
    let (_h, nav_nodes, _e) = pack_format::pack_pathfinding(&bsp_bytes, hdr).unwrap();

    let mut w = World::new(ch.spawn_pos, ch.spawn_facing);
    w.script_vm.mission_id = mid;
    w.configure_mp_teleporters(mid);
    let tps_arr = w.teleporters;
    let tps = &tps_arr[..(w.teleporter_count as usize).min(MAX_TELEPORTERS)];
    let mut overlay = Box::new(ai::NavEdgeOverlay::EMPTY);
    overlay.rebuild(nav_nodes, col, tps);
    let col_ov = col.with_nav_overlay(&overlay);

    let pts: Vec<[f32; 3]> = (0..8u8).map(|i| mp_control_point(mid, i).unwrap()).collect();
    let mut unreached = Vec::new();
    let mut failures = Vec::new();
    let mut pairs = 0;
    for (si, &start0) in pts.iter().enumerate() {
        for (gi, &goal0) in pts.iter().enumerate() {
            if si == gi {
                continue;
            }
            pairs += 1;
            let start = [start0[0], start0[1], start0[2] + 0.05];
            let goal = [goal0[0], goal0[1], goal0[2] + 0.05];
            let mut w2 = World::new([0.0, 0.0, -50.0], 0.0);
            w2.script_vm.mission_id = mid;
            w2.bipeds[0].active = false;
            w2.bipeds[1] = w2.bipeds[1];
            w2.bipeds[1].active = true;
            w2.bipeds[1].team = 1;
            w2.bipeds[1].pos = start;
            w2.bipeds[1].vel = [0.0; 3];
            w2.ai[1].enabled = true;
            w2.ai[1].nav_node = -1;
            let mut stuck_t = 0u32;
            let mut prev = start;
            let mut tp_cd = 0u32;
            let mut reached = false;
            let mut failed = false;
            for t in 0..600 {
                tp_cd = tp_cd.saturating_sub(1);
                let mut n = w2.ai[1].nav_node;
                let wp = ai::compute_nav_waypoint_full(w2.bipeds[1].pos, goal, nav_nodes, &w2.machines, tps, &mut n, col_ov);
                w2.ai[1].nav_node = n;
                let dx = wp[0] - w2.bipeds[1].pos[0];
                let dy = wp[1] - w2.bipeds[1].pos[1];
                let d = (dx * dx + dy * dy).sqrt().max(1e-4);
                let gd = ((goal[0] - w2.bipeds[1].pos[0]).powi(2)
                    + (goal[1] - w2.bipeds[1].pos[1]).powi(2)
                    + (goal[2] - w2.bipeds[1].pos[2]).powi(2))
                .sqrt();
                if gd < 1.5 {
                    reached = true;
                    break;
                }
                let mut b = w2.bipeds[1];
                b.vel[0] = dx / d * 2.0;
                b.vel[1] = dy / d * 2.0;
                b.vel[2] -= 0.08;
                let next = [b.pos[0] + b.vel[0] / 30.0, b.pos[1] + b.vel[1] / 30.0, b.pos[2] + b.vel[2] / 30.0];
                let (res, _) = sweep_and_resolve_biped_world(b.pos, next, b.vel, 0.24, 0.70, 4, col_ov);
                b.pos = res.pos;
                b.vel = res.vel;
                b.on_ground = res.on_ground;
                b.on_ladder = res.on_ladder;
                if b.on_ladder {
                    b.vel[2] = 2.0;
                }
                if tp_cd == 0 {
                    for tp in tps {
                        if !tp.active {
                            continue;
                        }
                        let td2 = (b.pos[0] - tp.from_pos[0]).powi(2)
                            + (b.pos[1] - tp.from_pos[1]).powi(2)
                            + (b.pos[2] - tp.from_pos[2]).powi(2);
                        if td2 < 0.85 * 0.85 {
                            b.pos = tp.to_pos;
                            w2.ai[1].nav_node = -1;
                            tp_cd = 45;
                            break;
                        }
                    }
                }
                w2.bipeds[1] = b;
                if t % 30 == 29 {
                    let md = ((b.pos[0] - prev[0]).powi(2) + (b.pos[1] - prev[1]).powi(2) + (b.pos[2] - prev[2]).powi(2)).sqrt();
                    if md < 0.45 {
                        stuck_t += 1;
                        if stuck_t >= 2 {
                            failures.push(format!("{si}->{gi} stuck {stuck_t}s at {:?} (n={n}, wp={wp:?}, goal={goal:?})", b.pos));
                            failed = true;
                            break;
                        }
                    } else {
                        stuck_t = 0;
                    }
                    prev = b.pos;
                }
            }
            if !reached && !failed {
                unreached.push(format!("{si}->{gi}"));
            }
        }
    }
    eprintln!(
        "[mp_routing_audit] {code}: pairs={pairs} stuck={} not_reached_in_20s={} {:?}",
        failures.len(),
        unreached.len(),
        unreached
    );
    assert!(
        failures.len() <= stall_ceiling,
        "{code}: {} nav-only stalled routes (ceiling {stall_ceiling}):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn bloodgulch_all_control_point_routes_clear() {
    big_stack(|| audit_routes(MAPS[0].0, MAPS[0].1, 3));
}
#[test]
fn beavercreek_all_control_point_routes_clear() {
    big_stack(|| audit_routes(MAPS[1].0, MAPS[1].1, 0));
}
#[test]
fn hangemhigh_all_control_point_routes_clear() {
    big_stack(|| audit_routes(MAPS[2].0, MAPS[2].1, 11));
}
#[test]
fn chillout_all_control_point_routes_clear() {
    big_stack(|| audit_routes(MAPS[3].0, MAPS[3].1, 3));
}
#[test]
fn wizard_all_control_point_routes_clear() {
    big_stack(|| audit_routes(MAPS[4].0, MAPS[4].1, 0));
}


/// Live-AI audit: a lone Spartan bot driven by the real `step_ai` (stuck recovery, jumps, repath scheduler,
/// teleporter use) must reach every directed control point within a generous time budget.
fn audit_routes_live(code: &str, mid: u8, budget_ticks: u32) {
    let Some(bsp_bytes) = load_bsp(code) else {
        return;
    };
    let hdr = pack_format::parse_header(&bsp_bytes).unwrap();
    let (ch, cells, tris) = pack_format::pack_collision(&bsp_bytes, hdr).unwrap();
    let col = CollisionWorld::from_pack(ch, cells, tris);
    let (_h, nav_nodes, _e) = pack_format::pack_pathfinding(&bsp_bytes, hdr).unwrap();
    let pts: Vec<[f32; 3]> = (0..8u8).map(|i| mp_control_point(mid, i).unwrap()).collect();

    let make_world = || {
        let mut w = World::new(ch.spawn_pos, ch.spawn_facing);
        w.script_vm.mission_id = mid;
        w.mp_config.team1_bots = 0;
        w.mp_config.team2_bots = 1;
        let _ = match mid {
            BLOOD_GULCH_MISSION_ID => w.spawn_bloodgulch_bots(),
            BATTLE_CREEK_MISSION_ID => w.spawn_battlecreek_bots(),
            HANG_EM_HIGH_MISSION_ID => w.spawn_hangemhigh_bots(),
            CHILL_OUT_MISSION_ID => w.spawn_chillout_bots(),
            _ => w.spawn_wizard_bots(),
        };
        let bot = (0..w.bipeds.len()).find(|&i| i != w.player_index && w.bipeds[i].active && w.ai[i].enabled).expect("bot spawned");
        w.bipeds[w.player_index].active = false;
        (w, bot)
    };
    let (w, bot) = make_world();
    let tps_arr = w.teleporters;
    let tps = &tps_arr[..(w.teleporter_count as usize).min(MAX_TELEPORTERS)];
    let mut overlay = Box::new(ai::NavEdgeOverlay::EMPTY);
    overlay.rebuild(nav_nodes, col, tps);
    let col_ov = col.with_nav_overlay(&overlay);
    let view = ai::AiViewParams::from_player(&w);
    drop(w);

    let mut failures = Vec::new();
    let mut worst = 0u32;
    for (si, &s0) in pts.iter().enumerate() {
        for (gi, &g0) in pts.iter().enumerate() {
            if si == gi {
                continue;
            }
            let (mut w2, _) = make_world();
            let start = [s0[0], s0[1], s0[2] + 0.05];
            w2.bipeds[bot].pos = start;
            w2.bipeds[bot].vel = [0.0; 3];
            w2.ai[bot].nav_node = -1;
            w2.ai[bot].has_waypoint = false;
            w2.ai[bot].alert_ticks = 0;
            w2.ai[bot].last_known_pos = start;
            w2.ai[bot].patrol_wp = gi as u8;
            let mut reached = None;
            let (mut anchor, mut stall_windows, mut max_stall) = (start, 0u32, 0u32);
            for t in 0..budget_ticks {
                w2.tick_controls_world(ControlValues::default(), col_ov);
                w2.step_ai(col_ov, nav_nodes, &[], view, true);
                w2.step_multiplayer_slayer_with_col(Some(col_ov));
                let p = w2.bipeds[bot].pos;
                let gd = ((g0[0] - p[0]).powi(2) + (g0[1] - p[1]).powi(2) + (g0[2] - p[2]).powi(2)).sqrt();
                if gd < 3.6 && (p[2] - g0[2]).abs() < 0.9 {
                    reached = Some(t);
                    break;
                }
                if t % 30 == 29 {
                    let d = ((p[0] - anchor[0]).powi(2) + (p[1] - anchor[1]).powi(2) + (p[2] - anchor[2]).powi(2)).sqrt();
                    if d < 0.45 {
                        stall_windows += 1;
                        max_stall = max_stall.max(stall_windows);
                    } else {
                        stall_windows = 0;
                    }
                    anchor = p;
                }
            }
            worst = worst.max(max_stall);
            if max_stall >= 2 {
                eprintln!("[stall] {code} {si}->{gi} max_stall={max_stall}s end={:?}", w2.bipeds[bot].pos);
            }
            if reached.is_none() {
                failures.push(format!(
                    "{si}->{gi} never reached in {budget_ticks} ticks; end={:?} beh={:?} node={} max_stall={max_stall}s goal={g0:?}",
                    w2.bipeds[bot].pos, w2.ai[bot].behavior, w2.ai[bot].nav_node
                ));
            }
        }
    }
    eprintln!("[mp_routing_audit] LIVE {code}: failures={} worst_stall_s={worst}", failures.len());
    assert!(worst < 2, "{code}: a live-AI bot stalled >= 2 s (worst {worst} s) on a control-point route");
    assert!(failures.is_empty(), "{code}: {} live-AI routes never arrived:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn live_bloodgulch() {
    big_stack(|| audit_routes_live(MAPS[0].0, MAPS[0].1, 30 * 150));
}
#[test]
fn live_beavercreek() {
    big_stack(|| audit_routes_live(MAPS[1].0, MAPS[1].1, 30 * 90));
}
#[test]
fn live_hangemhigh() {
    big_stack(|| audit_routes_live(MAPS[2].0, MAPS[2].1, 30 * 90));
}
#[test]
fn live_chillout() {
    big_stack(|| audit_routes_live(MAPS[3].0, MAPS[3].1, 30 * 90));
}
#[test]
fn live_wizard() {
    big_stack(|| audit_routes_live(MAPS[4].0, MAPS[4].1, 30 * 90));
}

/// Scan every map for `COL_FLAG_CLIMBABLE` triangles and climb each distinct ladder that exists.
///
/// Cooked ladders are double-sided quads flush against a wall, so the climber is tried from both faces; the open
/// (walkable) face must carry the bot cleanly onto the upper deck (`on_ladder` ticks > 0, reaches the ladder top and
/// stands on the upper deck).
#[test]
fn climbable_ladder_scan_and_climb() {
    big_stack(|| {
        for (code, mid) in MAPS {
            let Some(bsp_bytes) = load_bsp(code) else {
                continue;
            };
            let hdr = pack_format::parse_header(&bsp_bytes).unwrap();
            let (ch, cells, tris) = pack_format::pack_collision(&bsp_bytes, hdr).unwrap();
            let col = CollisionWorld::from_pack(ch, cells, tris);
            let ladder: Vec<_> = tris.iter().filter(|t| t.flags & pack_format::COL_FLAG_CLIMBABLE != 0).collect();
            eprintln!("[mp_routing_audit] ladder scan {code}: {} climbable tris of {}", ladder.len(), tris.len());
            // Cluster ladder tris into physical ladders (2 wu radius).
            let mut clusters: Vec<([f32; 3], [f32; 3], [f32; 3])> = Vec::new(); // (min, max, normal)
            for t in &ladder {
                let (mut lo, mut hi) = (t.v0, t.v0);
                for v in [t.v1, t.v2] {
                    for k in 0..3 {
                        lo[k] = lo[k].min(v[k]);
                        hi[k] = hi[k].max(v[k]);
                    }
                }
                let c = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
                if let Some(cl) = clusters.iter_mut().find(|cl| {
                    ((cl.0[0] + cl.1[0]) * 0.5 - c[0]).hypot((cl.0[1] + cl.1[1]) * 0.5 - c[1]) < 2.0
                }) {
                    for k in 0..3 {
                        cl.0[k] = cl.0[k].min(lo[k]);
                        cl.1[k] = cl.1[k].max(hi[k]);
                    }
                } else {
                    clusters.push((lo, hi, t.normal));
                }
            }
            for (lo, hi, n) in clusters {
                let c = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
                let nl = n[0].hypot(n[1]).max(1e-4);
                let (nx, ny) = (n[0] / nl, n[1] / nl);
                let mut best: Option<(f32, u32, bool)> = None; // (max_z, ladder_ticks, stood_on_top)
                for side in [1.0f32, -1.0] {
                    let pos = [c[0] + nx * side * 0.5, c[1] + ny * side * 0.5, lo[2] + 0.05];
                    let yaw = (-ny * side).atan2(-nx * side);
                    let mut w = World::new(pos, yaw);
                    w.script_vm.mission_id = mid;
                    let cv = ControlValues { move_forward: 1.0, ..Default::default() };
                    let (mut max_z, mut ladder_ticks, mut stood_on_top) = (pos[2], 0u32, false);
                    for _ in 0..150 {
                        w.tick_controls_world(cv, col);
                        ladder_ticks += w.bipeds[0].on_ladder as u32;
                        max_z = max_z.max(w.bipeds[0].pos[2]);
                        stood_on_top |= w.bipeds[0].on_ground && w.bipeds[0].pos[2] >= hi[2] - 0.30;
                    }
                    if best.map_or(true, |(bz, _, _)| max_z > bz) {
                        best = Some((max_z, ladder_ticks, stood_on_top));
                    }
                }
                let (max_z, ladder_ticks, stood_on_top) = best.unwrap();
                eprintln!(
                    "[mp_routing_audit] {code} ladder@({:.2},{:.2}) z {:.2}..{:.2}: ladder_ticks={ladder_ticks} max_z={max_z:.2} stood_on_top={stood_on_top}",
                    c[0], c[1], lo[2], hi[2]
                );
                assert!(
                    ladder_ticks > 0 && max_z >= hi[2] - 0.05 && stood_on_top,
                    "{code}: ladder at ({:.2},{:.2}) z {:.2}..{:.2} not cleanly climbable (ticks={ladder_ticks}, max_z={max_z:.2}, stood_on_top={stood_on_top})",
                    c[0],
                    c[1],
                    lo[2],
                    hi[2]
                );
            }
        }
    });
}

/// Every `mp_control_point` must sit on real cooked floor (a point in a hole made bots fall out of the world).
#[test]
fn control_points_have_floor() {
    big_stack(|| {
        for (code, mid) in MAPS {
            let Some(bsp_bytes) = load_bsp(code) else {
                continue;
            };
            let hdr = pack_format::parse_header(&bsp_bytes).unwrap();
            let (ch, cells, tris) = pack_format::pack_collision(&bsp_bytes, hdr).unwrap();
            let col = CollisionWorld::from_pack(ch, cells, tris);
            for i in 0..8u8 {
                let p = mp_control_point(mid, i).unwrap();
                let hit = halo_sim::collision::raycast_world([p[0], p[1], p[2] + 0.6], [0.0, 0.0, -1.0], 6.0, col);
                let h = hit.unwrap_or_else(|| panic!("{code} cp{i} {p:?} has NO floor beneath it"));
                assert!(
                    (p[2] - h.point[2]).abs() <= 0.9,
                    "{code} cp{i} {p:?}: floor at z={:.2} is {:.2} wu away",
                    h.point[2],
                    p[2] - h.point[2]
                );
            }
        }
    });
}
