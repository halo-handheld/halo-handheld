//! Xbox Halo CE (v5) `antr` skeletal animation extractor.
//!
//! Extracts real Bungie skeletal keyframes (`Idle`, `Walk`, `Fire`, `Die`) from `antr` tags
//! (`characters\elite\elite`, `characters\grunt\grunt`, `characters\marine\marine`).

use crate::HaloMap;

#[derive(Clone, Debug)]
pub struct ExtractedBonePose {
    pub rot: [i16; 4], // xyzw quantized (-32767..32767)
    pub pos: [f32; 3],
}

#[derive(Clone, Debug)]
pub struct ExtractedAnimClip {
    pub clip_kind: u8,
    pub name: String,
    pub node_count: usize,
    pub frame_count: usize,
    pub fps: u8,
    pub looping: bool,
    /// Flat `[frame_count * node_count]` poses.
    pub poses: Vec<ExtractedBonePose>,
}

fn r_u32(buf: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

fn r_u16(buf: &[u8], off: usize) -> Option<u16> {
    let b: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(b))
}

fn r_i16(buf: &[u8], off: usize) -> Option<i16> {
    let b: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(i16::from_le_bytes(b))
}

fn r_f32(buf: &[u8], off: usize) -> Option<f32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(f32::from_le_bytes(b))
}

fn bit_set(flags: [u32; 2], node: usize) -> bool {
    let word = node >> 5;
    if word >= 2 {
        return false;
    }
    ((flags[word] >> (node & 31)) & 1) != 0
}

fn decode_antr_clip(
    map: &HaloMap,
    anim_off: usize,
    clip_kind: u8,
    looping: bool,
    expected_nodes: usize,
    max_keyframes: usize,
) -> Option<ExtractedAnimClip> {
    if anim_off + 180 > map.data.len() {
        return None;
    }
    let raw_name = &map.data[anim_off..anim_off + 32];
    let nend = raw_name.iter().position(|&b| b == 0).unwrap_or(32);
    let name = String::from_utf8_lossy(&raw_name[..nend]).into_owned();

    let fcnt = r_u16(&map.data, anim_off + 0x22)? as usize;
    let fsize = r_u16(&map.data, anim_off + 0x24)? as usize;
    let ncnt = r_u16(&map.data, anim_off + 0x2C)? as usize;
    if fcnt == 0 || ncnt == 0 || ncnt != expected_nodes || fsize == 0 {
        return None;
    }

    let tfl = [
        r_u32(&map.data, anim_off + 0x5C)?,
        r_u32(&map.data, anim_off + 0x60)?,
    ];
    let rfl = [
        r_u32(&map.data, anim_off + 0x6C)?,
        r_u32(&map.data, anim_off + 0x70)?,
    ];
    let sfl = [
        r_u32(&map.data, anim_off + 0x7C)?,
        r_u32(&map.data, anim_off + 0x80)?,
    ];

    let def_sz = r_u32(&map.data, anim_off + 0x8C)? as usize;
    let def_va = r_u32(&map.data, anim_off + 0x98)?;
    let frm_sz = r_u32(&map.data, anim_off + 0xA0)? as usize;
    let frm_va = r_u32(&map.data, anim_off + 0xAC)?;

    if frm_va < map.magic_delta || frm_sz < fcnt * fsize {
        return None;
    }
    let def_off = if def_sz > 0 && def_va >= map.magic_delta {
        (def_va - map.magic_delta) as usize
    } else {
        0
    };
    let frm_off = (frm_va - map.magic_delta) as usize;
    if frm_off + fcnt * fsize > map.data.len() || (def_sz > 0 && def_off + def_sz > map.data.len()) {
        return None;
    }

    // Parse default_data once into per-node defaults
    let mut def_rot = vec![[0i16, 0, 0, 32767]; ncnt];
    let mut def_pos = vec![[0.0f32; 3]; ncnt];
    let mut dcur = def_off;
    for n in 0..ncnt {
        if !bit_set(rfl, n) {
            def_rot[n] = [
                r_i16(&map.data, dcur)?,
                r_i16(&map.data, dcur + 2)?,
                r_i16(&map.data, dcur + 4)?,
                r_i16(&map.data, dcur + 6)?,
            ];
            dcur += 8;
        }
        if !bit_set(tfl, n) {
            def_pos[n] = [
                r_f32(&map.data, dcur)?,
                r_f32(&map.data, dcur + 4)?,
                r_f32(&map.data, dcur + 8)?,
            ];
            dcur += 12;
        }
        if !bit_set(sfl, n) {
            dcur += 4;
        }
    }

    // Subsample evenly to <= max_keyframes (keeping exact frame 0 and last frame for non-looping clips)
    let out_frames = fcnt.min(max_keyframes.max(2));
    let mut poses = Vec::with_capacity(out_frames * ncnt);
    for of in 0..out_frames {
        let src_f = if out_frames == 1 {
            0
        } else if looping {
            (of * fcnt) / out_frames
        } else {
            (of * (fcnt - 1)) / (out_frames - 1)
        };
        let mut fcur = frm_off + src_f * fsize;
        for n in 0..ncnt {
            let rot = if bit_set(rfl, n) {
                let q = [
                    r_i16(&map.data, fcur)?,
                    r_i16(&map.data, fcur + 2)?,
                    r_i16(&map.data, fcur + 4)?,
                    r_i16(&map.data, fcur + 6)?,
                ];
                fcur += 8;
                q
            } else {
                def_rot[n]
            };
            let pos = if bit_set(tfl, n) {
                let p = [
                    r_f32(&map.data, fcur)?,
                    r_f32(&map.data, fcur + 4)?,
                    r_f32(&map.data, fcur + 8)?,
                ];
                fcur += 12;
                p
            } else {
                def_pos[n]
            };
            if bit_set(sfl, n) {
                fcur += 4;
            }
            poses.push(ExtractedBonePose { rot, pos });
        }
    }

    // Preserve real Halo 30 Hz playback speed across subsampled frames
    let fps = ((30 * out_frames) / fcnt.max(1)).clamp(4, 30) as u8;
    Some(ExtractedAnimClip {
        clip_kind,
        name,
        node_count: ncnt,
        frame_count: out_frames,
        fps,
        looping,
        poses,
    })
}

/// Extract Idle (0), Walk (1), Fire (2), and Die (3) skeletal animation clips from an `antr` tag.
pub fn extract_character_anims(
    map: &HaloMap,
    antr_path: &str,
    expected_nodes: usize,
) -> Vec<ExtractedAnimClip> {
    let Some(tag) = map
        .tags
        .iter()
        .find(|t| t.class == *b"rtna" && t.path.eq_ignore_ascii_case(antr_path))
    else {
        return Vec::new();
    };
    if tag.data_va < map.magic_delta {
        return Vec::new();
    }
    let aoff = (tag.data_va - map.magic_delta) as usize;
    let Some(anim_cnt) = r_u32(&map.data, aoff + 0x74) else { return Vec::new() };
    let Some(anim_va) = r_u32(&map.data, aoff + 0x78) else { return Vec::new() };
    if anim_cnt == 0 || anim_va < map.magic_delta {
        return Vec::new();
    }
    let abase = (anim_va - map.magic_delta) as usize;

    // Collect (anim_index, lower_name)
    let mut names: Vec<(usize, String)> = Vec::with_capacity(anim_cnt as usize);
    for ai in 0..(anim_cnt as usize) {
        let ao = abase + ai * 180;
        if ao + 180 > map.data.len() {
            break;
        }
        let raw = &map.data[ao..ao + 32];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(32);
        names.push((ai, String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase()));
    }

    let queries: [(u8, bool, usize, &[&str]); 4] = [
        // (clip_kind, looping, max_keyframes, ordered substring patterns)
        (0, true, 10, &["stand pistol idle", "stand rifle idle", "alert pistol idle", "alert rifle idle"]),
        (1, true, 12, &["stand pistol move-front", "alert rifle move-front", "alert pistol move-front", "flee pistol move-front"]),
        (2, false, 8, &["stand pistol pp fire-1", "stand pistol hp fire-1", "stand rifle ar fire-1", "fire-1"]),
        (3, false, 10, &["stand landing-dead", "stand airborne-dead", "dead"]),
    ];

    let mut out = Vec::new();
    for (kind, looping, max_kf, pats) in queries {
        let mut found_idx = None;
        'pat: for pat in pats {
            for (ai, nm) in &names {
                if nm.contains(pat) {
                    found_idx = Some(*ai);
                    break 'pat;
                }
            }
        }
        if let Some(ai) = found_idx {
            if let Some(clip) = decode_antr_clip(map, abase + ai * 180, kind, looping, expected_nodes, max_kf) {
                out.push(clip);
            }
        }
    }
    out
}
