//! Xbox Halo CE (v5) AI encounter (`scnr`) and pathfinding (`sbsp`) extractors (Steps 4.1 & 4.2).

use crate::{BspSection, HaloMap};
use std::collections::HashMap;

pub const ACTOR_MARINE: u8 = 0;
pub const ACTOR_CREWMAN: u8 = 1;
pub const ACTOR_ELITE: u8 = 2;
pub const ACTOR_GRUNT: u8 = 3;
pub const ACTOR_JACKAL: u8 = 4;
pub const ACTOR_CAPTAIN: u8 = 5;
pub const ACTOR_MARINE_UNARMORED: u8 = 6;
pub const ACTOR_HUNTER: u8 = 8;
pub const ACTOR_JOHNSON: u8 = 9;

pub const TEAM_HUMAN: u8 = 0;
pub const TEAM_COVENANT: u8 = 1;

pub const WPN_AR: u8 = 0;
pub const WPN_PISTOL: u8 = 1;
pub const WPN_PLASMA_RIFLE: u8 = 2;
pub const WPN_PLASMA_PISTOL: u8 = 3;
pub const WPN_SNIPER: u8 = 4;
pub const WPN_NEEDLER: u8 = 5;

#[derive(Clone, Debug)]
pub struct ExtractedSpawnPoint {
    pub pos: [f32; 3],
    pub yaw: f32,
}

#[derive(Clone, Debug)]
pub struct ExtractedSquad {
    pub name: String,
    pub actor_palette_idx: i16,
    pub actor_kind: u8,
    pub team: u8,
    pub weapon_kind: u8,
    pub normal_count: u8,
    pub max_count: u8,
    pub platoon_index: i16,
    pub starts: Vec<ExtractedSpawnPoint>,
}

#[derive(Clone, Debug)]
pub struct ExtractedFiringPos {
    pub pos: [f32; 3],
    pub group_index: i16,
    pub cluster_index: i16,
}

#[derive(Clone, Debug)]
pub struct ExtractedEncounter {
    pub name: String,
    pub bsp_index: i16,
    pub squads: Vec<ExtractedSquad>,
    pub firing_positions: Vec<ExtractedFiringPos>,
    pub total_actors: u16,
}

#[derive(Clone, Debug)]
pub struct ScenarioEncounters {
    pub encounters: Vec<ExtractedEncounter>,
}

#[derive(Clone, Debug)]
pub struct NavNode {
    pub centroid: [f32; 3],
    pub surface_index: u16,
    pub pf_flags: u8,
    pub neighbors: [u16; 4],
    pub neighbor_count: u8,
}

#[derive(Clone, Debug)]
pub struct SbspPathfinding {
    pub total_surfaces: u32,
    pub raw_pf_surfaces: Vec<u8>,
    pub raw_pf_checksum: u32,
    pub nodes: Vec<NavNode>,
}

fn r_u32(buf: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

fn r_i32(buf: &[u8], off: usize) -> Option<i32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(i32::from_le_bytes(b))
}

fn r_i16(buf: &[u8], off: usize) -> Option<i16> {
    let b: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(i16::from_le_bytes(b))
}

fn r_f32(buf: &[u8], off: usize) -> Option<f32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(f32::from_le_bytes(b))
}

fn read_cstr32(buf: &[u8], off: usize) -> String {
    let slice = buf.get(off..off + 32).unwrap_or(&[]);
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

pub fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in bytes {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn classify_actor_path(path: &str) -> (u8, u8, u8) {
    let low = path.to_ascii_lowercase();
    let weapon = if low.contains("needler") {
        WPN_NEEDLER
    } else if low.contains("plasma rifle") || low.contains("plasma_rifle") {
        WPN_PLASMA_RIFLE
    } else if low.contains("plasma pistol") || low.contains("plasma_pistol") {
        WPN_PLASMA_PISTOL
    } else if low.contains("sniper") {
        WPN_SNIPER
    } else if low.contains("assault rifle") || low.contains("assault_rifle") {
        WPN_AR
    } else if low.contains("pistol") {
        WPN_PISTOL
    } else if low.contains("elite") {
        WPN_PLASMA_RIFLE
    } else if low.contains("grunt") || low.contains("jackal") {
        WPN_PLASMA_PISTOL
    } else {
        WPN_AR
    };

    if low.contains("hunter") {
        (ACTOR_HUNTER, TEAM_COVENANT, WPN_PLASMA_RIFLE)
    } else if low.contains("elite") {
        (ACTOR_ELITE, TEAM_COVENANT, weapon)
    } else if low.contains("grunt") {
        (ACTOR_GRUNT, TEAM_COVENANT, weapon)
    } else if low.contains("jackal") {
        (ACTOR_JACKAL, TEAM_COVENANT, weapon)
    } else if low.contains("captain") || low.contains("keyes") {
        (ACTOR_CAPTAIN, TEAM_HUMAN, weapon)
    } else if low.contains("marine_armored") {
        (ACTOR_MARINE, TEAM_HUMAN, weapon)
    } else if low.contains("marine") {
        (ACTOR_MARINE_UNARMORED, TEAM_HUMAN, weapon)
    } else {
        (ACTOR_CREWMAN, TEAM_HUMAN, weapon)
    }
}

/// Extract all encounters, squads, spawn points, and firing positions from `scnr` (Step 4.1).
pub fn extract_encounters(map: &HaloMap, bsps: &[BspSection]) -> Result<ScenarioEncounters, String> {
    let scnr = map
        .tags
        .iter()
        .find(|t| t.id == map.scenario_tag_id || t.class_str() == "scnr")
        .ok_or_else(|| "scenario tag not found".to_string())?;
    let sb = scnr.data_va.wrapping_sub(map.magic_delta) as usize;
    let id_to_path: HashMap<u32, &str> = map.tags.iter().map(|t| (t.id, t.path.as_str())).collect();

    // 1. Actor palette at scnr + 0x420 (16-byte tag refs)
    let ap_cnt = r_u32(&map.data, sb + 0x420).unwrap_or(0) as usize;
    let ap_va = r_u32(&map.data, sb + 0x424).unwrap_or(0);
    let mut actor_palette: Vec<(u8, u8, u8)> = Vec::with_capacity(ap_cnt);
    if ap_cnt > 0 && ap_va >= map.magic_delta {
        let ap_off = (ap_va - map.magic_delta) as usize;
        for i in 0..ap_cnt {
            let tid = r_u32(&map.data, ap_off + i * 16 + 12).unwrap_or(0);
            let path = id_to_path.get(&tid).copied().unwrap_or("");
            actor_palette.push(classify_actor_path(path));
        }
    }

    // 2. Encounters at scnr + 0x42C (176 bytes each)
    let enc_cnt = r_u32(&map.data, sb + 0x42C).unwrap_or(0) as usize;
    let enc_va = r_u32(&map.data, sb + 0x430).unwrap_or(0);
    let mut encounters = Vec::with_capacity(enc_cnt);
    if enc_cnt == 0 || enc_va < map.magic_delta {
        return Ok(ScenarioEncounters { encounters });
    }
    let enc_base = (enc_va - map.magic_delta) as usize;

    for ei in 0..enc_cnt {
        let eb = enc_base + ei * 176;
        if eb + 176 > map.data.len() {
            break;
        }
        let name = read_cstr32(&map.data, eb);

        // Squads reflexive at +0x80 (232 bytes each)
        let sq_cnt = r_u32(&map.data, eb + 0x80).unwrap_or(0) as usize;
        let sq_va = r_u32(&map.data, eb + 0x84).unwrap_or(0);
        let mut squads = Vec::with_capacity(sq_cnt);
        let mut total_actors: u16 = 0;
        let mut first_pos: Option<[f32; 3]> = None;

        if sq_cnt > 0 && sq_va >= map.magic_delta {
            let sq_base = (sq_va - map.magic_delta) as usize;
            for si in 0..sq_cnt {
                let sqb = sq_base + si * 232;
                if sqb + 232 > map.data.len() {
                    break;
                }
                let sname = read_cstr32(&map.data, sqb);
                let actor_idx = r_i16(&map.data, sqb + 0x20).unwrap_or(-1);
                let norm_cnt = r_i16(&map.data, sqb + 0x7C).unwrap_or(0).max(0).min(255) as u8;
                let (actor_kind, team, weapon_kind) = if actor_idx >= 0 && (actor_idx as usize) < actor_palette.len() {
                    actor_palette[actor_idx as usize]
                } else {
                    (ACTOR_ELITE, TEAM_COVENANT, WPN_PLASMA_RIFLE)
                };

                // Starting locations at sqb + 0xD0 (28 bytes each)
                let sl_cnt = r_u32(&map.data, sqb + 0xD0).unwrap_or(0) as usize;
                let sl_va = r_u32(&map.data, sqb + 0xD4).unwrap_or(0);
                let mut starts = Vec::with_capacity(sl_cnt);
                if sl_cnt > 0 && sl_va >= map.magic_delta {
                    let sl_base = (sl_va - map.magic_delta) as usize;
                    for k in 0..sl_cnt {
                        let lo = sl_base + k * 28;
                        if lo + 16 <= map.data.len() {
                            let pos = [
                                r_f32(&map.data, lo).unwrap_or(0.0),
                                r_f32(&map.data, lo + 4).unwrap_or(0.0),
                                r_f32(&map.data, lo + 8).unwrap_or(0.0),
                            ];
                            let yaw = r_f32(&map.data, lo + 12).unwrap_or(0.0);
                            if first_pos.is_none() {
                                first_pos = Some(pos);
                            }
                            starts.push(ExtractedSpawnPoint { pos, yaw });
                        }
                    }
                }
                total_actors = total_actors.saturating_add(norm_cnt as u16);
                squads.push(ExtractedSquad {
                    name: sname,
                    actor_palette_idx: actor_idx,
                    actor_kind,
                    team,
                    weapon_kind,
                    normal_count: norm_cnt,
                    // Rev 2 squad_definition: actor palette, platoon, then difficulty bounds at 0x7c.
                    max_count: r_i16(&map.data, sqb + 0x7E).unwrap_or(0).clamp(0, 255) as u8,
                    platoon_index: r_i16(&map.data, sqb + 0x22).unwrap_or(-1),
                    starts,
                });
            }
        }

        // Firing positions reflexive at +0x98 (24 bytes each)
        let fp_cnt = r_u32(&map.data, eb + 0x98).unwrap_or(0) as usize;
        let fp_va = r_u32(&map.data, eb + 0x9C).unwrap_or(0);
        let mut firing_positions = Vec::with_capacity(fp_cnt);
        if fp_cnt > 0 && fp_va >= map.magic_delta {
            let fp_base = (fp_va - map.magic_delta) as usize;
            for k in 0..fp_cnt {
                let fo = fp_base + k * 24;
                if fo + 16 <= map.data.len() {
                    let pos = [
                        r_f32(&map.data, fo).unwrap_or(0.0),
                        r_f32(&map.data, fo + 4).unwrap_or(0.0),
                        r_f32(&map.data, fo + 8).unwrap_or(0.0),
                    ];
                    let group_index = r_i16(&map.data, fo + 12).unwrap_or(0);
                    let cluster_index = r_i16(&map.data, fo + 14).unwrap_or(-1);
                    if first_pos.is_none() {
                        first_pos = Some(pos);
                    }
                    firing_positions.push(ExtractedFiringPos {
                        pos,
                        group_index,
                        cluster_index,
                    });
                }
            }
        }

        // Resolve BSP index by checking first_pos against BSP bounds.
        let mut bsp_index: i16 = -1;
        if let Some([x, y, z]) = first_pos {
            for b in bsps {
                if x >= b.bounds_min[0] - 1.0
                    && x <= b.bounds_max[0] + 1.0
                    && y >= b.bounds_min[1] - 1.0
                    && y <= b.bounds_max[1] + 1.0
                    && z >= b.bounds_min[2] - 1.0
                    && z <= b.bounds_max[2] + 1.0
                {
                    bsp_index = b.index as i16;
                    break;
                }
            }
        }

        encounters.push(ExtractedEncounter {
            name,
            bsp_index,
            squads,
            firing_positions,
            total_actors,
        });
    }

    Ok(ScenarioEncounters { encounters })
}

/// Extract walkable surface pathfinding graph and raw `pathfinding_surfaces` from `sbsp` (Step 4.2).
pub fn extract_pathfinding(map: &HaloMap, bsp_index: usize) -> Result<SbspPathfinding, String> {
    let scnr = map
        .tags
        .iter()
        .find(|t| t.id == map.scenario_tag_id || t.class_str() == "scnr")
        .ok_or_else(|| "scenario tag not found".to_string())?;
    let sb = scnr.data_va.wrapping_sub(map.magic_delta) as usize;

    let bsp_cnt = r_u32(&map.data, sb + 0x5A4).unwrap_or(0) as usize;
    let bsp_va = r_u32(&map.data, sb + 0x5A8).unwrap_or(0);
    if bsp_index >= bsp_cnt || bsp_va < map.magic_delta {
        return Err(format!("BSP index {} out of range ({})", bsp_index, bsp_cnt));
    }
    let bsp_entry = (bsp_va - map.magic_delta) as usize + bsp_index * 32;
    let bsp_file_off = r_u32(&map.data, bsp_entry).ok_or("EOF bsp_file_off")? as usize;
    let _bsp_size = r_u32(&map.data, bsp_entry + 4).ok_or("EOF bsp_size")? as usize;
    let bsp_base_va = r_u32(&map.data, bsp_entry + 8).ok_or("EOF bsp_va")?;
    let bsp_md = bsp_base_va.wrapping_sub(bsp_file_off as u32);

    let bsp_tag_va = r_u32(&map.data, bsp_file_off).ok_or("EOF bsp_tag_va")?;
    let bhdr = bsp_tag_va.wrapping_sub(bsp_md) as usize;

    // Raw pathfinding_surfaces reflexive at sbsp + 0x1E4 (1 byte per collision surface).
    let pf_cnt = r_u32(&map.data, bhdr + 0x1E4).unwrap_or(0) as usize;
    let pf_va = r_u32(&map.data, bhdr + 0x1E8).unwrap_or(0);
    if pf_cnt == 0 || pf_va < bsp_md {
        return Ok(SbspPathfinding {
            total_surfaces: 0,
            raw_pf_surfaces: Vec::new(),
            raw_pf_checksum: fnv1a_32(&[]),
            nodes: Vec::new(),
        });
    }
    let pf_off = pf_va.wrapping_sub(bsp_md) as usize;
    let raw_pf_surfaces = map
        .data
        .get(pf_off..pf_off + pf_cnt)
        .ok_or("EOF pathfinding_surfaces")?
        .to_vec();
    let raw_pf_checksum = fnv1a_32(&raw_pf_surfaces);

    // Collision BSP at sbsp + 0xB0 (1 element, 96 bytes -> 8 reflexives).
    let cb_cnt = r_u32(&map.data, bhdr + 0xB0).unwrap_or(0);
    let cb_va = r_u32(&map.data, bhdr + 0xB4).unwrap_or(0);
    if cb_cnt == 0 || cb_va < bsp_md {
        return Err("missing collision_bsp".to_string());
    }
    let cb_off = cb_va.wrapping_sub(bsp_md) as usize;
    let surf_cnt = r_u32(&map.data, cb_off + 5 * 12).unwrap_or(0) as usize;
    let surf_va = r_u32(&map.data, cb_off + 5 * 12 + 4).unwrap_or(0);
    let edge_cnt = r_u32(&map.data, cb_off + 6 * 12).unwrap_or(0) as usize;
    let edge_va = r_u32(&map.data, cb_off + 6 * 12 + 4).unwrap_or(0);
    let vert_cnt = r_u32(&map.data, cb_off + 7 * 12).unwrap_or(0) as usize;
    let vert_va = r_u32(&map.data, cb_off + 7 * 12 + 4).unwrap_or(0);

    if surf_cnt != pf_cnt {
        return Err(format!(
            "collision surface count ({}) != pathfinding_surfaces count ({})",
            surf_cnt, pf_cnt
        ));
    }

    let surf_off = surf_va.wrapping_sub(bsp_md) as usize;
    let edge_off = edge_va.wrapping_sub(bsp_md) as usize;
    let vert_off = vert_va.wrapping_sub(bsp_md) as usize;

    // Assign compact walkable node index to every walkable surface (pf_flags & 0x40 != 0).
    let mut surf_to_node = vec![u16::MAX; surf_cnt];
    let mut walkable_surfs: Vec<usize> = Vec::new();
    for (si, &pf) in raw_pf_surfaces.iter().enumerate() {
        if (pf & 0x40) != 0 && walkable_surfs.len() < (u16::MAX as usize) {
            surf_to_node[si] = walkable_surfs.len() as u16;
            walkable_surfs.push(si);
        }
    }

    let mut nodes = Vec::with_capacity(walkable_surfs.len());
    for &si in &walkable_surfs {
        let first_edge = r_i32(&map.data, surf_off + si * 12 + 4).unwrap_or(-1);
        let mut sum = [0.0f32; 3];
        let mut v_acc = 0u32;
        let mut neighbors = [u16::MAX; 4];
        let mut n_cnt = 0usize;

        if first_edge >= 0 && (first_edge as usize) < edge_cnt {
            let mut cur_e = first_edge;
            for _ in 0..32 {
                if cur_e < 0 || (cur_e as usize) >= edge_cnt {
                    break;
                }
                let eo = edge_off + (cur_e as usize) * 24;
                let sv = r_i32(&map.data, eo).unwrap_or(-1);
                let ev = r_i32(&map.data, eo + 4).unwrap_or(-1);
                let fwd = r_i32(&map.data, eo + 8).unwrap_or(-1);
                let rev = r_i32(&map.data, eo + 12).unwrap_or(-1);
                let left_s = r_i32(&map.data, eo + 16).unwrap_or(-1);
                let right_s = r_i32(&map.data, eo + 20).unwrap_or(-1);

                let (v_idx, next_e, other_s) = if left_s == si as i32 {
                    (sv, fwd, right_s)
                } else {
                    (ev, rev, left_s)
                };

                if v_idx >= 0 && (v_idx as usize) < vert_cnt {
                    let vo = vert_off + (v_idx as usize) * 16;
                    sum[0] += r_f32(&map.data, vo).unwrap_or(0.0);
                    sum[1] += r_f32(&map.data, vo + 4).unwrap_or(0.0);
                    sum[2] += r_f32(&map.data, vo + 8).unwrap_or(0.0);
                    v_acc += 1;
                }

                if other_s >= 0 && (other_s as usize) < surf_cnt {
                    let nn = surf_to_node[other_s as usize];
                    if nn != u16::MAX && n_cnt < 4 && !neighbors[..n_cnt].contains(&nn) {
                        neighbors[n_cnt] = nn;
                        n_cnt += 1;
                    }
                }

                cur_e = next_e;
                if cur_e == first_edge {
                    break;
                }
            }
        }

        let inv = if v_acc > 0 { 1.0 / (v_acc as f32) } else { 0.0 };
        nodes.push(NavNode {
            centroid: [sum[0] * inv, sum[1] * inv, sum[2] * inv],
            surface_index: si as u16,
            pf_flags: raw_pf_surfaces[si],
            neighbors,
            neighbor_count: n_cnt as u8,
        });
    }

    Ok(SbspPathfinding {
        total_surfaces: surf_cnt as u32,
        raw_pf_surfaces,
        raw_pf_checksum,
        nodes,
    })
}
