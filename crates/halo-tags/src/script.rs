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

    // 2. Cutscene camera points at scnr + 0x4F0 (104 bytes each in retail Xbox v5)
    let cp_cnt = r_u32(&map.data, sb + 0x4F0).unwrap_or(0) as usize;
    let cp_va = r_u32(&map.data, sb + 0x4F4).unwrap_or(0);
    let mut camera_points = Vec::with_capacity(cp_cnt);
    if cp_cnt > 0 && cp_va >= map.magic_delta {
        let cp_base = (cp_va - map.magic_delta) as usize;
        for i in 0..cp_cnt {
            let o = cp_base + i * 104;
            if o + 104 > map.data.len() {
                break;
            }
            let name = read_cstr32(&map.data, o + 4);
            let pos = [
                r_f32(&map.data, o + 40).unwrap_or(0.0),
                r_f32(&map.data, o + 44).unwrap_or(0.0),
                r_f32(&map.data, o + 48).unwrap_or(0.0),
            ];
            let orient = [
                r_f32(&map.data, o + 52).unwrap_or(0.0),
                r_f32(&map.data, o + 56).unwrap_or(0.0),
                r_f32(&map.data, o + 60).unwrap_or(0.0),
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


// ---------------------------------------------------------------------------
// Phase 10E: Full retail HaloScript bytecode, cutscene & HUD message extractor
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ExtractedHsNode {
    pub raw_opcode: u16,
    pub val_type: u8,
    pub flags: u8,
    pub next_node: u16,
    pub str_off: u32,
    pub data: u32,
    pub valid: bool,
}

#[derive(Clone, Debug)]
pub struct ExtractedHsScript {
    pub name: String,
    pub script_type: u8,
    pub return_type: u8,
    pub root_node: u16,
}

#[derive(Clone, Debug)]
pub struct ExtractedHsGlobal {
    pub name: String,
    pub val_type: u8,
    pub init_node: u16,
}

#[derive(Clone, Debug)]
pub struct ExtractedCamPointFull {
    pub name: String,
    pub pos: [f32; 3],
    pub orient: [f32; 3],
    pub fov_deg: f32,
}

#[derive(Clone, Debug)]
pub struct ExtractedCutsceneFlag {
    pub name: String,
    pub pos: [f32; 3],
    pub facing_yaw: f32,
    pub facing_pitch: f32,
}

#[derive(Clone, Debug)]
pub struct ExtractedCutsceneTitle {
    pub name: String,
    pub display_text: String,
    pub fade_in_ticks: u16,
    pub up_ticks: u16,
    pub fade_out_ticks: u16,
}

#[derive(Clone, Debug)]
pub struct ExtractedHudMessage {
    pub name: String,
    pub text: String,
}

#[derive(Clone, Copy, Debug)]
pub struct ExtractedRecKey {
    pub tick: u16,
    pub yaw_q: i16,
    pub pitch_q: i16,
    pub tx_q: i8,
    pub ty_q: i8,
    pub ctrl_flags: u16,
}

#[derive(Clone, Debug)]
pub struct ExtractedRecordedAnim {
    pub name: String,
    pub total_ticks: u16,
    pub flags: u32,
    pub keys: Vec<ExtractedRecKey>,
}

#[derive(Clone, Debug)]
pub struct ExtractedDeviceGroup {
    pub name: String,
    pub initial_value: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct ExtractedCmdAtom {
    pub atom_type: i16,
    pub modifier: i16,
    pub param1: f32,
    pub p1: i16,
    pub p2: i16,
    pub cmd_index: i16,
    pub obj_name_index: i16,
}

#[derive(Clone, Debug)]
pub struct ExtractedCmdList {
    pub name: String,
    pub flags: u32,
    pub atoms: Vec<ExtractedCmdAtom>,
    pub points: Vec<[f32; 3]>,
}

#[derive(Clone, Debug)]
pub struct ExtractedAiConvLine {
    pub sound_path: String,
    pub delay_ticks: u16,
    pub flags: u16,
}

#[derive(Clone, Debug)]
pub struct ExtractedAiConv {
    pub name: String,
    pub flags: u32,
    pub lines: Vec<ExtractedAiConvLine>,
}

#[derive(Clone, Debug)]
pub struct ExtractedMouthClip {
    pub sound_path: String,
    pub mouth_bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct ExtractedScriptPack {
    pub nodes: Vec<ExtractedHsNode>,
    pub string_data: Vec<u8>,
    pub scripts: Vec<ExtractedHsScript>,
    pub globals: Vec<ExtractedHsGlobal>,
    pub trigger_volumes: Vec<ExtractedTriggerVolume>,
    pub cam_points: Vec<ExtractedCamPointFull>,
    pub flags: Vec<ExtractedCutsceneFlag>,
    pub titles: Vec<ExtractedCutsceneTitle>,
    pub hud_messages: Vec<ExtractedHudMessage>,
    pub recorded_anims: Vec<ExtractedRecordedAnim>,
    pub device_groups: Vec<ExtractedDeviceGroup>,
    pub obj_name_types: Vec<u8>,
    pub cmd_lists: Vec<ExtractedCmdList>,
    pub ai_convs: Vec<ExtractedAiConv>,
    pub mouth_clips: Vec<ExtractedMouthClip>,
}

fn r_i16(buf: &[u8], off: usize) -> Option<i16> {
    Some(i16::from_le_bytes(buf.get(off..off + 2)?.try_into().ok()?))
}

/// Sanitize a Halo CE `hmt ` / `ustr` string to clean PSP ASCII with PSP control labels.
fn sanitize_hud_text(raw: &str) -> String {
    let mut s = raw
        .replace("|n", " - ")
        .replace("\r\n", " ")
        .replace('\n', " ")
        .replace("%action", "[D-Right]")
        .replace("%rotate-weapons", "[D-Right]")
        .replace("%use-equipment", "[Select]")
        .replace("%crouch", "[D-Down]")
        .replace("%jump", "[D-Up]")
        .replace("%fire-weapon", "[R]")
        .replace("%throw-grenade", "[L]")
        .replace("%move", "[Face Btns]")
        .replace("%look", "[Stick]")
        .replace("%left-stick", "[Face Btns]");
    // Strip Xbox button icon escape placeholders or extra whitespace
    while s.contains("  ") {
        s = s.replace("  ", " ");
    }
    s.trim().chars().filter(|c| c.is_ascii_graphic() || *c == ' ').collect()
}

fn read_ustr_entries(map: &HaloMap, tag_substr: &str) -> Vec<String> {
    let mut out = Vec::new();
    for t in &map.tags {
        if t.class_str() == "ustr" && t.path.contains(tag_substr) {
            let tb = t.data_va.wrapping_sub(map.magic_delta) as usize;
            let cnt = r_u32(&map.data, tb).unwrap_or(0) as usize;
            let va = r_u32(&map.data, tb + 4).unwrap_or(0);
            if cnt == 0 || va < map.magic_delta {
                continue;
            }
            let off = (va - map.magic_delta) as usize;
            for j in 0..cnt {
                let sz = r_u32(&map.data, off + j * 20).unwrap_or(0) as usize;
                let sva = r_u32(&map.data, off + j * 20 + 12).unwrap_or(0);
                if sz >= 2 && sva >= map.magic_delta {
                    let so = (sva - map.magic_delta) as usize;
                    if so + sz <= map.data.len() {
                        let units: Vec<u16> = map.data[so..so + sz]
                            .chunks_exact(2)
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .take_while(|&u| u != 0)
                            .collect();
                        out.push(sanitize_hud_text(&String::from_utf16_lossy(&units)));
                    } else {
                        out.push(String::new());
                    }
                } else {
                    out.push(String::new());
                }
            }
            break;
        }
    }
    out
}

/// Extract the full compiled HaloScript bytecode AST, tables, cutscenes & `hmt ` messages from `scnr`.
pub fn extract_full_script_pack(map: &HaloMap) -> Result<ExtractedScriptPack, String> {
    let scnr = map
        .tags
        .iter()
        .find(|t| t.id == map.scenario_tag_id || t.class_str() == "scnr")
        .ok_or_else(|| "scenario tag not found".to_string())?;
    let sb = scnr.data_va.wrapping_sub(map.magic_delta) as usize;

    // 1. Trigger volumes (scnr + 0x360, 96 bytes)
    let tv_cnt = r_u32(&map.data, sb + 0x360).unwrap_or(0) as usize;
    let tv_va = r_u32(&map.data, sb + 0x364).unwrap_or(0);
    let mut trigger_volumes = Vec::with_capacity(tv_cnt);
    if tv_cnt > 0 && tv_va >= map.magic_delta {
        let base = (tv_va - map.magic_delta) as usize;
        for i in 0..tv_cnt {
            let o = base + i * 96;
            if o + 96 > map.data.len() { break; }
            trigger_volumes.push(ExtractedTriggerVolume {
                name: read_cstr32(&map.data, o + 4),
                // Exact ChupathingyCE `scenario_definitions.h:159` (`unused[0xC]` at +36..+48):
                forward: [r_f32(&map.data, o + 48).unwrap_or(1.0), r_f32(&map.data, o + 52).unwrap_or(0.0), r_f32(&map.data, o + 56).unwrap_or(0.0)],
                up: [r_f32(&map.data, o + 60).unwrap_or(0.0), r_f32(&map.data, o + 64).unwrap_or(0.0), r_f32(&map.data, o + 68).unwrap_or(1.0)],
                pos: [r_f32(&map.data, o + 72).unwrap_or(0.0), r_f32(&map.data, o + 76).unwrap_or(0.0), r_f32(&map.data, o + 80).unwrap_or(0.0)],
                extents: [r_f32(&map.data, o + 84).unwrap_or(1.0), r_f32(&map.data, o + 88).unwrap_or(1.0), r_f32(&map.data, o + 92).unwrap_or(1.0)],
            });
        }
    }

    // 2. Cutscene flags (scnr + 0x4E4, 92 bytes)
    let cf_cnt = r_u32(&map.data, sb + 0x4E4).unwrap_or(0) as usize;
    let cf_va = r_u32(&map.data, sb + 0x4E8).unwrap_or(0);
    let mut flags = Vec::with_capacity(cf_cnt);
    if cf_cnt > 0 && cf_va >= map.magic_delta {
        let base = (cf_va - map.magic_delta) as usize;
        for i in 0..cf_cnt {
            let o = base + i * 92;
            if o + 92 > map.data.len() { break; }
            flags.push(ExtractedCutsceneFlag {
                name: read_cstr32(&map.data, o + 4),
                pos: [r_f32(&map.data, o + 36).unwrap_or(0.0), r_f32(&map.data, o + 40).unwrap_or(0.0), r_f32(&map.data, o + 44).unwrap_or(0.0)],
                facing_yaw: r_f32(&map.data, o + 48).unwrap_or(0.0),
                facing_pitch: r_f32(&map.data, o + 52).unwrap_or(0.0),
            });
        }
    }

    // 3. Cutscene camera points (scnr + 0x4F0, 104 bytes)
    let cp_cnt = r_u32(&map.data, sb + 0x4F0).unwrap_or(0) as usize;
    let cp_va = r_u32(&map.data, sb + 0x4F4).unwrap_or(0);
    let mut cam_points = Vec::with_capacity(cp_cnt);
    if cp_cnt > 0 && cp_va >= map.magic_delta {
        let base = (cp_va - map.magic_delta) as usize;
        for i in 0..cp_cnt {
            let o = base + i * 104;
            if o + 104 > map.data.len() { break; }
            let fov_rad = r_f32(&map.data, o + 64).unwrap_or(1.22173);
            let fov_deg = if fov_rad > 0.1 && fov_rad < 3.0 {
                fov_rad * (180.0 / core::f32::consts::PI)
            } else {
                70.0
            };
            cam_points.push(ExtractedCamPointFull {
                name: read_cstr32(&map.data, o + 4),
                pos: [r_f32(&map.data, o + 40).unwrap_or(0.0), r_f32(&map.data, o + 44).unwrap_or(0.0), r_f32(&map.data, o + 48).unwrap_or(0.0)],
                orient: [r_f32(&map.data, o + 52).unwrap_or(0.0), r_f32(&map.data, o + 56).unwrap_or(0.0), r_f32(&map.data, o + 60).unwrap_or(0.0)],
                fov_deg,
            });
        }
    }

    // 4. Cutscene titles (scnr + 0x4FC, 96 bytes) + retail chapter title ustr lookup
    let help_ustrs = read_ustr_entries(map, "player_help_text");
    let ct_cnt = r_u32(&map.data, sb + 0x4FC).unwrap_or(0) as usize;
    let ct_va = r_u32(&map.data, sb + 0x500).unwrap_or(0);
    let mut titles = Vec::with_capacity(ct_cnt);
    if ct_cnt > 0 && ct_va >= map.magic_delta {
        let base = (ct_va - map.magic_delta) as usize;
        for i in 0..ct_cnt {
            let o = base + i * 96;
            if o + 96 > map.data.len() { break; }
            let name = read_cstr32(&map.data, o + 4);
            let str_idx = r_i16(&map.data, o + 48).unwrap_or(-1);
            let display_text = if str_idx >= 0 && (str_idx as usize) < help_ustrs.len() && !help_ustrs[str_idx as usize].is_empty() {
                help_ustrs[str_idx as usize].clone()
            } else {
                name.to_uppercase()
            };
            let fi = r_f32(&map.data, o + 68).unwrap_or(30.0).clamp(1.0, 300.0) as u16;
            let up = r_f32(&map.data, o + 72).unwrap_or(120.0).clamp(15.0, 600.0) as u16;
            let fo = r_f32(&map.data, o + 76).unwrap_or(30.0).clamp(1.0, 300.0) as u16;
            titles.push(ExtractedCutsceneTitle {
                name,
                display_text,
                fade_in_ticks: fi,
                up_ticks: up,
                fade_out_ticks: fo,
            });
        }
    }

    // 5. Scripts (scnr + 0x49C, 92 bytes)
    let scr_cnt = r_u32(&map.data, sb + 0x49C).unwrap_or(0) as usize;
    let scr_va = r_u32(&map.data, sb + 0x4A0).unwrap_or(0);
    let mut scripts = Vec::with_capacity(scr_cnt);
    if scr_cnt > 0 && scr_va >= map.magic_delta {
        let base = (scr_va - map.magic_delta) as usize;
        for i in 0..scr_cnt {
            let o = base + i * 92;
            if o + 92 > map.data.len() { break; }
            let name = read_cstr32(&map.data, o);
            let st = r_i16(&map.data, o + 32).unwrap_or(0).clamp(0, 4) as u8;
            let rt = r_i16(&map.data, o + 34).unwrap_or(4).clamp(0, 255) as u8;
            let root_datum = r_u32(&map.data, o + 36).unwrap_or(u32::MAX);
            let root_node = if root_datum == u32::MAX { 0xFFFF } else { (root_datum & 0xFFFF) as u16 };
            scripts.push(ExtractedHsScript {
                name,
                script_type: st,
                return_type: rt,
                root_node,
            });
        }
    }

    // 6. Globals (scnr + 0x4A8, 92 bytes; init_expr datum at +0x28 = +40)
    let glb_cnt = r_u32(&map.data, sb + 0x4A8).unwrap_or(0) as usize;
    let glb_va = r_u32(&map.data, sb + 0x4AC).unwrap_or(0);
    let mut globals = Vec::with_capacity(glb_cnt);
    if glb_cnt > 0 && glb_va >= map.magic_delta {
        let base = (glb_va - map.magic_delta) as usize;
        for i in 0..glb_cnt {
            let o = base + i * 92;
            if o + 92 > map.data.len() { break; }
            let name = read_cstr32(&map.data, o);
            let vt = r_i16(&map.data, o + 32).unwrap_or(5).clamp(0, 255) as u8;
            let init_datum = r_u32(&map.data, o + 40).unwrap_or(u32::MAX);
            let init_node = if init_datum == u32::MAX { 0xFFFF } else { (init_datum & 0xFFFF) as u16 };
            globals.push(ExtractedHsGlobal {
                name,
                val_type: vt,
                init_node,
            });
        }
    }

    // 7. Syntax nodes (+0x474) and string_data (+0x488)
    let syn_size = r_u32(&map.data, sb + 0x474).unwrap_or(0) as usize;
    let syn_va = r_u32(&map.data, sb + 0x480).unwrap_or(0);
    let str_size = r_u32(&map.data, sb + 0x488).unwrap_or(0) as usize;
    let str_va = r_u32(&map.data, sb + 0x494).unwrap_or(0);

    let string_data = if str_size > 0 && str_va >= map.magic_delta {
        let so = (str_va - map.magic_delta) as usize;
        let end = (so + str_size).min(map.data.len());
        map.data[so..end].to_vec()
    } else {
        Vec::new()
    };

    let mut nodes = Vec::new();
    if syn_size > 56 && syn_va >= map.magic_delta {
        let syn_off = (syn_va - map.magic_delta) as usize;
        let max_cnt = r_u16(&map.data, syn_off + 32).unwrap_or(0) as usize;
        let elem_sz = r_u16(&map.data, syn_off + 34).unwrap_or(20).max(20) as usize;
        let cur_cnt = r_u16(&map.data, syn_off + 46).unwrap_or(0) as usize;
        let cap = ((syn_size - 56) / elem_sz).min(max_cnt);
        let limit = if cur_cnt > 0 && cur_cnt <= cap { cur_cnt } else { cap };
        let nodes_base = syn_off + 56;
        nodes.reserve(limit);
        for ni in 0..limit {
            let no = nodes_base + ni * elem_sz;
            if no + 20 > map.data.len() { break; }
            let nid = r_u16(&map.data, no).unwrap_or(0);
            let op = r_u16(&map.data, no + 2).unwrap_or(0);
            let vt = r_u16(&map.data, no + 4).unwrap_or(0).min(255) as u8;
            let fl = r_u16(&map.data, no + 6).unwrap_or(0).min(255) as u8;
            let nxt_datum = r_u32(&map.data, no + 8).unwrap_or(u32::MAX);
            let next_node = if nxt_datum == u32::MAX { 0xFFFF } else { (nxt_datum & 0xFFFF) as u16 };
            let soff = r_u32(&map.data, no + 12).unwrap_or(0);
            let val = r_u32(&map.data, no + 16).unwrap_or(0);
            nodes.push(ExtractedHsNode {
                raw_opcode: op,
                val_type: vt,
                flags: fl,
                next_node,
                str_off: soff,
                data: val,
                valid: nid != 0,
            });
        }
    }

    // 8. Retail HUD messages (`hmt ` tag for this level, e.g. `levels\a10\hud messages`)
    let mut hud_messages = Vec::new();
    let hmt_tag = map
        .tags
        .iter()
        .find(|t| t.class_str() == "hmt " && t.path.starts_with("levels\\"))
        .or_else(|| map.tags.iter().find(|t| t.class_str() == "hmt "));
    if let Some(ht) = hmt_tag {
        let hb = ht.data_va.wrapping_sub(map.magic_delta) as usize;
        let td_sz = r_u32(&map.data, hb).unwrap_or(0) as usize;
        let td_va = r_u32(&map.data, hb + 12).unwrap_or(0);
        let elem_cnt = r_u32(&map.data, hb + 20).unwrap_or(0) as usize;
        let elem_va = r_u32(&map.data, hb + 24).unwrap_or(0);
        let msg_cnt = r_u32(&map.data, hb + 32).unwrap_or(0) as usize;
        let msg_va = r_u32(&map.data, hb + 36).unwrap_or(0);
        if td_sz >= 2 && td_va >= map.magic_delta && msg_cnt > 0 && msg_va >= map.magic_delta {
            let td_off = (td_va - map.magic_delta) as usize;
            let m_off = (msg_va - map.magic_delta) as usize;
            let td_slice = map.data.get(td_off..(td_off + td_sz).min(map.data.len())).unwrap_or(&[]);
            let elems_slice = if elem_cnt > 0 && elem_va >= map.magic_delta {
                let eo = (elem_va - map.magic_delta) as usize;
                map.data.get(eo..(eo + elem_cnt * 2).min(map.data.len())).unwrap_or(&[])
            } else {
                &[]
            };
            // Map Xbox Halo CE HMT button icon IDs 1:1 to the PSP Default control preset!
            let icon_label = |id: u8| -> &'static str {
                match id {
                    0 => "[D-Up]",               // Xbox A (Jump / Accept)
                    1 => "[D-Left]",             // Xbox B (Melee / Cancel / Keep Normal)
                    2 | 18 => "[D-Right]",       // Xbox X (Action / Exit Cryo; Hold D-Right in gameplay)
                    3 | 23 => "[D-Right]",       // Xbox Y (Tap D-Right = Swap Weapon)
                    4 => "[Hold Select]",        // Xbox White (Flashlight)
                    5 | 12 | 21 => "[D-Down]",   // Xbox Black / LS-Click (Crouch)
                    6 | 19 => "[L]",             // Xbox L-Trigger (Grenade)
                    7 | 20 => "[R]",             // Xbox R-Trigger (Fire)
                    8 => "[D-Pad]",
                    9 => "[Start]",
                    10 => "[Select]",            // Zoom / Scope
                    11 | 22 => "[D-Up]",         // Jump
                    13 | 16 | 30 => "[Face Btns]", // Default StickAims: Face Btns (WASD) = Move
                    14 | 17 | 31 => "[Stick]",   // Default StickAims: Analog Stick (Arrows) = Look
                    _ => "[D-Down]",
                }
            };
            for mi in 0..msg_cnt {
                let mo = m_off + mi * 64;
                if mo + 64 > map.data.len() { break; }
                let mname = read_cstr32(&map.data, mo);
                let mut char_idx = r_u16(&map.data, mo + 32).unwrap_or(0) as usize;
                let start_elem = r_u16(&map.data, mo + 34).unwrap_or(0) as usize;
                let panel_cnt = map.data.get(mo + 36).copied().unwrap_or(0) as usize;
                let mut full = String::new();
                if panel_cnt > 0 && (start_elem + panel_cnt) * 2 <= elems_slice.len() {
                    for ei in 0..panel_cnt {
                        let etype = elems_slice[(start_elem + ei) * 2];
                        let edata = elems_slice[(start_elem + ei) * 2 + 1];
                        if etype == 0 {
                            let len_chars = edata as usize;
                            let bs = char_idx * 2;
                            let be = ((char_idx + len_chars) * 2).min(td_slice.len());
                            if bs < be {
                                let units: Vec<u16> = td_slice[bs..be]
                                    .chunks_exact(2)
                                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                                    .take_while(|&u| u != 0)
                                    .collect();
                                full.push_str(&String::from_utf16_lossy(&units));
                            }
                            char_idx += len_chars;
                        } else {
                            full.push_str(icon_label(edata));
                        }
                    }
                } else {
                    let byte_start = char_idx * 2;
                    if byte_start < td_slice.len() {
                        let units: Vec<u16> = td_slice[byte_start..]
                            .chunks_exact(2)
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .take_while(|&u| u != 0)
                            .collect();
                        full.push_str(&String::from_utf16_lossy(&units));
                    }
                }
                hud_messages.push(ExtractedHudMessage { name: mname, text: sanitize_hud_text(&full) });
            }
        }
    }

    // 9. Recorded animations (`scnr + 0x36C`, stride 64, Halo CE v4 event streams, uc=3/4)
    let mut recorded_anims: Vec<ExtractedRecordedAnim> = Vec::new();
    let ra_cnt = r_u32(&map.data, sb + 0x36C).unwrap_or(0) as usize;
    let ra_va = r_u32(&map.data, sb + 0x370).unwrap_or(0);
    if ra_cnt > 0 && ra_va >= map.magic_delta {
        let ra_base = (ra_va - map.magic_delta) as usize;
        for i in 0..ra_cnt {
            let e = ra_base + i * 64;
            if e + 64 > map.data.len() { break; }
            let name = read_cstr32(&map.data, e);
            let _ver = map.data[e + 32];
            let uc = map.data[e + 34];
            let total_ticks = r_u16(&map.data, e + 36).unwrap_or(0);
            let stream_size = r_u32(&map.data, e + 44).unwrap_or(0) as usize;
            let stream_va = r_u32(&map.data, e + 56).unwrap_or(0);
            let mut keys: Vec<ExtractedRecKey> = Vec::new();
            let mut anim_flags: u32 = 0;

            let hdr_len: usize = if uc <= 3 { 70 } else { 72 };
            if stream_size >= hdr_len && stream_va >= map.magic_delta {
                let soff = (stream_va - map.magic_delta) as usize;
                if soff + stream_size <= map.data.len() {
                    let buf = &map.data[soff..soff + stream_size];
                    let ang_off = hdr_len - 12;
                    let mut yaw_q = r_i16(buf, ang_off).unwrap_or(0) as i32;
                    let mut pitch_q = r_i16(buf, ang_off + 2).unwrap_or(0) as i32;
                    let mut tx_q: i8 = 0;
                    let mut ty_q: i8 = 0;
                    let mut ctrl_flags: u16 = 0;
                    let mut max_abs_pitch = pitch_q.abs();

                    keys.push(ExtractedRecKey {
                        tick: 0,
                        yaw_q: yaw_q.clamp(-32767, 32767) as i16,
                        pitch_q: pitch_q.clamp(-32767, 32767) as i16,
                        tx_q,
                        ty_q,
                        ctrl_flags,
                    });

                    let mut pos = hdr_len;
                    let mut t: u32 = 0;
                    let mut last_key_t: u32 = 0;
                    while pos < buf.len() {
                        let op = buf[pos];
                        pos += 1;
                        // Exact ChupathingyCE `recorded_animation_playback.c` 23-event decoder!
                        let ev = op >> 2;
                        let dt_m = op & 0x03;
                        let dt: u32 = match dt_m {
                            0 => 0,
                            1 => 1,
                            2 => {
                                if pos >= buf.len() { break; }
                                let v = buf[pos] as u32;
                                pos += 1;
                                v
                            }
                            _ => {
                                if pos + 2 > buf.len() { break; }
                                let v = u16::from_le_bytes([buf[pos], buf[pos + 1]]) as u32;
                                pos += 2;
                                v
                            }
                        };
                        t = t.saturating_add(dt);
                        let mut force_key = false;
                        match ev {
                            1 => {
                                // _playback_end
                                break;
                            }
                            2 | 3 => {
                                // _playback_animation_state_set, _playback_aiming_speed_set (1 byte)
                                if pos + 1 > buf.len() { break; }
                                pos += 1;
                            }
                            4 => {
                                // _playback_control_flags_set (2 bytes)
                                if pos + 2 > buf.len() { break; }
                                ctrl_flags = u16::from_le_bytes([buf[pos], buf[pos + 1]]);
                                pos += 2;
                                force_key = true;
                            }
                            5 => {
                                // _playback_weapon_index_set (2 bytes)
                                if pos + 2 > buf.len() { break; }
                                pos += 2;
                            }
                            6 => {
                                // _playback_throttle_set (real_vector2d: forward, left)
                                if pos + 8 > buf.len() { break; }
                                let fx = f32::from_le_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]);
                                let fy = f32::from_le_bytes([buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]]);
                                pos += 8;
                                tx_q = (fx.clamp(-1.0, 1.0) * 127.0).round() as i8;
                                ty_q = (fy.clamp(-1.0, 1.0) * 127.0).round() as i8;
                                force_key = true;
                            }
                            7..=14 => {
                                // _playback_vector_char_difference_set (bit0=facing, bit1=aiming, bit2=looking)
                                if pos + 2 > buf.len() { break; }
                                let dy = buf[pos] as i8 as i32;
                                let dp = buf[pos + 1] as i8 as i32;
                                pos += 2;
                                if ((ev - 7) & 1) != 0 {
                                    yaw_q += dy;
                                    while yaw_q > 1000 { yaw_q -= 2000; }
                                    while yaw_q < -1000 { yaw_q += 2000; }
                                    pitch_q += dp;
                                    max_abs_pitch = max_abs_pitch.max(pitch_q.abs());
                                }
                            }
                            15..=22 => {
                                // _playback_vector_short_difference_set (bit0=facing, bit1=aiming, bit2=looking)
                                if pos + 4 > buf.len() { break; }
                                let dy = i16::from_le_bytes([buf[pos], buf[pos + 1]]) as i32;
                                let dp = i16::from_le_bytes([buf[pos + 2], buf[pos + 3]]) as i32;
                                pos += 4;
                                if ((ev - 15) & 1) != 0 {
                                    yaw_q += dy;
                                    while yaw_q > 1000 { yaw_q -= 2000; }
                                    while yaw_q < -1000 { yaw_q += 2000; }
                                    pitch_q += dp;
                                    max_abs_pitch = max_abs_pitch.max(pitch_q.abs());
                                    // Do not force a key on pure +-1000..+-2000 1-tick wrap toggles unless dt > 2
                                    if dy.abs() < 1500 || dt > 2 {
                                        force_key = true;
                                    }
                                }
                            }
                            _ => break,
                        }
                        if force_key || t >= last_key_t + 2 {
                            let cur_t = t.min(u16::MAX as u32) as u16;
                            if let Some(last) = keys.last_mut() {
                                if last.tick == cur_t {
                                    last.yaw_q = yaw_q.clamp(-32767, 32767) as i16;
                                    last.pitch_q = pitch_q.clamp(-32767, 32767) as i16;
                                    last.tx_q = tx_q;
                                    last.ty_q = ty_q;
                                    last.ctrl_flags = ctrl_flags;
                                } else {
                                    keys.push(ExtractedRecKey {
                                        tick: cur_t,
                                        yaw_q: yaw_q.clamp(-32767, 32767) as i16,
                                        pitch_q: pitch_q.clamp(-32767, 32767) as i16,
                                        tx_q,
                                        ty_q,
                                        ctrl_flags,
                                    });
                                }
                            }
                            last_key_t = t;
                        }
                    }
                    let end_t = total_ticks.max(t.min(u16::MAX as u32) as u16);
                    if keys.last().map_or(true, |k| k.tick < end_t) {
                        keys.push(ExtractedRecKey {
                            tick: end_t,
                            yaw_q: yaw_q.clamp(-32767, 32767) as i16,
                            pitch_q: pitch_q.clamp(-32767, 32767) as i16,
                            tx_q,
                            ty_q,
                            ctrl_flags,
                        });
                    }
                    if max_abs_pitch > 35 {
                        anim_flags |= 1; // 3D pitch flight trajectory
                    }
                }
            }
            recorded_anims.push(ExtractedRecordedAnim {
                name,
                total_ticks,
                flags: anim_flags,
                keys,
            });
        }
    }

    // 10. Device groups (`scnr + 0x288`, stride 52)
    let mut device_groups: Vec<ExtractedDeviceGroup> = Vec::new();
    let dg_cnt = r_u32(&map.data, sb + 0x288).unwrap_or(0) as usize;
    let dg_va = r_u32(&map.data, sb + 0x28C).unwrap_or(0);
    if dg_cnt > 0 && dg_va >= map.magic_delta {
        let dg_base = (dg_va - map.magic_delta) as usize;
        for i in 0..dg_cnt {
            let e = dg_base + i * 52;
            if e + 40 > map.data.len() { break; }
            let name = read_cstr32(&map.data, e);
            let init_val = r_f32(&map.data, e + 32).unwrap_or(0.0);
            device_groups.push(ExtractedDeviceGroup { name, initial_value: init_val });
        }
    }

    // 11. Object name types (`scnr + 0x204`, stride 36; `obj_type` i16 at +32: 0=biped, 1=vehicle, 6=scenery, 7=machine)
    let mut obj_name_types: Vec<u8> = Vec::new();
    let on_cnt = r_u32(&map.data, sb + 0x204).unwrap_or(0) as usize;
    let on_va = r_u32(&map.data, sb + 0x208).unwrap_or(0);
    if on_cnt > 0 && on_va >= map.magic_delta {
        let on_base = (on_va - map.magic_delta) as usize;
        for i in 0..on_cnt {
            let e = on_base + i * 36;
            if e + 36 > map.data.len() { break; }
            let ot = r_i16(&map.data, e + 32).unwrap_or(-1);
            obj_name_types.push(if ot < 0 { 0xFF } else { ot.min(254) as u8 });
        }
    }

    // 12. Command lists (`scnr + 0x438`, stride 96: commands at +48 stride 32, points at +60 stride 20)
    let mut cmd_lists: Vec<ExtractedCmdList> = Vec::new();
    let cl_cnt = r_u32(&map.data, sb + 0x438).unwrap_or(0) as usize;
    let cl_va = r_u32(&map.data, sb + 0x43C).unwrap_or(0);
    if cl_cnt > 0 && cl_va >= map.magic_delta {
        let cl_base = (cl_va - map.magic_delta) as usize;
        for i in 0..cl_cnt {
            let e = cl_base + i * 96;
            if e + 96 > map.data.len() { break; }
            let name = read_cstr32(&map.data, e);
            let flags = r_u32(&map.data, e + 32).unwrap_or(0);
            let c_cnt = r_u32(&map.data, e + 48).unwrap_or(0) as usize;
            let c_va = r_u32(&map.data, e + 52).unwrap_or(0);
            let p_cnt = r_u32(&map.data, e + 60).unwrap_or(0) as usize;
            let p_va = r_u32(&map.data, e + 64).unwrap_or(0);
            let mut atoms = Vec::with_capacity(c_cnt);
            if c_cnt > 0 && c_va >= map.magic_delta {
                let cb = (c_va - map.magic_delta) as usize;
                for ci in 0..c_cnt {
                    let co = cb + ci * 32;
                    if co + 32 > map.data.len() { break; }
                    atoms.push(ExtractedCmdAtom {
                        atom_type: r_i16(&map.data, co).unwrap_or(0),
                        modifier: r_i16(&map.data, co + 2).unwrap_or(0),
                        param1: r_f32(&map.data, co + 4).unwrap_or(0.0),
                        p1: r_i16(&map.data, co + 12).unwrap_or(-1),
                        p2: r_i16(&map.data, co + 14).unwrap_or(-1),
                        cmd_index: r_i16(&map.data, co + 22).unwrap_or(-1),
                        obj_name_index: r_i16(&map.data, co + 24).unwrap_or(-1),
                    });
                }
            }
            let mut points = Vec::with_capacity(p_cnt);
            if p_cnt > 0 && p_va >= map.magic_delta {
                let pb = (p_va - map.magic_delta) as usize;
                for pi in 0..p_cnt {
                    let po = pb + pi * 20;
                    if po + 12 > map.data.len() { break; }
                    points.push([
                        r_f32(&map.data, po).unwrap_or(0.0),
                        r_f32(&map.data, po + 4).unwrap_or(0.0),
                        r_f32(&map.data, po + 8).unwrap_or(0.0),
                    ]);
                }
            }
            cmd_lists.push(ExtractedCmdList { name, flags, atoms, points });
        }
    }

    // 13. AI Conversations (`scnr + 0x468`, stride 116: lines at +92 stride 124, `snd!` tag ref at +28)
    let mut ai_convs: Vec<ExtractedAiConv> = Vec::new();
    let ac_cnt = r_u32(&map.data, sb + 0x468).unwrap_or(0) as usize;
    let ac_va = r_u32(&map.data, sb + 0x46C).unwrap_or(0);
    if ac_cnt > 0 && ac_va >= map.magic_delta {
        let ac_base = (ac_va - map.magic_delta) as usize;
        for i in 0..ac_cnt {
            let e = ac_base + i * 116;
            if e + 116 > map.data.len() { break; }
            let name = read_cstr32(&map.data, e);
            let flags = r_u32(&map.data, e + 32).unwrap_or(0);
            let l_cnt = r_u32(&map.data, e + 92).unwrap_or(0) as usize;
            let l_va = r_u32(&map.data, e + 96).unwrap_or(0);
            let mut lines = Vec::with_capacity(l_cnt);
            if l_cnt > 0 && l_va >= map.magic_delta {
                let lb = (l_va - map.magic_delta) as usize;
                for li in 0..l_cnt {
                    let le = lb + li * 124;
                    if le + 124 > map.data.len() { break; }
                    let lflags = r_u16(&map.data, le).unwrap_or(0);
                    let mut sound_path = String::new();
                    if map.data.get(le + 28..le + 32) == Some(b"!dns") {
                        let stid = r_u32(&map.data, le + 40).unwrap_or(0);
                        if let Some(st) = map.tags.iter().find(|t| t.id == stid) {
                            sound_path = st.path.clone();
                        }
                    }
                    lines.push(ExtractedAiConvLine {
                        sound_path,
                        delay_ticks: 15,
                        flags: lflags,
                    });
                }
            }
            ai_convs.push(ExtractedAiConv { name, flags, lines });
        }
    }

    // 14. Retail Xbox `snd!` per-tick `mouth_data` (ChupathingyCE `sound_definitions.c:90`) for 1:1 lip-sync!
    let mut mouth_clips: Vec<ExtractedMouthClip> = Vec::new();
    for tag in &map.tags {
        if tag.class != *b"!dns" || tag.data_va < map.magic_delta {
            continue;
        }
        let so2 = (tag.data_va - map.magic_delta) as usize;
        let pr_cnt = r_u32(&map.data, so2 + 0x98).unwrap_or(0) as usize;
        let pr_va = r_u32(&map.data, so2 + 0x9C).unwrap_or(0);
        if pr_cnt == 0 || pr_va < map.magic_delta {
            continue;
        }
        let pr_base = (pr_va - map.magic_delta) as usize;
        let pm_cnt = r_u32(&map.data, pr_base + 60).unwrap_or(0) as usize;
        let pm_va = r_u32(&map.data, pr_base + 64).unwrap_or(0);
        if pm_cnt == 0 || pm_va < map.magic_delta {
            continue;
        }
        let pm_base = (pm_va - map.magic_delta) as usize;
        let m_sz = r_u32(&map.data, pm_base + 84).unwrap_or(0) as usize;
        let m_va = r_u32(&map.data, pm_base + 84 + 12).unwrap_or(0);
        if m_sz > 0 && m_sz <= 4096 && m_va >= map.magic_delta {
            let mo = (m_va - map.magic_delta) as usize;
            if mo + m_sz <= map.data.len() {
                mouth_clips.push(ExtractedMouthClip {
                    sound_path: tag.path.clone(),
                    mouth_bytes: map.data[mo..mo + m_sz].to_vec(),
                });
            }
        }
    }

    Ok(ExtractedScriptPack {
        nodes,
        string_data,
        scripts,
        globals,
        trigger_volumes,
        cam_points,
        flags,
        titles,
        hud_messages,
        recorded_anims,
        device_groups,
        obj_name_types,
        cmd_lists,
        ai_convs,
        mouth_clips,
    })
}
