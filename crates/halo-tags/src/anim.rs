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

#[inline]
fn q_mul_std(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

#[inline]
fn compose_overlay_rot(base_raw: [i16; 4], delta_raw: [i16; 4]) -> [i16; 4] {
    // Halo `antr` stores conjugate local quaternions (-x, -y, -z, w).
    let qb = [
        -(base_raw[0] as f32) / 32767.0,
        -(base_raw[1] as f32) / 32767.0,
        -(base_raw[2] as f32) / 32767.0,
        (base_raw[3] as f32) / 32767.0,
    ];
    let qd = [
        -(delta_raw[0] as f32) / 32767.0,
        -(delta_raw[1] as f32) / 32767.0,
        -(delta_raw[2] as f32) / 32767.0,
        (delta_raw[3] as f32) / 32767.0,
    ];
    let q = q_mul_std(qb, qd);
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt().max(1e-6);
    // Re-conjugate back into Bungie `antr` storage convention
    [
        ((-q[0] / len) * 32767.0).round().clamp(-32767.0, 32767.0) as i16,
        ((-q[1] / len) * 32767.0).round().clamp(-32767.0, 32767.0) as i16,
        ((-q[2] / len) * 32767.0).round().clamp(-32767.0, 32767.0) as i16,
        ((q[3] / len) * 32767.0).round().clamp(-32767.0, 32767.0) as i16,
    ]
}

fn decode_antr_clip(
    map: &HaloMap,
    anim_off: usize,
    clip_kind: u8,
    looping: bool,
    expected_nodes: usize,
    max_keyframes: usize,
    overlay_base: Option<&[ExtractedBonePose]>,
) -> Option<ExtractedAnimClip> {
    if anim_off + 180 > map.data.len() {
        return None;
    }
    let raw_name = &map.data[anim_off..anim_off + 32];
    let nend = raw_name.iter().position(|&b| b == 0).unwrap_or(32);
    let name = String::from_utf8_lossy(&raw_name[..nend]).into_owned();

    let anim_type = r_u16(&map.data, anim_off + 0x20)?;
    let is_overlay = anim_type == 1;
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

    // Parse default_data once into per-node defaults (guarded by def_sz > 0 so we never read file offset 0!)
    let mut def_rot = vec![[0i16, 0, 0, 32767]; ncnt];
    let mut def_pos = vec![[0.0f32; 3]; ncnt];
    if let Some(base) = overlay_base {
        for n in 0..ncnt.min(base.len()) {
            def_rot[n] = base[n].rot;
            def_pos[n] = base[n].pos;
        }
    }
    if def_sz > 0 && def_off > 0 {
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
                if is_overlay {
                    if let Some(base) = overlay_base.and_then(|b| b.get(n)) {
                        compose_overlay_rot(base.rot, q)
                    } else {
                        q
                    }
                } else {
                    q
                }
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
                if is_overlay {
                    if let Some(base) = overlay_base.and_then(|b| b.get(n)) {
                        [base.pos[0] + p[0], base.pos[1] + p[1], base.pos[2] + p[2]]
                    } else {
                        p
                    }
                } else {
                    p
                }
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
            if let Some(clip) = decode_antr_clip(map, abase + ai * 180, kind, looping, expected_nodes, max_kf, None) {
                out.push(clip);
            }
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct AntrNode {
    pub name: String,
    pub parent: i16,
}

#[derive(Clone, Debug)]
pub struct ExtractedFpClip {
    pub clip_kind: u8,
    pub name: String,
    pub node_count: usize,
    pub frame_count: usize,
    pub orig_frames: u16,
    pub fps: u8,
    pub looping: bool,
    pub poses: Vec<ExtractedBonePose>,
}

/// Extract the unified skeleton node table (`+0x68`, 64 bytes/entry) from an `antr` tag.
pub fn extract_antr_nodes(map: &HaloMap, antr_path: &str) -> Vec<AntrNode> {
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
    let Some(nc) = r_u32(&map.data, aoff + 0x68) else { return Vec::new() };
    let Some(nva) = r_u32(&map.data, aoff + 0x6C) else { return Vec::new() };
    if nc == 0 || nva < map.magic_delta {
        return Vec::new();
    }
    let nbase = (nva - map.magic_delta) as usize;
    let mut out = Vec::with_capacity(nc as usize);
    for ni in 0..(nc as usize) {
        let no = nbase + ni * 64;
        if no + 38 > map.data.len() {
            break;
        }
        let raw = &map.data[no..no + 32];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(32);
        let name = String::from_utf8_lossy(&raw[..end]).into_owned();
        let par_raw = r_i16(&map.data, no + 36).unwrap_or(-1);
        let parent = if ni == 0 { -1 } else { par_raw };
        out.push(AntrNode { name, parent });
    }
    out
}

/// Extract real Bungie first-person weapon clips (`Idle`, `Moving`, `Firing`, `ReloadFull`,
/// `ReloadEmpty`, `Ready`, `PutAway`, `Melee`, `ThrowGrenade`, `Posing`) preserving exact retail
/// 30 Hz `orig_frames` durations (87f AR reload, 35f Pistol ready flip, etc.).
pub fn extract_fp_weapon_anims(
    map: &HaloMap,
    antr_path: &str,
    expected_nodes: usize,
) -> Vec<ExtractedFpClip> {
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

    let mut names: Vec<(usize, String, u16)> = Vec::with_capacity(anim_cnt as usize);
    for ai in 0..(anim_cnt as usize) {
        let ao = abase + ai * 180;
        if ao + 180 > map.data.len() {
            break;
        }
        let raw = &map.data[ao..ao + 32];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(32);
        let fc = r_u16(&map.data, ao + 0x22).unwrap_or(0);
        names.push((ai, String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase(), fc));
    }

    // (FpClipKind u8, looping, max_keyframes, exact/substring match priority list)
    let queries: [(u8, bool, usize, &[&str]); 10] = [
        (0, true,  20, &["first-person idle"]),
        (1, true,  14, &["first-person moving"]),
        (2, false, 16, &["first-person firing", "first-person fire-1"]),
        (3, false, 44, &["first-person reload-full", "first-person overheating"]),
        (4, false, 36, &["first-person reload-empty", "first-person reload-full", "first-person overheating"]),
        (5, false, 35, &["first-person ready"]),
        (6, false, 12, &["first-person put-away"]),
        (7, false, 24, &["first-person melee"]),
        (8, false, 20, &["first-person throw-grenade"]),
        (9, false, 24, &["first-person posing"]),
    ];

    let mut out: Vec<ExtractedFpClip> = Vec::new();
    let mut idle_frame0: Option<Vec<ExtractedBonePose>> = None;
    for (kind, looping, max_kf, pats) in queries {
        let mut found = None;
        'pat: for pat in pats {
            // Exact match first, then substring
            for (ai, nm, fc) in &names {
                if nm == pat {
                    found = Some((*ai, *fc));
                    break 'pat;
                }
            }
            for (ai, nm, fc) in &names {
                if nm.contains(pat) {
                    found = Some((*ai, *fc));
                    break 'pat;
                }
            }
        }
        if let Some((ai, orig_fc)) = found {
            let base_slice = idle_frame0.as_deref();
            if let Some(clip) = decode_antr_clip(map, abase + ai * 180, kind, looping, expected_nodes, max_kf, base_slice) {
                if kind == 0 && clip.poses.len() >= clip.node_count {
                    idle_frame0 = Some(clip.poses[..clip.node_count].to_vec());
                }
                out.push(ExtractedFpClip {
                    clip_kind: clip.clip_kind,
                    name: clip.name,
                    node_count: clip.node_count,
                    frame_count: clip.frame_count,
                    orig_frames: orig_fc,
                    fps: clip.fps,
                    looping: clip.looping,
                    poses: clip.poses,
                });
            }
        }
    }
    out
}

/// Compact 7-limb Bungie skeletal animation extracted from a retail cutscene `antr` tag.
#[derive(Clone, Debug)]
pub struct ExtractedCutAnim {
    pub orig_ticks: u16,
    /// One 10 Hz keyframe per step: `7 x [rx, ry, rz]` quantized `i8` (`[-127..127] -> [-PI..PI]`).
    pub frames: Vec<[[i8; 3]; 7]>,
    /// Root pelvis delta `[dx, dy, dz]` quantized `i8` (`wu = v * 0.01`).
    pub root_deltas: Vec<[i8; 3]>,
}

fn quat_i16_to_f32(q: [i16; 4]) -> [f32; 4] {
    let s = 1.0 / 32767.0;
    let mut r = [q[0] as f32 * s, q[1] as f32 * s, q[2] as f32 * s, q[3] as f32 * s];
    let len = (r[0] * r[0] + r[1] * r[1] + r[2] * r[2] + r[3] * r[3]).sqrt();
    if len > 1e-5 {
        let inv = 1.0 / len;
        r[0] *= inv; r[1] *= inv; r[2] *= inv; r[3] *= inv;
    } else {
        r = [0.0, 0.0, 0.0, 1.0];
    }
    r
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn quat_to_euler_xyz(q: [f32; 4]) -> [f32; 3] {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let sinr_cosp = 2.0 * (w * x + y * z);
    let cosr_cosp = 1.0 - 2.0 * (x * x + y * y);
    let rx = sinr_cosp.atan2(cosr_cosp);

    let sinp = (2.0 * (w * y - z * x)).clamp(-1.0, 1.0);
    let ry = sinp.asin();

    let siny_cosp = 2.0 * (w * z + x * y);
    let cosy_cosp = 1.0 - 2.0 * (y * y + z * z);
    let rz = siny_cosp.atan2(cosy_cosp);
    [rx, ry, rz]
}

/// Extract a named Bungie `antr` animation clip into 10 Hz 7-limb skeletal Euler keyframes
/// matching `PROP_MODEL_BIPED` groups (`0=pelvis, 1=torso, 2=head, 3=L-arm, 4=R-arm, 5=L-leg, 6=R-leg`).

fn decompress_quat_6byte(buf: &[u8], off: usize) -> [f32; 4] {
    if off + 6 > buf.len() {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let w0 = u16::from_le_bytes([buf[off], buf[off + 1]]);
    let w1 = u16::from_le_bytes([buf[off + 2], buf[off + 3]]);
    let w2 = u16::from_le_bytes([buf[off + 4], buf[off + 5]]);
    let i = ((w0 >> 12) | (w0 & 0xFFF0)) as i16;
    let j = (((w1 >> 4) & 0x0FF0) | (w0 & 0x000F) | (w0 << 12)) as i16;
    let k = (((((w2 >> 4) & 0x0F00) | (w1 & 0x00F0)) >> 4) | (w1 << 8)) as i16;
    let w = (((w2 >> 8) & 0x000F) | (w2 << 4)) as i16;
    quat_i16_to_f32([i, j, k, w])
}

fn slerp_nlerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let sb = if dot < 0.0 { [-b[0], -b[1], -b[2], -b[3]] } else { b };
    let r = [
        a[0] + (sb[0] - a[0]) * t,
        a[1] + (sb[1] - a[1]) * t,
        a[2] + (sb[2] - a[2]) * t,
        a[3] + (sb[3] - a[3]) * t,
    ];
    let len = (r[0] * r[0] + r[1] * r[1] + r[2] * r[2] + r[3] * r[3]).sqrt();
    if len > 1e-5 { [r[0] / len, r[1] / len, r[2] / len, r[3] / len] } else { [0.0, 0.0, 0.0, 1.0] }
}

/// Decode a compressed (`flags & 1`) Halo CE `antr` animation (`OpenCE/source/models/model_animations.c`).
fn decode_compressed_antr_clip(
    map: &HaloMap,
    anim_off: usize,
    ncnt: usize,
    max_kf: usize,
) -> Option<ExtractedAnimClip> {
    let fcnt = r_u16(&map.data, anim_off + 0x22)? as usize;
    let flags = r_u16(&map.data, anim_off + 0x3A).unwrap_or(0);
    if fcnt == 0 || (flags & 1) == 0 {
        return None;
    }
    let tfl = [r_u32(&map.data, anim_off + 0x5C)?, r_u32(&map.data, anim_off + 0x60)?];
    let rfl = [r_u32(&map.data, anim_off + 0x6C)?, r_u32(&map.data, anim_off + 0x70)?];
    let comp_off = r_u32(&map.data, anim_off + 0x88)? as usize;
    let frm_sz = r_u32(&map.data, anim_off + 0xA0)? as usize;
    let frm_va = r_u32(&map.data, anim_off + 0xAC)?;
    if frm_va < map.magic_delta || comp_off + 44 > frm_sz {
        return None;
    }
    let base = (frm_va - map.magic_delta) as usize + comp_off;
    let cbuf = map.data.get(base..base + (frm_sz - comp_off))?;

    let rot_idx_off = r_u32(cbuf, 0)? as usize;
    let def_rot_off = r_u32(cbuf, 4)? as usize;
    let rot_kf_off = r_u32(cbuf, 8)? as usize;
    let tr_hdr_off = r_u32(cbuf, 12)? as usize;
    let tr_idx_off = r_u32(cbuf, 16)? as usize;
    let def_tr_off = r_u32(cbuf, 20)? as usize;
    let tr_kf_off = r_u32(cbuf, 24)? as usize;

    // Precompute adjusted_node_index for animated rotation & translation nodes
    let mut rot_adj = vec![usize::MAX; ncnt];
    let mut tr_adj = vec![usize::MAX; ncnt];
    let mut rc = 0usize;
    let mut tc = 0usize;
    for n in 0..ncnt {
        if bit_set(rfl, n) { rot_adj[n] = rc; rc += 1; }
        if bit_set(tfl, n) { tr_adj[n] = tc; tc += 1; }
    }

    let sample_cnt = fcnt.min(max_kf.max(2));
    let mut poses = Vec::with_capacity(sample_cnt * ncnt);

    for si in 0..sample_cnt {
        let fi = if sample_cnt == 1 {
            0usize
        } else {
            (si * (fcnt - 1)) / (sample_cnt - 1)
        };
        for n in 0..ncnt {
            // 1. Rotation
            let q = if rot_adj[n] == usize::MAX {
                decompress_quat_6byte(cbuf, def_rot_off + n * 6)
            } else {
                let nh = r_u32(cbuf, 44 + rot_adj[n] * 4).unwrap_or(0);
                let first = (nh >> 12) as usize;
                let kcnt = (nh & 0xFFF) as usize;
                if kcnt == 0 {
                    decompress_quat_6byte(cbuf, def_rot_off + n * 6)
                } else {
                    let k0_f = r_u16(cbuf, rot_idx_off + first * 2).unwrap_or(0) as usize;
                    let klast_f = r_u16(cbuf, rot_idx_off + (first + kcnt - 1) * 2).unwrap_or(0) as usize;
                    if fi <= k0_f {
                        if k0_f == 0 {
                            decompress_quat_6byte(cbuf, rot_kf_off + first * 6)
                        } else {
                            let qa = decompress_quat_6byte(cbuf, def_rot_off + n * 6);
                            let qb = decompress_quat_6byte(cbuf, rot_kf_off + first * 6);
                            slerp_nlerp(qa, qb, fi as f32 / k0_f as f32)
                        }
                    } else if fi >= klast_f {
                        decompress_quat_6byte(cbuf, rot_kf_off + (first + kcnt - 1) * 6)
                    } else {
                        let mut ki = 0usize;
                        while ki + 1 < kcnt {
                            let nf = r_u16(cbuf, rot_idx_off + (first + ki + 1) * 2).unwrap_or(0) as usize;
                            if fi < nf { break; }
                            ki += 1;
                        }
                        let f_a = r_u16(cbuf, rot_idx_off + (first + ki) * 2).unwrap_or(0) as usize;
                        let f_b = r_u16(cbuf, rot_idx_off + (first + (ki + 1).min(kcnt - 1)) * 2).unwrap_or(f_a as u16) as usize;
                        let qa = decompress_quat_6byte(cbuf, rot_kf_off + (first + ki) * 6);
                        let qb = decompress_quat_6byte(cbuf, rot_kf_off + (first + (ki + 1).min(kcnt - 1)) * 6);
                        let frac = if f_b > f_a { ((fi - f_a) as f32 / (f_b - f_a) as f32).clamp(0.0, 1.0) } else { 0.0 };
                        slerp_nlerp(qa, qb, frac)
                    }
                }
            };
            // 2. Translation
            let read_v3 = |off: usize| -> [f32; 3] {
                if off + 12 <= cbuf.len() {
                    [
                        r_f32(cbuf, off).unwrap_or(0.0),
                        r_f32(cbuf, off + 4).unwrap_or(0.0),
                        r_f32(cbuf, off + 8).unwrap_or(0.0),
                    ]
                } else {
                    [0.0; 3]
                }
            };
            let pos = if tr_adj[n] == usize::MAX {
                read_v3(def_tr_off + n * 12)
            } else {
                let nh = r_u32(cbuf, tr_hdr_off + tr_adj[n] * 4).unwrap_or(0);
                let first = (nh >> 12) as usize;
                let kcnt = (nh & 0xFFF) as usize;
                if kcnt == 0 {
                    read_v3(def_tr_off + n * 12)
                } else {
                    let k0_f = r_u16(cbuf, tr_idx_off + first * 2).unwrap_or(0) as usize;
                    let klast_f = r_u16(cbuf, tr_idx_off + (first + kcnt - 1) * 2).unwrap_or(0) as usize;
                    if fi <= k0_f {
                        read_v3(tr_kf_off + first * 12)
                    } else if fi >= klast_f {
                        read_v3(tr_kf_off + (first + kcnt - 1) * 12)
                    } else {
                        let mut ki = 0usize;
                        while ki + 1 < kcnt {
                            let nf = r_u16(cbuf, tr_idx_off + (first + ki + 1) * 2).unwrap_or(0) as usize;
                            if fi < nf { break; }
                            ki += 1;
                        }
                        let f_a = r_u16(cbuf, tr_idx_off + (first + ki) * 2).unwrap_or(0) as usize;
                        let f_b = r_u16(cbuf, tr_idx_off + (first + (ki + 1).min(kcnt - 1)) * 2).unwrap_or(f_a as u16) as usize;
                        let pa = read_v3(tr_kf_off + (first + ki) * 12);
                        let pb = read_v3(tr_kf_off + (first + (ki + 1).min(kcnt - 1)) * 12);
                        let frac = if f_b > f_a { ((fi - f_a) as f32 / (f_b - f_a) as f32).clamp(0.0, 1.0) } else { 0.0 };
                        [
                            pa[0] + (pb[0] - pa[0]) * frac,
                            pa[1] + (pb[1] - pa[1]) * frac,
                            pa[2] + (pb[2] - pa[2]) * frac,
                        ]
                    }
                }
            };
            poses.push(ExtractedBonePose {
                rot: [
                    (q[0] * 32767.0).round().clamp(-32767.0, 32767.0) as i16,
                    (q[1] * 32767.0).round().clamp(-32767.0, 32767.0) as i16,
                    (q[2] * 32767.0).round().clamp(-32767.0, 32767.0) as i16,
                    (q[3] * 32767.0).round().clamp(-32767.0, 32767.0) as i16,
                ],
                pos,
            });
        }
    }

    Some(ExtractedAnimClip {
        clip_kind: 0,
        name: String::new(),
        fps: 10,
        looping: false,
        frame_count: sample_cnt,
        node_count: ncnt,
        poses,
    })
}

pub fn extract_cutscene_antr_clip(
    map: &HaloMap,
    antr_path: &str,
    anim_name: &str,
) -> Option<ExtractedCutAnim> {
    let tag = map
        .tags
        .iter()
        .find(|t| t.class == *b"rtna" && t.path.eq_ignore_ascii_case(antr_path))?;
    if tag.data_va < map.magic_delta {
        return None;
    }
    let aoff = (tag.data_va - map.magic_delta) as usize;
    let anim_cnt = r_u32(&map.data, aoff + 0x74)? as usize;
    let anim_va = r_u32(&map.data, aoff + 0x78)?;
    if anim_cnt == 0 || anim_va < map.magic_delta {
        return None;
    }
    let abase = (anim_va - map.magic_delta) as usize;
    let want = anim_name.to_ascii_lowercase();

    let mut found_off = None;
    for ai in 0..anim_cnt {
        let ao = abase + ai * 180;
        if ao + 180 > map.data.len() { break; }
        let raw = &map.data[ao..ao + 32];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(32);
        let nm = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
        if nm == want {
            found_off = Some(ao);
            break;
        }
    }
    let ao = found_off?;
    let orig_ticks = r_u16(&map.data, ao + 0x22).unwrap_or(30).max(1);
    let ncnt = r_u16(&map.data, ao + 0x2C).unwrap_or(0) as usize;
    if ncnt == 0 {
        return None;
    }
    let max_kf = ((orig_ticks as usize + 2) / 3).clamp(2, 160);
    let clip = decode_antr_clip(map, ao, 0, false, ncnt, max_kf, None).or_else(|| decode_compressed_antr_clip(map, ao, ncnt, max_kf))?;
    if clip.frame_count == 0 {
        return None;
    }

    // Map Bungie skeleton node names to the 7 biped limb groups!
    let nodes = extract_antr_nodes(map, antr_path);
    let mut limb_node: [Option<usize>; 7] = [None; 7];
    for (ni, nd) in nodes.iter().enumerate() {
        if ni >= ncnt { break; }
        let nl = nd.name.to_ascii_lowercase();
        if limb_node[0].is_none() && nl.contains("pelvis") { limb_node[0] = Some(ni); }
        else if limb_node[1].is_none() && (nl.contains("spine1") || nl.contains("chest")) { limb_node[1] = Some(ni); }
        else if limb_node[2].is_none() && nl.contains("head") { limb_node[2] = Some(ni); }
        else if limb_node[3].is_none() && nl.contains("l upperarm") { limb_node[3] = Some(ni); }
        else if limb_node[4].is_none() && nl.contains("r upperarm") { limb_node[4] = Some(ni); }
        else if limb_node[5].is_none() && nl.contains("l thigh") { limb_node[5] = Some(ni); }
        else if limb_node[6].is_none() && nl.contains("r thigh") { limb_node[6] = Some(ni); }
    }
    // Fallback to spine if spine1 absent
    if limb_node[1].is_none() {
        for (ni, nd) in nodes.iter().enumerate() {
            if ni < ncnt && nd.name.to_ascii_lowercase().contains("spine") {
                limb_node[1] = Some(ni);
                break;
            }
        }
    }

    // Compute frame-0 reference quaternions & root pelvis position so limb rotations are clean deltas
    let mut q0_inv = [[0.0f32, 0.0, 0.0, 1.0]; 7];
    for l in 0..7 {
        if let Some(ni) = limb_node[l] {
            let q = quat_i16_to_f32(clip.poses[ni].rot);
            q0_inv[l] = [-q[0], -q[1], -q[2], q[3]];
        }
    }
    let root0 = limb_node[0].map(|ni| clip.poses[ni].pos).unwrap_or([0.0; 3]);

    let mut frames = Vec::with_capacity(clip.frame_count);
    let mut root_deltas = Vec::with_capacity(clip.frame_count);
    let inv_pi = 127.0 / core::f32::consts::PI;

    for fi in 0..clip.frame_count {
        let fbase = fi * ncnt;
        let mut limb_e = [[0i8; 3]; 7];
        for l in 0..7 {
            if let Some(ni) = limb_node[l] {
                let q = quat_i16_to_f32(clip.poses[fbase + ni].rot);
                let dq = quat_mul(q, q0_inv[l]);
                let e = quat_to_euler_xyz(dq);
                // Clamp delta angles conservatively so limbs animate naturally around bind pivots
                limb_e[l] = [
                    (e[0].clamp(-1.8, 1.8) * inv_pi).round().clamp(-127.0, 127.0) as i8,
                    (e[1].clamp(-1.8, 1.8) * inv_pi).round().clamp(-127.0, 127.0) as i8,
                    (e[2].clamp(-1.8, 1.8) * inv_pi).round().clamp(-127.0, 127.0) as i8,
                ];
            }
        }
        let rp = limb_node[0].map(|ni| clip.poses[fbase + ni].pos).unwrap_or(root0);
        let rd = [
            ((rp[0] - root0[0]) * 100.0).round().clamp(-127.0, 127.0) as i8,
            ((rp[1] - root0[1]) * 100.0).round().clamp(-127.0, 127.0) as i8,
            ((rp[2] - root0[2]) * 100.0).round().clamp(-127.0, 127.0) as i8,
        ];
        frames.push(limb_e);
        root_deltas.push(rd);
    }

    Some(ExtractedCutAnim {
        orig_ticks,
        frames,
        root_deltas,
    })
}
