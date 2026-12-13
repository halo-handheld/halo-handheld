//! Phase 10E: Cook `packs/<map>/scripts.hpak` from retail Xbox Halo CE `scnr` HaloScript bytecode.
//!
//! Canonicalizes every built-in function call by name to `pack_format::script_pack::hs_op::*`
//! at cook time so the PSP `#![no_std]` VM executes with O(1) opcode dispatch and zero string compares!

use halo_tags::{ai::fnv1a_32, anim::extract_cutscene_antr_clip, script::extract_full_script_pack, HaloMap};
use pack_format::script_pack::*;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

fn pad4(buf: &mut Vec<u8>) {
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

fn push_struct<T>(buf: &mut Vec<u8>, v: &T) {
    let bytes = unsafe {
        core::slice::from_raw_parts(v as *const T as *const u8, core::mem::size_of::<T>())
    };
    buf.extend_from_slice(bytes);
}

fn cstr_at<'a>(strings: &'a [u8], off: u32) -> &'a str {
    let s = off as usize;
    if s >= strings.len() {
        return "";
    }
    let rem = &strings[s..];
    let end = rem.iter().position(|&b| b == 0).unwrap_or(rem.len());
    core::str::from_utf8(&rem[..end]).unwrap_or("")
}

pub fn cook_scripts_pack(map: &HaloMap, out_path: &Path) -> Result<usize, String> {
    let ext = extract_full_script_pack(map)?;

    // Build script-name -> script_index lookup for resolving static script calls unambiguously
    let mut script_by_name: HashMap<String, u16> = HashMap::new();
    for (i, sc) in ext.scripts.iter().enumerate() {
        script_by_name.insert(sc.name.clone(), i as u16);
    }

    // Build packed nodes with canonicalized opcodes on compound call expressions!
    let mut packed_nodes: Vec<PackHsNode> = Vec::with_capacity(ext.nodes.len());
    let mut known_calls = 0usize;
    let mut unknown_calls = 0usize;

    for n in &ext.nodes {
        let mut flags = n.flags & (HS_FLAG_PRIMITIVE | HS_FLAG_SCRIPT | HS_FLAG_GLOBAL);
        if n.valid {
            flags |= HS_FLAG_VALID;
        }
        let mut opcode = n.raw_opcode;
        let mut data = n.data;

        if n.valid && (flags & HS_FLAG_PRIMITIVE) == 0 {
            // Compound expression: data is datum handle to first child (function/script name node)
            let head_idx = if data == u32::MAX {
                HS_NODE_NONE
            } else {
                (data & 0xFFFF) as u16
            };
            data = head_idx as u32;

            if (flags & HS_FLAG_SCRIPT) != 0 {
                // Static script call: verify script index via head node name if available
                if let Some(hn) = ext.nodes.get(head_idx as usize) {
                    let hname = cstr_at(&ext.string_data, hn.str_off);
                    if let Some(&sidx) = script_by_name.get(hname) {
                        opcode = sidx;
                    }
                }
            } else if let Some(hn) = ext.nodes.get(head_idx as usize) {
                let fname = cstr_at(&ext.string_data, hn.str_off);
                let canon = hs_op::from_name(fname);
                if canon != hs_op::UNKNOWN {
                    opcode = canon;
                    known_calls += 1;
                } else if let Some(&sidx) = script_by_name.get(fname) {
                    // Fallback: treat matching script name as static script call
                    flags |= HS_FLAG_SCRIPT;
                    opcode = sidx;
                    known_calls += 1;
                } else {
                    opcode = hs_op::UNKNOWN;
                    unknown_calls += 1;
                }
            } else {
                opcode = hs_op::UNKNOWN;
            }
        } else if n.valid && (flags & HS_FLAG_PRIMITIVE) != 0 && n.val_type == HS_TYPE_FUNCTION_NAME {
            let fname = cstr_at(&ext.string_data, n.str_off);
            let canon = hs_op::from_name(fname);
            if canon != hs_op::UNKNOWN {
                opcode = canon;
            }
        }

        packed_nodes.push(PackHsNode {
            opcode,
            val_type: n.val_type,
            flags,
            next_node: n.next_node,
            _pad: 0,
            str_off: n.str_off,
            data,
        });
    }

    let mut buf: Vec<u8> = Vec::with_capacity(512 * 1024);
    let hdr_size = core::mem::size_of::<ScriptPackHeader>();
    buf.resize(hdr_size, 0);

    let nodes_off = buf.len() as u32;
    for pn in &packed_nodes {
        push_struct(&mut buf, pn);
    }
    pad4(&mut buf);

    let scripts_off = buf.len() as u32;
    for sc in &ext.scripts {
        let ps = PackHsScript {
            name_hash: fnv1a_32(sc.name.as_bytes()),
            script_type: sc.script_type,
            return_type: sc.return_type,
            root_node: sc.root_node,
            _pad: 0,
        };
        push_struct(&mut buf, &ps);
    }
    pad4(&mut buf);

    let globals_off = buf.len() as u32;
    for gl in &ext.globals {
        let pg = PackHsGlobal {
            name_hash: fnv1a_32(gl.name.as_bytes()),
            val_type: gl.val_type,
            _pad: 0,
            init_node: gl.init_node,
            _pad2: 0,
        };
        push_struct(&mut buf, &pg);
    }
    pad4(&mut buf);

    let volumes_off = buf.len() as u32;
    for tv in &ext.trigger_volumes {
        let pv = PackTriggerVolume {
            name_hash: fnv1a_32(tv.name.as_bytes()),
            forward: tv.forward,
            up: tv.up,
            pos: tv.pos,
            extents: tv.extents,
        };
        push_struct(&mut buf, &pv);
    }
    pad4(&mut buf);

    let cam_points_off = buf.len() as u32;
    for cp in &ext.cam_points {
        let pc = PackCamPoint {
            name_hash: fnv1a_32(cp.name.as_bytes()),
            pos: cp.pos,
            orient: cp.orient,
            fov_deg: cp.fov_deg,
        };
        push_struct(&mut buf, &pc);
    }
    pad4(&mut buf);

    let flags_off = buf.len() as u32;
    for fl in &ext.flags {
        let pf = PackCutsceneFlag {
            name_hash: fnv1a_32(fl.name.as_bytes()),
            pos: fl.pos,
            facing_yaw: fl.facing_yaw,
            facing_pitch: fl.facing_pitch,
        };
        push_struct(&mut buf, &pf);
    }
    pad4(&mut buf);

    let titles_off = buf.len() as u32;
    for ct in &ext.titles {
        let mut text = [0u8; 32];
        let tb = ct.display_text.as_bytes();
        let n = tb.len().min(31);
        text[..n].copy_from_slice(&tb[..n]);
        let pt = PackCutsceneTitle {
            name_hash: fnv1a_32(ct.name.as_bytes()),
            fade_in_ticks: ct.fade_in_ticks,
            up_ticks: ct.up_ticks,
            fade_out_ticks: ct.fade_out_ticks,
            _pad: 0,
            text,
        };
        push_struct(&mut buf, &pt);
    }
    pad4(&mut buf);

    let hmt_off = buf.len() as u32;
    for hm in &ext.hud_messages {
        let mut text = [0u8; 128];
        let tb = hm.text.as_bytes();
        let n = tb.len().min(127);
        text[..n].copy_from_slice(&tb[..n]);
        let ph = PackHudMessage {
            name_hash: fnv1a_32(hm.name.as_bytes()),
            text,
        };
        push_struct(&mut buf, &ph);
    }
    pad4(&mut buf);

    let strings_off = buf.len() as u32;
    buf.extend_from_slice(&ext.string_data);
    pad4(&mut buf);

    let mut all_rec_keys: Vec<PackRecKey> = Vec::new();
    let rec_anims_off = buf.len() as u32;
    for ra in &ext.recorded_anims {
        let key_start = all_rec_keys.len() as u32;
        for k in &ra.keys {
            all_rec_keys.push(PackRecKey {
                tick: k.tick,
                yaw_q: k.yaw_q,
                pitch_q: k.pitch_q,
                tx_q: k.tx_q,
                ty_q: k.ty_q,
                ctrl_flags: k.ctrl_flags,
                _pad: 0,
            });
        }
        let pr = PackRecordedAnim {
            name_hash: fnv1a_32(ra.name.as_bytes()),
            key_start,
            key_count: ra.keys.len().min(u16::MAX as usize) as u16,
            total_ticks: ra.total_ticks,
            flags: ra.flags,
        };
        push_struct(&mut buf, &pr);
    }
    pad4(&mut buf);

    let rec_keys_off = buf.len() as u32;
    for rk in &all_rec_keys {
        push_struct(&mut buf, rk);
    }
    pad4(&mut buf);

    let dev_groups_off = buf.len() as u32;
    for dg in &ext.device_groups {
        let pd = PackDeviceGroup {
            name_hash: fnv1a_32(dg.name.as_bytes()),
            initial_value: dg.initial_value,
        };
        push_struct(&mut buf, &pd);
    }
    pad4(&mut buf);

    let obj_types_off = buf.len() as u32;
    buf.extend_from_slice(&ext.obj_name_types);
    pad4(&mut buf);

    // Tier 1: Command lists (`scnr.command_lists`: 124 lists in a10)
    let mut all_cmd_atoms: Vec<PackCmdAtom> = Vec::new();
    let mut all_cmd_points: Vec<PackCmdPoint> = Vec::new();
    let cmd_lists_off = buf.len() as u32;
    for cl in &ext.cmd_lists {
        let cmd_start = all_cmd_atoms.len().min(u16::MAX as usize) as u16;
        for a in &cl.atoms {
            all_cmd_atoms.push(PackCmdAtom {
                atom_type: a.atom_type,
                modifier: a.modifier,
                param1: a.param1,
                p1: a.p1,
                p2: a.p2,
                cmd_index: a.cmd_index,
                obj_name_index: a.obj_name_index,
            });
        }
        let pt_start = all_cmd_points.len().min(u16::MAX as usize) as u16;
        for pt in &cl.points {
            all_cmd_points.push(PackCmdPoint { pos: *pt });
        }
        let pcl = PackCmdList {
            cmd_start,
            cmd_count: cl.atoms.len().min(u16::MAX as usize) as u16,
            pt_start,
            pt_count: cl.points.len().min(u16::MAX as usize) as u16,
            flags: cl.flags,
        };
        push_struct(&mut buf, &pcl);
    }
    pad4(&mut buf);

    let cmd_atoms_off = buf.len() as u32;
    for a in &all_cmd_atoms {
        push_struct(&mut buf, a);
    }
    pad4(&mut buf);

    let cmd_points_off = buf.len() as u32;
    for pt in &all_cmd_points {
        push_struct(&mut buf, pt);
    }
    pad4(&mut buf);

    // Tier 1: AI Conversations (`scnr.ai_conversations`: 20 convs / 23 lines in a10)
    let mut all_conv_lines: Vec<PackAiConvLine> = Vec::new();
    let ai_convs_off = buf.len() as u32;
    for cv in &ext.ai_convs {
        let line_start = all_conv_lines.len().min(u16::MAX as usize) as u16;
        for ln in &cv.lines {
            let sh = if ln.sound_path.is_empty() {
                0
            } else {
                pack_format::prop_pack::fnv1a_lower(ln.sound_path.as_bytes())
            };
            all_conv_lines.push(PackAiConvLine {
                sound_hash: sh,
                delay_ticks: ln.delay_ticks,
                flags: ln.flags,
            });
        }
        let pcv = PackAiConv {
            line_start,
            line_count: cv.lines.len().min(u16::MAX as usize) as u16,
            flags: cv.flags,
        };
        push_struct(&mut buf, &pcv);
    }
    pad4(&mut buf);

    let ai_conv_lines_off = buf.len() as u32;
    for ln in &all_conv_lines {
        push_struct(&mut buf, ln);
    }
    pad4(&mut buf);

    // Tier 1: Real Bungie `antr` cutscene skeletal animations referenced by `(custom_animation unit antr anim interp)`
    let mut cut_clips: Vec<PackCutAnimClip> = Vec::new();
    let mut cut_frames: Vec<PackCutAnimFrame> = Vec::new();
    let mut seen_cut: HashMap<u32, usize> = HashMap::new();
    for pn in &packed_nodes {
        if (pn.flags & HS_FLAG_VALID) == 0 || (pn.flags & HS_FLAG_PRIMITIVE) != 0 {
            continue;
        }
        if pn.opcode != hs_op::CUSTOM_ANIMATION {
            continue;
        }
        let head = (pn.data & 0xFFFF) as usize;
        let Some(hn) = packed_nodes.get(head) else { continue };
        let a0 = hn.next_node as usize;
        let Some(n0) = packed_nodes.get(a0) else { continue };
        let a1 = n0.next_node as usize;
        let Some(n1) = packed_nodes.get(a1) else { continue };
        let a2 = n1.next_node as usize;
        let Some(n2) = packed_nodes.get(a2) else { continue };
        let antr_path = cstr_at(&ext.string_data, n1.str_off);
        let anim_name = cstr_at(&ext.string_data, n2.str_off);
        if antr_path.is_empty() || anim_name.is_empty() {
            continue;
        }
        let kh = cut_anim_key_hash(
            pack_format::prop_pack::fnv1a_lower(antr_path.as_bytes()),
            pack_format::prop_pack::fnv1a_lower(anim_name.as_bytes()),
        );
        if seen_cut.contains_key(&kh) {
            continue;
        }
        if let Some(ca) = extract_cutscene_antr_clip(map, antr_path, anim_name) {
            let fstart = cut_frames.len() as u32;
            for (fi, limb_q) in ca.limb_quats.iter().enumerate() {
                cut_frames.push(PackCutAnimFrame {
                    limb_quat: *limb_q,
                    limb_dpos: ca.limb_dpos[fi],
                    root_pos: ca.root_pos[fi],
                    root_yaw: ca.root_yaw[fi],
                    _pad: 0,
                });
            }
            seen_cut.insert(kh, cut_clips.len());
            cut_clips.push(PackCutAnimClip {
                key_hash: kh,
                frame_start: fstart,
                frame_count: ca.limb_quats.len().min(u16::MAX as usize) as u16,
                orig_ticks: ca.orig_ticks,
                flags: 0,
            });
        }
    }

    let cut_anims_off = buf.len() as u32;
    for cc in &cut_clips {
        push_struct(&mut buf, cc);
    }
    pad4(&mut buf);

    let cut_frames_off = buf.len() as u32;
    for cf in &cut_frames {
        push_struct(&mut buf, cf);
    }
    pad4(&mut buf);

    let mut mouth_clips: Vec<PackMouthClip> = Vec::with_capacity(ext.mouth_clips.len());
    let mut mouth_blob: Vec<u8> = Vec::new();
    for mc in &ext.mouth_clips {
        let byte_off = mouth_blob.len() as u32;
        mouth_blob.extend_from_slice(&mc.mouth_bytes);
        mouth_clips.push(PackMouthClip {
            sound_hash: pack_format::prop_pack::fnv1a_lower(mc.sound_path.as_bytes()),
            byte_off,
            byte_len: mc.mouth_bytes.len().min(u16::MAX as usize) as u16,
            _pad: 0,
        });
    }
    let mouth_clips_off = buf.len() as u32;
    for mc in &mouth_clips {
        push_struct(&mut buf, mc);
    }
    pad4(&mut buf);
    let mouth_bytes_off = buf.len() as u32;
    buf.extend_from_slice(&mouth_blob);
    pad4(&mut buf);

    let hdr = ScriptPackHeader {
        magic: SCRIPT_PACK_MAGIC,
        version: SCRIPT_PACK_VERSION,
        node_count: packed_nodes.len() as u32,
        nodes_off,
        script_count: ext.scripts.len() as u32,
        scripts_off,
        global_count: ext.globals.len() as u32,
        globals_off,
        volume_count: ext.trigger_volumes.len() as u32,
        volumes_off,
        cam_point_count: ext.cam_points.len() as u32,
        cam_points_off,
        flag_count: ext.flags.len() as u32,
        flags_off,
        title_count: ext.titles.len() as u32,
        titles_off,
        hmt_count: ext.hud_messages.len() as u32,
        hmt_off,
        string_bytes: ext.string_data.len() as u32,
        strings_off,
        rec_anim_count: ext.recorded_anims.len() as u32,
        rec_anims_off,
        rec_key_count: all_rec_keys.len() as u32,
        rec_keys_off,
        dev_group_count: ext.device_groups.len() as u32,
        dev_groups_off,
        obj_type_count: ext.obj_name_types.len() as u32,
        obj_types_off,
        cmd_list_count: ext.cmd_lists.len() as u32,
        cmd_lists_off,
        cmd_atom_count: all_cmd_atoms.len() as u32,
        cmd_atoms_off,
        cmd_point_count: all_cmd_points.len() as u32,
        cmd_points_off,
        ai_conv_count: ext.ai_convs.len() as u32,
        ai_convs_off,
        ai_conv_line_count: all_conv_lines.len() as u32,
        ai_conv_lines_off,
        cut_anim_count: cut_clips.len() as u32,
        cut_anims_off,
        cut_frame_count: cut_frames.len() as u32,
        cut_frames_off,
        mouth_clip_count: mouth_clips.len() as u32,
        mouth_clips_off,
        mouth_bytes_len: mouth_blob.len() as u32,
        mouth_bytes_off,
    };
    let hb = unsafe { core::slice::from_raw_parts(&hdr as *const _ as *const u8, hdr_size) };
    buf[..hdr_size].copy_from_slice(hb);

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all: {}", e))?;
    }
    fs::write(out_path, &buf).map_err(|e| format!("write {:?}: {}", out_path, e))?;

    println!(
        "Cooked scripts.hpak -> {:?} ({:.1} KB): {} nodes, {} scripts, {} globals, {} volumes, {} cams, {} flags, {} titles, {} hmt ({} known / {} other calls)",
        out_path,
        buf.len() as f64 / 1024.0,
        packed_nodes.len(),
        ext.scripts.len(),
        ext.globals.len(),
        ext.trigger_volumes.len(),
        ext.cam_points.len(),
        ext.flags.len(),
        ext.titles.len(),
        ext.hud_messages.len(),
        known_calls,
        unknown_calls,
    );
    println!(
        "  Tier 1 extras: {} rec_anims ({} keys), {} cmd_lists ({} atoms, {} pts), {} ai_convs ({} lines), {} cutscene antr clips ({} frames)",
        ext.recorded_anims.len(),
        all_rec_keys.len(),
        ext.cmd_lists.len(),
        all_cmd_atoms.len(),
        all_cmd_points.len(),
        ext.ai_convs.len(),
        all_conv_lines.len(),
        cut_clips.len(),
        cut_frames.len(),
    );
    Ok(buf.len())
}
