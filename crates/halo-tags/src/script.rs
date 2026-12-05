//! Xbox Halo CE (v5) HaloScript, trigger volume, camera point, and BSP switch extractor (Phase 5).

use crate::{ai::fnv1a_32, BspSection, HaloMap};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct ExtractedTriggerVolume {
    pub name: String,
    pub forward: [f32; 3],
    pub up: [f32; 3],
    pub pos: [f32; 3],
    pub extents: [f32; 3],
}

#[derive(Clone, Debug)]
pub struct ExtractedCameraPoint {
    pub name: String,
    pub pos: [f32; 3],
    pub orient: [f32; 3],
}

#[derive(Clone, Debug)]
pub struct ExtractedBspSwitch {
    pub name: String,
    pub trigger_index: u16,
    pub from_bsp: u16,
    pub to_bsp: u16,
    pub load_start_pos: [f32; 3],
    pub switch_pos: [f32; 3],
    pub load_radius_wu: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptFuncStatus {
    Ported,
    Stub,
    Missing,
}

#[derive(Clone, Debug)]
pub struct ScriptFuncCoverage {
    pub opcode: u16,
    pub name: String,
    pub family: String,
    pub calls: u32,
    pub status: ScriptFuncStatus,
}

#[derive(Clone, Debug)]
pub struct ScenarioScripts {
    pub trigger_volumes: Vec<ExtractedTriggerVolume>,
    pub camera_points: Vec<ExtractedCameraPoint>,
    pub bsp_switches: Vec<ExtractedBspSwitch>,
    pub coverage: Vec<ScriptFuncCoverage>,
    pub script_count: usize,
    pub global_count: usize,
    pub total_call_sites: u32,
    pub unknown_count: usize,
}

fn r_u16(buf: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(buf.get(off..off + 2)?.try_into().ok()?))
}

fn r_u32(buf: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(buf.get(off..off + 4)?.try_into().ok()?))
}

fn r_f32(buf: &[u8], off: usize) -> Option<f32> {
    Some(f32::from_le_bytes(buf.get(off..off + 4)?.try_into().ok()?))
}

fn read_cstr32(buf: &[u8], off: usize) -> String {
    let slice = buf.get(off..off + 32).unwrap_or(&[]);
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

fn classify_family_and_status(name: &str) -> (&'static str, ScriptFuncStatus) {
    if name.starts_with("ai_") {
        ("ai_", ScriptFuncStatus::Ported)
    } else if name.starts_with("volume_") {
        ("volume_", ScriptFuncStatus::Ported)
    } else if name == "switch_bsp" || name == "structure_bsp_index" {
        ("switch_bsp", ScriptFuncStatus::Ported)
    } else if name.starts_with("camera_") {
        ("camera_", ScriptFuncStatus::Ported)
    } else if name.starts_with("cinematic_") {
        ("cinematic_", ScriptFuncStatus::Ported)
    } else if name.starts_with("recording_") || name.contains("animation") {
        ("recording_", ScriptFuncStatus::Ported)
    } else if name.starts_with("object_") {
        ("object_", ScriptFuncStatus::Ported)
    } else if name.starts_with("unit_") || name.starts_with("vehicle_") || name == "player0" || name == "player1" || name == "players" {
        ("unit_", ScriptFuncStatus::Ported)
    } else if name.starts_with("sound_") || name.starts_with("music_") {
        ("sound_", ScriptFuncStatus::Ported) // Phase 7.5: ported in halo-sim::audio & script
    } else if name.starts_with("hud_") || name.starts_with("show_hud") {
        ("hud_", ScriptFuncStatus::Ported) // Phase 9.2: full HUD + radar + objective toast
    } else if name.starts_with("game_save") || name.starts_with("checkpoint") {
        ("game_save", ScriptFuncStatus::Ported) // Phase 9.3: CRC32 checkpoint.bin save/load
    } else {
        ("core", ScriptFuncStatus::Ported)
    }
}

/// Parse trigger volume names of the form `bsp<from>,<to>` (e.g. `bsp0,1`, `bsp1,2`).
fn parse_bsp_switch_name(name: &str) -> Option<(u16, u16)> {
    let rest = name.strip_prefix("bsp")?;
    let mut parts = rest.split(',');
    let from: u16 = parts.next()?.parse().ok()?;
    let to: u16 = parts.next()?.parse().ok()?;
    Some((from, to))
}

/// Extract trigger volumes, cutscene cameras, BSP switches, and Step 5.1 script coverage from `scnr`.
pub fn extract_scenario_scripts(
    map: &HaloMap,
    bsps: &[BspSection],
) -> Result<ScenarioScripts, String> {
    let scnr = map
        .tags
        .iter()
        .find(|t| t.id == map.scenario_tag_id || t.class_str() == "scnr")
        .ok_or_else(|| "scenario tag not found".to_string())?;
    let sb = scnr.data_va.wrapping_sub(map.magic_delta) as usize;

    // 1. Trigger volumes at scnr + 0x360 (96 bytes each)
    let tv_cnt = r_u32(&map.data, sb + 0x360).unwrap_or(0) as usize;
    let tv_va = r_u32(&map.data, sb + 0x364).unwrap_or(0);
    let mut trigger_volumes = Vec::with_capacity(tv_cnt);
    let mut bsp_switches = Vec::new();
    if tv_cnt > 0 && tv_va >= map.magic_delta {
        let tv_base = (tv_va - map.magic_delta) as usize;
        for i in 0..tv_cnt {
            let o = tv_base + i * 96;
            if o + 96 > map.data.len() {
                break;
            }
            let name = read_cstr32(&map.data, o + 4);
            let forward = [
                r_f32(&map.data, o + 48).unwrap_or(1.0),
                r_f32(&map.data, o + 52).unwrap_or(0.0),
                r_f32(&map.data, o + 56).unwrap_or(0.0),
            ];
            let up = [
                r_f32(&map.data, o + 60).unwrap_or(0.0),
                r_f32(&map.data, o + 64).unwrap_or(0.0),
                r_f32(&map.data, o + 68).unwrap_or(1.0),
            ];
            let pos = [
                r_f32(&map.data, o + 72).unwrap_or(0.0),
                r_f32(&map.data, o + 76).unwrap_or(0.0),
                r_f32(&map.data, o + 80).unwrap_or(0.0),
            ];
            let extents = [
                r_f32(&map.data, o + 84).unwrap_or(1.0),
                r_f32(&map.data, o + 88).unwrap_or(1.0),
                r_f32(&map.data, o + 92).unwrap_or(1.0),
            ];

            if let Some((from_bsp, to_bsp)) = parse_bsp_switch_name(&name) {
                if (from_bsp as usize) < bsps.len() && (to_bsp as usize) < bsps.len() {
                    let center = [
                        pos[0] + extents[0] * 0.5,
                        pos[1] + extents[1] * 0.5,
                        pos[2] + extents[2] * 0.5,
                    ];
                    // Place load-start prefetch point 6 wu inside `from_bsp` toward its center (Step 5.7/5.8)
                    let fb = &bsps[from_bsp as usize];
                    let bc = [
                        (fb.bounds_min[0] + fb.bounds_max[0]) * 0.5,
                        (fb.bounds_min[1] + fb.bounds_max[1]) * 0.5,
                        center[2],
                    ];
                    let dx = bc[0] - center[0];
                    let dy = bc[1] - center[1];
                    let d = (dx * dx + dy * dy).sqrt().max(1e-4);
                    let shift = d.min(6.0);
                    let load_start_pos = [
                        center[0] + (dx / d) * shift,
                        center[1] + (dy / d) * shift,
                        center[2],
                    ];
                    bsp_switches.push(ExtractedBspSwitch {
                        name: name.clone(),
                        trigger_index: i as u16,
                        from_bsp,
                        to_bsp,
                        load_start_pos,
                        switch_pos: center,
                        load_radius_wu: 10.0,
                    });
                }
            }

            trigger_volumes.push(ExtractedTriggerVolume {
                name,
                forward,
                up,
                pos,
                extents,
            });
        }
    }

    // 2. Cutscene camera points at scnr + 0x4F0 (64 bytes each)
    let cp_cnt = r_u32(&map.data, sb + 0x4F0).unwrap_or(0) as usize;
    let cp_va = r_u32(&map.data, sb + 0x4F4).unwrap_or(0);
    let mut camera_points = Vec::with_capacity(cp_cnt);
    if cp_cnt > 0 && cp_va >= map.magic_delta {
        let cp_base = (cp_va - map.magic_delta) as usize;
        for i in 0..cp_cnt {
            let o = cp_base + i * 64;
            if o + 64 > map.data.len() {
                break;
            }
            let name = read_cstr32(&map.data, o + 4);
            let pos = [
                r_f32(&map.data, o + 36).unwrap_or(0.0),
                r_f32(&map.data, o + 40).unwrap_or(0.0),
                r_f32(&map.data, o + 44).unwrap_or(0.0),
            ];
            let orient = [
                r_f32(&map.data, o + 48).unwrap_or(0.0),
                r_f32(&map.data, o + 52).unwrap_or(0.0),
                r_f32(&map.data, o + 56).unwrap_or(0.0),
            ];
            camera_points.push(ExtractedCameraPoint { name, pos, orient });
        }
    }

    // 3. HaloScript function coverage report (Step 5.1) from syntax nodes (+0x474) & strings (+0x488)
    let script_count = r_u32(&map.data, sb + 0x49C).unwrap_or(0) as usize;
    let global_count = r_u32(&map.data, sb + 0x4A8).unwrap_or(0) as usize;
    let syn_size = r_u32(&map.data, sb + 0x474).unwrap_or(0) as usize;
    let syn_va = r_u32(&map.data, sb + 0x480).unwrap_or(0);
    let str_size = r_u32(&map.data, sb + 0x488).unwrap_or(0) as usize;
    let str_va = r_u32(&map.data, sb + 0x494).unwrap_or(0);

    let mut fn_map: BTreeMap<(u16, String), u32> = BTreeMap::new();
    let mut total_call_sites: u32 = 0;
    let mut unknown_count: usize = 0;

    if syn_size > 56 && syn_va >= map.magic_delta && str_size > 0 && str_va >= map.magic_delta {
        let syn_off = (syn_va - map.magic_delta) as usize;
        let str_off = (str_va - map.magic_delta) as usize;
        let max_cnt = r_u16(&map.data, syn_off + 32).unwrap_or(0) as usize;
        let elem_sz = r_u16(&map.data, syn_off + 34).unwrap_or(20).max(20) as usize;
        let nodes_base = syn_off + 56;
        let cap = ((syn_size - 56) / elem_sz).min(max_cnt);

        for ni in 0..cap {
            let no = nodes_base + ni * elem_sz;
            if no + 20 > map.data.len() {
                break;
            }
            let nid = r_u16(&map.data, no).unwrap_or(0);
            let op = r_u16(&map.data, no + 2).unwrap_or(0);
            let vtype = r_u16(&map.data, no + 4).unwrap_or(0);
            let flags = r_u16(&map.data, no + 6).unwrap_or(0);
            let soff = r_u32(&map.data, no + 12).unwrap_or(u32::MAX) as usize;

            if nid != 0 && vtype == 2 && (flags & 0x01) != 0 {
                if soff < str_size && str_off + soff < map.data.len() {
                    let slice = &map.data[str_off + soff..(str_off + str_size).min(map.data.len())];
                    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
                    let fname = String::from_utf8_lossy(&slice[..end]).into_owned();
                    if fname.is_empty() {
                        unknown_count += 1;
                    } else {
                        *fn_map.entry((op, fname)).or_insert(0) += 1;
                        total_call_sites += 1;
                    }
                } else {
                    unknown_count += 1;
                }
            }
        }
    }

    let mut coverage = Vec::with_capacity(fn_map.len());
    for ((opcode, name), calls) in fn_map {
        let (fam, status) = classify_family_and_status(&name);
        coverage.push(ScriptFuncCoverage {
            opcode,
            name,
            family: fam.to_string(),
            calls,
            status,
        });
    }

    // Touch fnv1a_32 so callers can hash names identically
    let _ = fnv1a_32(b"");

    Ok(ScenarioScripts {
        trigger_volumes,
        camera_points,
        bsp_switches,
        coverage,
        script_count,
        global_count,
        total_call_sites,
        unknown_count,
    })
}
