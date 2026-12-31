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
    if fcnt == 0 || ncnt == 0 || ncnt != expected_nodes {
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

    let need_frm = fsize > 0;
    if need_frm && (frm_va < map.magic_delta || frm_sz < fcnt * fsize) {
        return None;
    }
    if !need_frm && def_sz == 0 {
        return None;
    }
    let def_off = if def_sz > 0 && def_va >= map.magic_delta {
        (def_va - map.magic_delta) as usize
    } else {
        0
    };
    let frm_off = if need_frm { (frm_va - map.magic_delta) as usize } else { 0 };
    if (need_frm && frm_off + fcnt * fsize > map.data.len()) || (def_sz > 0 && def_off + def_sz > map.data.len()) {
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
    // Authentic Halo CE parity (`model_animations.c:overlay_animation_apply`):
    // Overlay animations (`type == 1`) ONLY apply channels present in `frame_data`
    // (`rfl`/`tfl`/`sfl`) on top of `overlay_base` and completely ignore `default_data`.
    // Retail `weapons\assault rifle\fp\fp` (`first-person moving`) has stale reload-pose
    // `default_data` for `frame ophandle` and fingers that must NOT override `first-person idle`.
    if !(is_overlay && overlay_base.is_some()) && def_sz > 0 && def_off > 0 {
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
    extract_character_anims_styled(map, antr_path, expected_nodes, false)
}

pub fn extract_character_anims_styled(
    map: &HaloMap,
    antr_path: &str,
    expected_nodes: usize,
    prefer_unarmed: bool,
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

    // Collect `(anim_index, lower_name)` for full-body BASE animations (`anim_type == 0`)
    // AND upper-body REPLACEMENT animations (`anim_type == 2`, e.g. `stand rifle ar reload-1`,
    // `stand rifle ar melee`, `stand rifle f melee`, `stand pistol b melee`, `stand rifle ready`).
    // Overlay animations (`anim_type == 1`) store delta rotations and are never mixed into base clips!
    let mut names: Vec<(usize, String)> = Vec::with_capacity(anim_cnt as usize);
    let mut overlay_names: Vec<(usize, String)> = Vec::new();
    let mut repl_names: Vec<(usize, String)> = Vec::new();
    for ai in 0..(anim_cnt as usize) {
        let ao = abase + ai * 180;
        if ao + 180 > map.data.len() {
            break;
        }
        let anim_type = r_u16(&map.data, ao + 0x20).unwrap_or(0);
        let raw = &map.data[ao..ao + 32];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(32);
        let lower = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
        match anim_type {
            0 => names.push((ai, lower)),
            1 => overlay_names.push((ai, lower)),
            2 => repl_names.push((ai, lower)),
            _ => {}
        }
    }

    let is_covenant = !prefer_unarmed
        && (antr_path.eq_ignore_ascii_case(r"characters\elite\elite")
            || antr_path.eq_ignore_ascii_case(r"characters\grunt\grunt")
            || antr_path.eq_ignore_ascii_case(r"characters\jackal\jackal"));
    let is_hunter = !prefer_unarmed && antr_path.eq_ignore_ascii_case(r"characters\hunter\hunter");
    let is_marine = !prefer_unarmed && antr_path.eq_ignore_ascii_case(r"characters\marine\marine");
    let is_flood_combat = !prefer_unarmed
        && (antr_path.eq_ignore_ascii_case(r"characters\floodcombat_human\floodcombat_human")
            || antr_path.eq_ignore_ascii_case(r"characters\floodcombat elite\floodcombat elite"));
    let is_flood_carrier =
        !prefer_unarmed && antr_path.eq_ignore_ascii_case(r"characters\floodcarrier\floodcarrier");
    let is_flood_infection = !prefer_unarmed
        && antr_path.eq_ignore_ascii_case(r"characters\flood_infection\flood_infection");

    let queries: &[(u8, bool, usize, &[&str])] = if prefer_unarmed {
        // Relaxed unarmed NPCs (Cryo Bay Crewmen Sam & Tech Officer, Captain): NEVER aim/point a pistol at the player!
        &[
            (0, true, 10, &["stand unarmed idle", "alert unarmed idle", "stand talk", "alert pistol idle", "stand idle", "idle"]),
            (1, true, 12, &["stand unarmed move-front", "alert unarmed move-front", "alert pistol move-front", "alert rifle move-front", "move-front"]),
            (2, false, 8, &["stand talk", "alert pistol idle", "fire-1"]),
            (3, false, 10, &["stand landing-dead", "stand airborne-dead", "dead"]),
            (4, true, 14, &["stand airborne-dead", "airborne-dead", "h-kill front gut", "dead"]),
        ]
    } else if is_covenant {
        // Covenant bipeds (Elites, Grunts, Jackals):
        // Clip 3 prefers standing combat kills (`s-kill front gut` / `h-kill front gut`) rather than fall-impact `landing-dead`!
        // Clip 2 (`ANIM_CLIP_FIRE`) is composed below from retail `fire-1` overlay atop `stand pistol idle`.
        &[
            (0, true, 10, &["stand pistol idle%0", "stand pistol idle", "alert pistol idle", "idle"]),
            (1, true, 12, &["stand pistol move-front%0", "stand pistol move-front", "alert pistol move-front", "move-front"]),
            (3, false, 12, &["s-kill front gut%0", "s-kill front gut", "h-kill front gut%0", "h-kill front gut", "stand landing-dead", "dead"]),
            (4, true, 12, &["stand airborne-dead", "airborne-dead", "h-kill front gut", "dead"]),
            (5, true, 6, &["g-driver unarmed idle", "g-driver idle"]),
            (24, true, 6, &["b-driver unarmed idle"]),
        ]
    } else if is_hunter {
        // Mgalekgolo Hunter (`characters\hunter\hunter`, 30 nodes): unarmed stance + shield bash + fuel rod recoil!
        &[
            (0, true, 10, &["alert unarmed idle%0", "crouch unarmed idle", "idle"]),
            (1, true, 12, &["stand unarmed move-front", "alert unarmed move-front", "crouch unarmed move-front", "move-front"]),
            (3, false, 12, &["s-kill front gut", "h-kill front gut", "dead"]),
            (4, true, 12, &["stand airborne-dead", "airborne-dead", "dead"]),
        ]
    } else if is_marine {
        // UNSC Marines (`characters\marine\marine`, 20 nodes): standing deaths + full directional/crouch/evade/reload/fire!
        &[
            (0, true, 10, &["stand rifle idle", "alert rifle idle%0", "alert rifle idle", "idle"]),
            (1, true, 12, &["stand rifle move-front", "alert rifle move-front%0", "alert rifle move-front", "move-front"]),
            (3, false, 12, &["s-kill front gut", "h-kill front gut", "stand landing-dead", "dead"]),
            (4, true, 12, &["stand airborne-dead", "airborne-dead", "dead"]),
            (5, true, 6, &["g-driver unarmed idle", "g-driver idle"]),
            (6, true, 6, &["w-driver unarmed idle", "w-driver idle"]),
            (7, true, 6, &["w-gunner fixed idle", "w-gunner idle"]),
            (23, true, 6, &["w-passenger rifle idle"]),
        ]
    } else if is_flood_combat {
        // Flood Combat Forms (Human 38 nodes, Elite 40 nodes):
        // Clip 2 (`ANIM_CLIP_FIRE`) is composed below from retail `stand pistol ar fire-1` overlay atop `stand pistol idle`.
        &[
            (0, true, 10, &["stand pistol idle%0", "stand pistol idle", "stand unarmed idle%0", "idle"]),
            (1, true, 12, &["stand pistol move-front%0", "stand pistol move-front", "alert unarmed move-front", "move-front"]),
            (3, false, 12, &["s-kill front gut%0", "s-kill front gut", "h-kill front gut", "stand landing-dead", "dead"]),
            (4, true, 12, &["stand airborne-dead", "airborne-dead", "h-kill front gut", "dead"]),
        ]
    } else if is_flood_carrier {
        // Flood Carrier Form (`characters\floodcarrier\floodcarrier`, 22 nodes): menacing waddle + swell/melee pop!
        &[
            (0, true, 10, &["stand unarmed idle", "alert unarmed idle", "idle"]),
            (1, true, 12, &["stand unarmed move-front%0", "alert unarmed move-front", "move-front"]),
            (3, false, 10, &["h-kill front gut", "s-kill front gut", "stand landing-dead", "dead"]),
            (4, true, 10, &["stand airborne-dead", "airborne-dead", "dead"]),
        ]
    } else if is_flood_infection {
        // Flood Infection Form (`characters\flood_infection\flood_infection`, 13 nodes): frantic scurry, leap, bite & pop!
        &[
            (0, true, 10, &["stand unarmed idle", "idle"]),
            (1, true, 12, &["stand unarmed move-front", "move-front"]),
            (3, false, 7, &["h-kill front gut%0", "h-kill front gut", "stand landing-dead", "dead"]),
            (4, true, 10, &["stand airborne-dead", "airborne-dead", "dead"]),
        ]
    } else {
        // Combat bipeds (Spartans, Hunters)
        // Clip 3 = `stand landing-dead` ground collapse; Clip 4 = `stand airborne-dead` iconic arms-flailing explosion flight!
        // Clips 5..=7 = authentic retail Halo CE vehicle seat animations (`G-driver`, `W-driver`, `W-gunner`)!
        &[
            (0, true, 10, &["stand rifle idle", "alert rifle idle", "stand pistol idle", "alert pistol idle", "stand unarmed idle", "idle"]),
            (1, true, 12, &["stand rifle move-front", "alert rifle move-front", "stand pistol move-front", "alert pistol move-front", "flee pistol move-front", "move-front"]),
            (2, false, 8, &["stand rifle idle", "stand pistol idle", "alert rifle idle", "alert pistol idle", "idle"]),
            (3, false, 10, &["stand landing-dead", "stand airborne-dead", "dead"]),
            (4, true, 14, &["stand airborne-dead", "airborne-dead", "h-kill front gut", "s-kill front gut", "dead"]),
            (5, true, 6, &["g-driver unarmed idle", "g-driver idle"]),
            (6, true, 6, &["w-driver unarmed idle", "w-driver idle"]),
            (7, true, 6, &["w-gunner fixed idle", "w-gunner idle"]),
        ]
    };

    let marine_extra_queries: &[(u8, bool, usize, &[&str])] = &[
        (8, true, 10, &["stand rifle move-back"]),
        (9, true, 10, &["stand rifle move-left"]),
        (10, true, 10, &["stand rifle move-right"]),
        (11, true, 8, &["stand rifle airborne"]),
        (12, true, 8, &["crouch rifle idle"]),
        (13, true, 10, &["crouch rifle move-front"]),
        (14, true, 10, &["crouch rifle move-back"]),
        (15, true, 10, &["crouch rifle move-left"]),
        (16, true, 10, &["crouch rifle move-right"]),
        (22, false, 12, &["stand rifle throw-grenade"]),
        (25, false, 12, &["h-kill front gut", "s-kill front chest"]),
        (26, false, 12, &["h-kill front head", "s-kill right gut"]),
        (27, false, 12, &["h-kill back gut", "s-kill back gut"]),
        (28, false, 8, &["stand rifle land-soft"]),
        (29, true, 7, &["stand rifle turn-left"]),
        (30, true, 7, &["stand rifle turn-right"]),
        (31, false, 10, &["stand rifle land-hard"]),
        (45, true, 10, &["flee rifle move-front"]),
        (46, false, 10, &["stand rifle evade-left"]),
        (47, false, 10, &["stand rifle evade-right"]),
        (48, false, 10, &["stand rifle dive-front"]),
        (50, false, 10, &["h-ping front gut", "h-ping front chest"]),
        (51, false, 10, &["h-ping front chest", "h-ping front r-arm"]),
        (52, false, 12, &["s-kill left gut", "h-kill left gut"]),
    ];
    let marine_repl_queries: &[(u8, bool, usize, &[&str])] = &[
        (35, false, 12, &["stand rifle ar reload-1"]),
        (36, false, 12, &["stand pistol hp reload-1"]),
    ];

    let covenant_extra_queries: &[(u8, bool, usize, &[&str])] = &[
        (8, true, 10, &["stand pistol move-back"]),
        (9, true, 10, &["stand pistol move-left"]),
        (10, true, 10, &["stand pistol move-right"]),
        (11, true, 8, &["stand pistol airborne"]),
        (12, true, 8, &["crouch pistol idle"]),
        (13, true, 10, &["crouch pistol move-front"]),
        (14, true, 10, &["crouch pistol move-back"]),
        (15, true, 10, &["crouch pistol move-left"]),
        (16, true, 10, &["crouch pistol move-right"]),
        (22, false, 12, &["stand pistol throw-grenade"]),
        (25, false, 12, &["h-kill front gut%0", "h-kill front gut", "s-kill front gut%1"]),
        (26, false, 12, &["s-kill right gut", "h-kill front gut%0", "h-kill front gut"]),
        (27, false, 12, &["h-kill back gut", "s-kill back gut"]),
        (28, false, 8, &["stand pistol land-soft"]),
        (29, true, 7, &["stand pistol turn-left"]),
        (30, true, 7, &["stand pistol turn-right"]),
        (31, false, 10, &["stand pistol land-hard"]),
        (38, false, 10, &["stand pistol melee"]),
        (45, true, 10, &["flee pistol move-front"]),
        (46, false, 10, &["stand pistol evade-left"]),
        (47, false, 10, &["stand pistol evade-right"]),
        (48, false, 10, &["stand pistol dive-front"]),
        (49, false, 12, &["stand pistol berserk"]),
        (50, false, 10, &["h-ping front gut", "h-ping front chest"]),
        (51, false, 10, &["h-ping front r-hand", "h-ping front head", "h-ping front chest"]),
        (52, false, 12, &["s-kill left gut%0", "s-kill left gut"]),
    ];
    let covenant_repl_queries: &[(u8, bool, usize, &[&str])] = &[
        (36, false, 12, &["stand pistol pr reload-1", "stand pistol pp reload-1"]),
    ];

    let hunter_extra_queries: &[(u8, bool, usize, &[&str])] = &[
        (8, true, 10, &["crouch unarmed move-back"]),
        (9, true, 10, &["crouch unarmed move-left"]),
        (10, true, 10, &["crouch unarmed move-right"]),
        (11, true, 10, &["stand unarmed airborne"]),
        (12, true, 8, &["crouch unarmed idle"]),
        (13, true, 10, &["crouch unarmed move-front"]),
        (14, true, 10, &["crouch unarmed move-back"]),
        (15, true, 10, &["crouch unarmed move-left"]),
        (16, true, 10, &["crouch unarmed move-right"]),
        (25, false, 12, &["h-kill front gut", "s-kill front gut"]),
        (26, false, 12, &["s-kill right gut", "h-kill front gut"]),
        (27, false, 12, &["h-kill back gut"]),
        (29, true, 7, &["crouch unarmed turn-left"]),
        (30, true, 7, &["crouch unarmed turn-right"]),
        (38, false, 14, &["stand unarmed melee"]),
        (48, false, 12, &["stand unarmed dive-front"]),
        (52, false, 12, &["s-kill left gut"]),
    ];

    let is_cyborg = !prefer_unarmed && antr_path.eq_ignore_ascii_case(r"characters\cyborg\cyborg");
    let cyborg_extra_queries: &[(u8, bool, usize, &[&str])] = &[
        (8, true, 12, &["stand rifle move-back"]),
        (9, true, 12, &["stand rifle move-left"]),
        (10, true, 12, &["stand rifle move-right"]),
        (11, true, 10, &["stand rifle airborne"]),
        (12, true, 8, &["crouch rifle idle"]),
        (13, true, 10, &["crouch rifle move-front"]),
        (14, true, 10, &["crouch rifle move-back"]),
        (15, true, 10, &["crouch rifle move-left"]),
        (16, true, 10, &["crouch rifle move-right"]),
        (17, true, 8, &["crouch rifle airborne"]),
        (18, true, 8, &["stand pistol idle"]),
        (19, true, 12, &["stand pistol move-front"]),
        (20, true, 8, &["stand missile idle"]),
        (21, true, 12, &["stand missile move-front"]),
        (22, false, 12, &["stand rifle throw-grenade"]),
        (23, true, 6, &["w-passenger rifle idle"]),
        (24, true, 6, &["b-driver unarmed idle"]),
        (25, false, 12, &["s-kill front gut", "h-kill front gut"]),
        (26, false, 12, &["h-kill front head", "s-kill front chest"]),
        (27, false, 12, &["h-kill back gut", "s-kill back gut"]),
        (28, false, 8, &["stand rifle land-soft"]),
        (29, true, 7, &["stand rifle turn-left"]),
        (30, true, 7, &["stand rifle turn-right"]),
        (31, false, 10, &["stand rifle land-hard"]),
        (32, true, 8, &["crouch pistol idle"]),
        (33, true, 8, &["crouch missile idle"]),
        (34, true, 5, &["scorpion-driver unarmed idle"]),
        (43, true, 6, &["w-passenger pistol idle"]),
        (44, true, 6, &["w-passenger missile idle"]),
    ];
    let cyborg_repl_queries: &[(u8, bool, usize, &[&str])] = &[
        (35, false, 14, &["stand rifle ar reload-1"]),
        (36, false, 12, &["stand pistol hp reload-1"]),
        (37, false, 14, &["stand missile rl reload-1"]),
        (38, false, 10, &["stand rifle ar melee"]),
        (39, false, 10, &["stand pistol hp melee"]),
        (40, false, 10, &["stand rifle f melee"]),
        (41, false, 10, &["stand pistol b melee"]),
        (42, false, 8, &["stand rifle ready"]),
        (53, false, 12, &["stand missile rl melee"]),
        (54, false, 10, &["stand rifle sg melee"]),
        (55, false, 10, &["stand rifle sr melee"]),
        (56, false, 10, &["stand rifle pr melee"]),
        (57, false, 10, &["stand pistol pp melee"]),
        (58, false, 10, &["stand pistol ne melee"]),
    ];

    let flood_combat_extra_queries: &[(u8, bool, usize, &[&str])] = &[
        (8, true, 10, &["stand pistol move-back"]),
        (11, true, 10, &["stand pistol airborne"]),
        (13, true, 10, &["crouch pistol move-front", "crouch unarmed move-front"]),
        (25, false, 12, &["h-kill front gut"]),
        (26, false, 12, &["s-kill right gut"]),
        (27, false, 12, &["s-kill back gut", "h-kill back gut"]),
        (28, false, 8, &["stand pistol land-soft", "stand unarmed land-soft"]),
        (29, true, 7, &["stand pistol turn-left", "stand unarmed turn-left"]),
        (30, true, 7, &["stand pistol turn-right", "stand unarmed turn-right"]),
        (31, false, 10, &["stand pistol land-hard", "stand unarmed land-hard"]),
        (38, false, 12, &["stand pistol melee%0", "stand pistol melee", "stand unarmed melee"]),
        (45, true, 10, &["flee pistol move-front"]),
        (49, false, 10, &["stand pistol surprise-front"]),
        (50, false, 10, &["h-ping front gut", "h-ping front chest"]),
        (51, false, 10, &["h-ping front chest", "h-ping front r-hand", "h-ping front r-arm"]),
        (52, false, 12, &["s-kill left gut"]),
        (59, false, 6, &["stand pistol leap-start"]),
        (60, true, 10, &["stand pistol leap-airborne"]),
        (61, false, 12, &["stand pistol leap-melee", "stand unarmed leap-melee"]),
        (62, false, 10, &["stand pistol melee-airborne"]),
        (63, false, 10, &["stand unarmed resurrect-front", "stand unarmed resurrect-back"]),
    ];
    let flood_carrier_extra_queries: &[(u8, bool, usize, &[&str])] = &[
        (11, true, 10, &["stand unarmed airborne"]),
        (13, true, 10, &["crouch unarmed move-front"]),
        (25, false, 10, &["s-kill front gut"]),
        (27, false, 10, &["s-kill back gut", "h-kill back gut"]),
        (28, false, 10, &["stand unarmed land-soft"]),
        (29, true, 7, &["stand unarmed turn-left", "alert unarmed turn-left"]),
        (30, true, 7, &["stand unarmed turn-right", "alert unarmed turn-right"]),
        (38, false, 14, &["stand unarmed melee"]),
        (50, false, 10, &["h-ping front gut%0"]),
        (51, false, 10, &["h-ping front gut%1"]),
    ];
    let flood_infection_extra_queries: &[(u8, bool, usize, &[&str])] = &[
        (11, true, 10, &["stand unarmed airborne"]),
        (13, true, 10, &["crouch unarmed move-front"]),
        (25, false, 7, &["h-kill front gut%1"]),
        (27, false, 7, &["h-kill front gut%2"]),
        (31, false, 8, &["stand unarmed land-hard"]),
        (38, false, 12, &["stand unarmed melee"]),
        (49, true, 12, &["stand unarmed melee-continuous", "stand unarmed feeding"]),
        (50, false, 8, &["h-ping front gut"]),
    ];

    let mut out = Vec::new();
    let iter_lists: &[(&[(u8, bool, usize, &[&str])], &[(usize, String)])] = if is_cyborg {
        &[
            (queries, &names),
            (cyborg_extra_queries, &names),
            (cyborg_repl_queries, &repl_names),
        ]
    } else if is_covenant {
        &[
            (queries, &names),
            (covenant_extra_queries, &names),
            (covenant_repl_queries, &repl_names),
        ]
    } else if is_hunter {
        &[
            (queries, &names),
            (hunter_extra_queries, &names),
        ]
    } else if is_marine {
        &[
            (queries, &names),
            (marine_extra_queries, &names),
            (marine_repl_queries, &repl_names),
        ]
    } else if is_flood_combat {
        &[
            (queries, &names),
            (flood_combat_extra_queries, &names),
        ]
    } else if is_flood_carrier {
        &[
            (queries, &names),
            (flood_carrier_extra_queries, &names),
        ]
    } else if is_flood_infection {
        &[
            (queries, &names),
            (flood_infection_extra_queries, &names),
        ]
    } else {
        &[(queries, &names)]
    };
    for &(qlist, src_names) in iter_lists {
        for &(kind, looping, max_kf, pats) in qlist {
            let mut found_idx = None;
            'pat: for pat in pats {
                // Prefer exact clip name match first so e.g. `stand rifle move-back` never hits `crouch ...`
                for (ai, nm) in src_names {
                    if nm == pat {
                        found_idx = Some(*ai);
                        break 'pat;
                    }
                }
                for (ai, nm) in src_names {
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
    }

    // For Covenant, Hunter, Marine & Flood Combat bipeds, compose retail `fire-1` OVERLAY recoil (`anim_type == 1`) atop `idle`
    // so `ANIM_CLIP_FIRE` (clip 2) plays genuine Bungie weapon-firing recoil instead of duplicating Idle!
    if is_covenant || is_hunter || is_marine || is_flood_combat {
        if let Some(idle_clip) = out.iter().find(|c| c.clip_kind == 0 && c.poses.len() >= c.node_count) {
            let idle_f0 = idle_clip.poses[..idle_clip.node_count].to_vec();
            let fire_pats: &[&str] = if is_marine {
                &["stand rifle ar fire-1", "stand rifle ar fire-2", "stand pistol hp fire-1"]
            } else if is_hunter {
                &["crouch unarmed fr fire-1", "fr fire-1"]
            } else if is_flood_combat {
                // Elite Combat uses 10f `stand pistol ar fire-1%0` (40 deg); Human Combat prefers 13f `stand pistol sg fire-1`
                // over the 3f subtle `stand pistol ar fire-1` so upper-body firing recoil reads crisply on 480x272!
                &["stand pistol ar fire-1%0", "stand pistol sg fire-1", "stand pistol ar fire-1"]
            } else {
                &["stand pistol pp fire-1", "stand pistol pr fire-1", "stand pistol ne fire-1"]
            };
            let mut fire_ai = None;
            'fpat: for pat in fire_pats {
                for (ai, nm) in &overlay_names {
                    if nm == pat || nm.contains(pat) {
                        fire_ai = Some(*ai);
                        break 'fpat;
                    }
                }
            }
            if let Some(ai) = fire_ai {
                if let Some(fclip) = decode_antr_clip(map, abase + ai * 180, 2, false, expected_nodes, 10, Some(&idle_f0)) {
                    out.push(fclip);
                }
            }
            // Hunters store hit-flinch (`s-ping front gut` / `s-ping front chest%0`) as type-1 overlays!
            if is_hunter {
                for &(fl_kind, fl_pats) in &[
                    (50u8, &["s-ping front gut", "s-ping front chest%0"][..]),
                    (51u8, &["s-ping front chest%0", "s-ping back gut%0"][..]),
                ] {
                    let mut fl_ai = None;
                    'flp: for pat in fl_pats {
                        for (ai, nm) in &overlay_names {
                            if nm == pat || nm.contains(pat) {
                                fl_ai = Some(*ai);
                                break 'flp;
                            }
                        }
                    }
                    if let Some(ai) = fl_ai {
                        if let Some(flclip) = decode_antr_clip(map, abase + ai * 180, fl_kind, false, expected_nodes, 10, Some(&idle_f0)) {
                            out.push(flclip);
                        }
                    }
                }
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
    let queries: [(u8, bool, usize, &[&str]); 17] = [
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
        (10, false, 16, &["first-person enter"]),
        (11, false, 24, &["first-person exit-full"]),
        (12, false, 42, &["first-person exit-empty"]),
        (13, true,  16, &["first-person overheated"]),
        (14, false, 24, &["first-person o-h-exit"]),
        (15, true,  16, &["first-person overcharged"]),
        (16, false, 20, &["first-person fire-2"]),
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

/// Compact 11-limb Bungie skeletal animation extracted from a retail cutscene `antr` tag
/// with exact model-space global skinning deltas (`anim_global * inv(bind_global)`).
/// Limb order: `[0=pelvis, 1=torso, 2=head, 3=l_upperarm, 4=l_forearm, 5=r_upperarm,
///               6=r_forearm, 7=l_thigh, 8=l_calf, 9=r_thigh, 10=r_calf]`.
#[derive(Clone, Debug)]
pub struct ExtractedCutAnim {
    pub orig_ticks: u16,
    /// Exact model-space delta quaternion `[x, y, z, w]` quantized `i8` per limb.
    pub limb_quats: Vec<[[i8; 4]; 11]>,
    /// Exact model-space joint displacement `[dx, dy, dz]` in millimeters (`i16`) per limb.
    pub limb_dpos: Vec<[[i16; 3]; 11]>,
    /// Cumulative `frame_info` root displacement `[dx, dy, dz]` in mm per frame.
    pub root_pos: Vec<[i16; 3]>,
    /// Cumulative `frame_info` root yaw in milliradians per frame.
    pub root_yaw: Vec<i16>,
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
    bind_nodes: Option<&[crate::model::ModelNode]>,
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
            // 1. Rotation (OpenCE `model_animations.c:940`: compressed static nodes read `default_rotations[n]`!)
            let q = if rot_adj[n] == usize::MAX {
                if def_rot_off + (n + 1) * 6 <= cbuf.len() {
                    decompress_quat_6byte(cbuf, def_rot_off + n * 6)
                } else if let Some(bn) = bind_nodes.and_then(|s| s.get(n)) {
                    bn.rot
                } else {
                    [0.0, 0.0, 0.0, 1.0]
                }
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
            // 2. Translation (OpenCE `model_animations.c:983`: compressed static nodes read `default_translations[n]`!)
            let pos = if tr_adj[n] == usize::MAX {
                if def_tr_off + (n + 1) * 12 <= cbuf.len() {
                    read_v3(def_tr_off + n * 12)
                } else if let Some(bn) = bind_nodes.and_then(|s| s.get(n)) {
                    bn.pos
                } else {
                    [0.0; 3]
                }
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

fn map_11_limb_nodes<F>(count: usize, mut name_at: F) -> [Option<usize>; 11]
where
    F: FnMut(usize) -> String,
{
    let mut limb_node: [Option<usize>; 11] = [None; 11];
    for ni in 0..count {
        let nl = name_at(ni).to_ascii_lowercase();
        if limb_node[0].is_none() && nl.contains("pelvis") { limb_node[0] = Some(ni); }
        else if limb_node[1].is_none() && (nl.contains("spine1") || nl.contains("chest")) { limb_node[1] = Some(ni); }
        else if limb_node[2].is_none() && nl.contains("head") { limb_node[2] = Some(ni); }
        else if limb_node[3].is_none() && nl.contains("l upperarm") { limb_node[3] = Some(ni); }
        else if limb_node[4].is_none() && nl.contains("l forearm") { limb_node[4] = Some(ni); }
        else if limb_node[5].is_none() && nl.contains("r upperarm") { limb_node[5] = Some(ni); }
        else if limb_node[6].is_none() && nl.contains("r forearm") { limb_node[6] = Some(ni); }
        else if limb_node[7].is_none() && nl.contains("l thigh") { limb_node[7] = Some(ni); }
        else if limb_node[8].is_none() && nl.contains("l calf") { limb_node[8] = Some(ni); }
        else if limb_node[9].is_none() && nl.contains("r thigh") { limb_node[9] = Some(ni); }
        else if limb_node[10].is_none() && nl.contains("r calf") { limb_node[10] = Some(ni); }
    }
    if limb_node[1].is_none() {
        for ni in 0..count {
            if name_at(ni).to_ascii_lowercase().contains("spine") {
                limb_node[1] = Some(ni);
                break;
            }
        }
    }
    limb_node
}

fn eval_mode_bind_globals(mode_nodes: &[crate::model::ModelNode]) -> (Vec<[f32; 4]>, Vec<[f32; 3]>) {
    let q_conj = |q: [f32; 4]| [-q[0], -q[1], -q[2], q[3]];
    let q_rot = |q: [f32; 4], v: [f32; 3]| {
        let tx = 2.0 * (q[1] * v[2] - q[2] * v[1]);
        let ty = 2.0 * (q[2] * v[0] - q[0] * v[2]);
        let tz = 2.0 * (q[0] * v[1] - q[1] * v[0]);
        [
            v[0] + q[3] * tx + (q[1] * tz - q[2] * ty),
            v[1] + q[3] * ty + (q[2] * tx - q[0] * tz),
            v[2] + q[3] * tz + (q[0] * ty - q[1] * tx),
        ]
    };
    let ncnt = mode_nodes.len();
    let mut brot = vec![[0.0f32, 0.0, 0.0, 1.0]; ncnt];
    let mut bpos = vec![[0.0f32; 3]; ncnt];
    for (n, bn) in mode_nodes.iter().enumerate() {
        let lr = q_conj(bn.rot);
        let lp = bn.pos;
        if bn.parent >= 0 && (bn.parent as usize) < n {
            let pi = bn.parent as usize;
            let rp = q_rot(brot[pi], lp);
            bpos[n] = [bpos[pi][0] + rp[0], bpos[pi][1] + rp[1], bpos[pi][2] + rp[2]];
            brot[n] = quat_mul(brot[pi], lr);
        } else {
            bpos[n] = lp;
            brot[n] = lr;
        }
    }
    (brot, bpos)
}

fn extract_11_limb_clip_with_mode(
    map: &HaloMap,
    antr_path: &str,
    ao: usize,
    mode_nodes: &[crate::model::ModelNode],
    max_kf_cap: usize,
    sample_interval: usize,
) -> Option<ExtractedCutAnim> {
    let orig_ticks = r_u16(&map.data, ao + 0x22).unwrap_or(30).max(1);
    let ncnt = r_u16(&map.data, ao + 0x2C).unwrap_or(0) as usize;
    if ncnt == 0 {
        return None;
    }
    let antr_nodes = extract_antr_nodes(map, antr_path);

    // Map each antr node to matching mode bind node (by exact index if same name, else by name!)
    let mut mapped_bind: Vec<Option<crate::model::ModelNode>> = vec![None; ncnt];
    for n in 0..ncnt {
        if let Some(bn) = mode_nodes.get(n) {
            if antr_nodes.get(n).map_or(true, |an| an.name.eq_ignore_ascii_case(&bn.name)) {
                mapped_bind[n] = Some(bn.clone());
                continue;
            }
        }
        if let Some(an) = antr_nodes.get(n) {
            if let Some(bn) = mode_nodes.iter().find(|m| m.name.eq_ignore_ascii_case(&an.name)) {
                mapped_bind[n] = Some(bn.clone());
            }
        }
    }
    let bind_vec: Vec<crate::model::ModelNode> = mapped_bind
        .iter()
        .enumerate()
        .map(|(n, opt)| {
            if let Some(bn) = opt {
                let mut c = bn.clone();
                if let Some(an) = antr_nodes.get(n) {
                    c.parent = an.parent;
                }
                c
            } else {
                crate::model::ModelNode {
                    name: antr_nodes.get(n).map(|x| x.name.clone()).unwrap_or_default(),
                    parent: antr_nodes.get(n).map(|x| x.parent).unwrap_or(-1),
                    pos: [0.0; 3],
                    rot: [0.0, 0.0, 0.0, 1.0],
                }
            }
        })
        .collect();
    let bind_slice = if !mode_nodes.is_empty() { Some(bind_vec.as_slice()) } else { None };
    let base_poses_storage: Vec<ExtractedBonePose> = bind_vec
        .iter()
        .map(|bn| ExtractedBonePose {
            rot: [
                (bn.rot[0] * 32767.0).round().clamp(-32767.0, 32767.0) as i16,
                (bn.rot[1] * 32767.0).round().clamp(-32767.0, 32767.0) as i16,
                (bn.rot[2] * 32767.0).round().clamp(-32767.0, 32767.0) as i16,
                (bn.rot[3] * 32767.0).round().clamp(-32767.0, 32767.0) as i16,
            ],
            pos: bn.pos,
        })
        .collect();
    let base_pose_opt = if !mode_nodes.is_empty() { Some(base_poses_storage.as_slice()) } else { None };

    let max_kf = (orig_ticks as usize).div_ceil(sample_interval).clamp(1, max_kf_cap);
    let clip = decode_antr_clip(map, ao, 0, false, ncnt, max_kf, base_pose_opt)
        .or_else(|| decode_compressed_antr_clip(map, ao, ncnt, max_kf, bind_slice))?;
    if clip.frame_count == 0 {
        return None;
    }

    let anim_limb = map_11_limb_nodes(ncnt.min(antr_nodes.len()), |i| antr_nodes[i].name.clone());
    let mode_limb = map_11_limb_nodes(mode_nodes.len(), |i| mode_nodes[i].name.clone());
    let (mode_brot, mode_bpos) = eval_mode_bind_globals(mode_nodes);

    let q_conj = |q: [f32; 4]| [-q[0], -q[1], -q[2], q[3]];
    let q_rot = |q: [f32; 4], v: [f32; 3]| {
        let tx = 2.0 * (q[1] * v[2] - q[2] * v[1]);
        let ty = 2.0 * (q[2] * v[0] - q[0] * v[2]);
        let tz = 2.0 * (q[0] * v[1] - q[1] * v[0]);
        [
            v[0] + q[3] * tx + (q[1] * tz - q[2] * ty),
            v[1] + q[3] * ty + (q[2] * tx - q[0] * tz),
            v[2] + q[3] * tz + (q[0] * ty - q[1] * tx),
        ]
    };

    // Fallback bind pose from clip frame 0 if mode_nodes wasn't found
    let mut fb_brot = vec![[0.0f32, 0.0, 0.0, 1.0]; ncnt];
    let mut fb_bpos = vec![[0.0f32; 3]; ncnt];
    if mode_nodes.is_empty() {
        for n in 0..ncnt {
            let par = antr_nodes.get(n).map(|x| x.parent).unwrap_or(-1);
            let lr = q_conj(quat_i16_to_f32(clip.poses[n].rot));
            let lp = clip.poses[n].pos;
            if par >= 0 && (par as usize) < n {
                let pi = par as usize;
                let rp = q_rot(fb_brot[pi], lp);
                fb_bpos[n] = [fb_bpos[pi][0] + rp[0], fb_bpos[pi][1] + rp[1], fb_bpos[pi][2] + rp[2]];
                fb_brot[n] = quat_mul(fb_brot[pi], lr);
            } else {
                fb_bpos[n] = lp;
                fb_brot[n] = lr;
            }
        }
    }

    // Decode cumulative `animation->frame_info` root displacement `(dx, dy, dz, dyaw)` (OpenCE `model_animation_definitions.h`)
    let fitype = r_i16(&map.data, ao + 0x26).unwrap_or(0);
    let fi_sz = r_u32(&map.data, ao + 0x48).unwrap_or(0) as usize;
    let fi_va = r_u32(&map.data, ao + 0x54).unwrap_or(0);
    let mut cum_root: Vec<([f32; 3], f32)> = vec![([0.0; 3], 0.0); orig_ticks as usize];
    if fitype > 0 && fi_sz > 0 && fi_va >= map.magic_delta {
        let fbase = (fi_va - map.magic_delta) as usize;
        let fstride = match fitype { 1 => 8usize, 2 => 12, 3 => 16, _ => 0 };
        if fstride > 0 {
            let avail = (fi_sz / fstride).min(orig_ticks as usize);
            let mut rx = 0.0f32;
            let mut ry = 0.0f32;
            let mut rz = 0.0f32;
            let mut ryaw = 0.0f32;
            for ti in 0..avail {
                let fo = fbase + ti * fstride;
                if fo + fstride > map.data.len() { break; }
                let (cy, sy) = (ryaw.cos(), ryaw.sin());
                let dx = r_f32(&map.data, fo).unwrap_or(0.0);
                let dy = r_f32(&map.data, fo + 4).unwrap_or(0.0);
                let (dz, dyaw) = match fitype {
                    1 => (0.0, 0.0),
                    2 => (0.0, r_f32(&map.data, fo + 8).unwrap_or(0.0)),
                    _ => (r_f32(&map.data, fo + 8).unwrap_or(0.0), r_f32(&map.data, fo + 12).unwrap_or(0.0)),
                };
                rx += cy * dx - sy * dy;
                ry += sy * dx + cy * dy;
                rz += dz;
                ryaw += dyaw;
                cum_root[ti] = ([rx, ry, rz], ryaw);
            }
            for ti in avail..(orig_ticks as usize) {
                cum_root[ti] = ([rx, ry, rz], ryaw);
            }
        }
    }

    let mut limb_quats = Vec::with_capacity(clip.frame_count);
    let mut limb_dpos = Vec::with_capacity(clip.frame_count);
    let mut root_pos = Vec::with_capacity(clip.frame_count);
    let mut root_yaw = Vec::with_capacity(clip.frame_count);
    let mut anim_rot = vec![[0.0f32, 0.0, 0.0, 1.0]; ncnt];
    let mut anim_pos = vec![[0.0f32; 3]; ncnt];

    for fi in 0..clip.frame_count {
        let fbase = fi * ncnt;
        for n in 0..ncnt {
            let par = antr_nodes.get(n).map(|x| x.parent).unwrap_or(-1);
            let lr = q_conj(quat_i16_to_f32(clip.poses[fbase + n].rot));
            let lp = clip.poses[fbase + n].pos;
            if par >= 0 && (par as usize) < n {
                let pi = par as usize;
                let rp = q_rot(anim_rot[pi], lp);
                anim_pos[n] = [anim_pos[pi][0] + rp[0], anim_pos[pi][1] + rp[1], anim_pos[pi][2] + rp[2]];
                anim_rot[n] = quat_mul(anim_rot[pi], lr);
            } else {
                anim_pos[n] = lp;
                anim_rot[n] = lr;
            }
        }

        let mut lq = [[0i8, 0, 0, 127]; 11];
        let mut ld = [[0i16; 3]; 11];
        for l in 0..11 {
            if let Some(ani) = anim_limb[l] {
                let (br, bp) = if let Some(mni) = mode_limb[l] {
                    (mode_brot[mni], mode_bpos[mni])
                } else {
                    (fb_brot[ani], fb_bpos[ani])
                };
                let mut dq = quat_mul(anim_rot[ani], q_conj(br));
                if dq[3] < 0.0 {
                    dq = [-dq[0], -dq[1], -dq[2], -dq[3]];
                }
                lq[l] = [
                    (dq[0] * 127.0).round().clamp(-127.0, 127.0) as i8,
                    (dq[1] * 127.0).round().clamp(-127.0, 127.0) as i8,
                    (dq[2] * 127.0).round().clamp(-127.0, 127.0) as i8,
                    (dq[3] * 127.0).round().clamp(-127.0, 127.0) as i8,
                ];
                let dp = [
                    anim_pos[ani][0] - bp[0],
                    anim_pos[ani][1] - bp[1],
                    anim_pos[ani][2] - bp[2],
                ];
                ld[l] = [
                    (dp[0] * 1000.0).round().clamp(-32000.0, 32000.0) as i16,
                    (dp[1] * 1000.0).round().clamp(-32000.0, 32000.0) as i16,
                    (dp[2] * 1000.0).round().clamp(-32000.0, 32000.0) as i16,
                ];
            }
        }
        let src_ti = if clip.frame_count > 1 && orig_ticks > 1 {
            (fi * (orig_ticks as usize - 1)) / (clip.frame_count - 1)
        } else {
            0
        }.min(cum_root.len().saturating_sub(1));
        let (rp, ry) = cum_root.get(src_ti).copied().unwrap_or(([0.0; 3], 0.0));
        root_pos.push([
            (rp[0] * 1000.0).round().clamp(-32000.0, 32000.0) as i16,
            (rp[1] * 1000.0).round().clamp(-32000.0, 32000.0) as i16,
            (rp[2] * 1000.0).round().clamp(-32000.0, 32000.0) as i16,
        ]);
        root_yaw.push((ry * 1000.0).round().clamp(-32000.0, 32000.0) as i16);
        limb_quats.push(lq);
        limb_dpos.push(ld);
    }

    Some(ExtractedCutAnim {
        orig_ticks,
        limb_quats,
        limb_dpos,
        root_pos,
        root_yaw,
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

    // Resolve matching character `.mode` tag (handles `cinematics\animations\<char>\x10\x10` -> `characters\<char>\...`)!
    let antr_low = antr_path.to_ascii_lowercase();
    let char_hint: Option<&str> = if antr_low.contains("captain") {
        Some("characters\\captain\\captain")
    } else if antr_low.contains("cortana") {
        Some("characters\\cortana\\cortana")
    } else if antr_low.contains("chief") || antr_low.contains("cyborg") {
        Some("characters\\cyborg\\cyborg")
    } else if antr_low.contains("crewman") {
        Some("characters\\crewman\\crewman")
    } else if antr_low.contains("pilot") {
        Some("characters\\pilot\\pilot")
    } else if antr_low.contains("marine") {
        Some("characters\\marine\\marine")
    } else if antr_low.contains("elite") {
        Some("characters\\elite\\elite")
    } else if antr_low.contains("grunt") {
        Some("characters\\grunt\\grunt")
    } else {
        None
    };
    let mode_nodes: Vec<crate::model::ModelNode> = map
        .extract_model(antr_path)
        .or_else(|| char_hint.and_then(|p| map.extract_model(p)))
        .or_else(|| {
            let key = char_hint.and_then(|p| p.split('\\').nth(1)).unwrap_or("");
            if key.is_empty() { return None; }
            map.tags
                .iter()
                .find(|t| t.class == *b"edom" && t.path.to_ascii_lowercase().contains(key))
                .and_then(|t| map.extract_model(&t.path))
        })
        .map(|m| m.nodes)
        .unwrap_or_default();

    extract_11_limb_clip_with_mode(map, antr_path, ao, &mode_nodes, 160, 3)
}

/// Resolve through the biped's animation graph, including model variants
/// whose graph is shared with the base model.
fn biped_base_animations(map: &HaloMap, mode_path: &str) -> Option<(String, Vec<(usize, String)>)> {
    // 1. Data-driven lookup: find any `bipd` tag referencing `mode_path` at `+0x28` and read its `antr` at `+0x38`!
    let mode_tid = map
        .tags
        .iter()
        .find(|t| t.class == *b"edom" && t.path.eq_ignore_ascii_case(mode_path))
        .map(|t| t.id);
    let mut antr_path: Option<String> = None;
    if let Some(mtid) = mode_tid {
        for t in &map.tags {
            if t.class != *b"dpib" || t.data_va < map.magic_delta {
                continue;
            }
            let off = (t.data_va - map.magic_delta) as usize;
            if r_u32(&map.data, off + 0x34) == Some(mtid) {
                if let Some(atid) = r_u32(&map.data, off + 0x44) {
                    if let Some(atag) = map.tags.iter().find(|x| x.id == atid && x.class == *b"rtna") {
                        antr_path = Some(atag.path.clone());
                        break;
                    }
                }
            }
        }
    }
    // 2. Path fallback: same path `antr` tag (e.g. `characters\marine\marine`)
    if antr_path.is_none() {
        if let Some(atag) = map.tags.iter().find(|t| t.class == *b"rtna" && t.path.eq_ignore_ascii_case(mode_path)) {
            antr_path = Some(atag.path.clone());
        } else {
            let low = mode_path.to_ascii_lowercase();
            let dir_key = low.split('\\').nth(1).unwrap_or("");
            if !dir_key.is_empty() {
                if let Some(atag) = map.tags.iter().find(|t| {
                    t.class == *b"rtna"
                        && t.path.to_ascii_lowercase().starts_with("characters\\")
                        && t.path.to_ascii_lowercase().contains(dir_key)
                }) {
                    antr_path = Some(atag.path.clone());
                }
            }
        }
    }
    let antr_path = antr_path?;
    let atag = map
        .tags
        .iter()
        .find(|t| t.class == *b"rtna" && t.path.eq_ignore_ascii_case(&antr_path))?;
    if atag.data_va < map.magic_delta {
        return None;
    }
    let aoff = (atag.data_va - map.magic_delta) as usize;
    let anim_cnt = r_u32(&map.data, aoff + 0x74)? as usize;
    let anim_va = r_u32(&map.data, aoff + 0x78)?;
    if anim_cnt == 0 || anim_va < map.magic_delta {
        return None;
    }
    let abase = (anim_va - map.magic_delta) as usize;
    let mut anims: Vec<(usize, String)> = Vec::with_capacity(anim_cnt);
    for ai in 0..anim_cnt {
        let ao = abase + ai * 180;
        if ao + 180 > map.data.len() { break; }
        if r_u16(&map.data, ao + 0x20)? != 0 { continue; }
        let raw = &map.data[ao..ao + 32];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(32);
        anims.push((ao, String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase()));
    }

    Some((antr_path, anims))
}

/// Forward motion is sampled every simulation tick. The same frame supplies
/// the pose and its root translation (units/bipeds.c).
pub fn extract_biped_gaits(
    map: &HaloMap,
    mode_path: &str,
    nodes: &[crate::model::ModelNode],
) -> [Option<ExtractedCutAnim>; 2] {
    let Some((graph, anims)) = biped_base_animations(map, mode_path) else {
        return [None, None];
    };
    ["alert", "stand"].map(|seat| {
        for stance in ["unarmed", "rifle", "pistol"] {
            let key = format!("{seat} {stance} move-front");
            for (ao, name) in &anims {
                if name.split('%').next() != Some(key.as_str()) { continue; }
                let ticks = r_u16(&map.data, *ao + 0x22)?;
                if !(2..=64).contains(&ticks) { continue; }
                let Some(clip) = extract_11_limb_clip_with_mode(map, &graph, *ao, nodes, 64, 1) else {
                    continue;
                };
                if clip.limb_quats.len() == ticks as usize
                    && clip.limb_quats.windows(2).any(|q| q[0] != q[1])
                    && clip.root_pos.last().is_some_and(|v| v[0] > 0)
                {
                    return Some(clip);
                }
            }
        }
        None
    })
}

/// Extract a biped's natural standing idle pose (`([[i8; 4]; 11], [[i16; 3]; 11])`) from its
/// retail `.bipd` -> `.antr` tag so idle/walking/talking bipeds NEVER revert to horizontal bind T-pose!
pub fn extract_biped_idle_pose(
    map: &HaloMap,
    mode_path: &str,
    mode_nodes: &[crate::model::ModelNode],
) -> Option<([[i8; 4]; 11], [[i16; 3]; 11])> {
    if mode_nodes.is_empty() {
        return None;
    }
    let (antr_path, anims) = biped_base_animations(map, mode_path)?;
    // Prefer relaxed unarmed standing idle -> armed standing idle -> generic standing idle (never vehicle/crouch!)
    let pats = [
        "alert unarmed idle",
        "stand unarmed idle",
        "alert pistol idle",
        "stand pistol idle",
        "alert rifle idle",
        "stand rifle idle",
        "stand fixed idle",
    ];
    let mut chosen_ao: Option<usize> = None;
    'outer: for pat in pats {
        for (ao, nm) in &anims {
            if nm.starts_with(pat) {
                chosen_ao = Some(*ao);
                break 'outer;
            }
        }
    }
    if chosen_ao.is_none() {
        for (ao, nm) in &anims {
            if nm.contains("idle")
                && !nm.contains("driver")
                && !nm.contains("gunner")
                && !nm.contains("rider")
                && !nm.contains("passenger")
                && !nm.contains("crouch")
                && !nm.contains("airborne")
            {
                chosen_ao = Some(*ao);
                break;
            }
        }
    }
    let ao = chosen_ao?;
    let clip = extract_11_limb_clip_with_mode(map, &antr_path, ao, mode_nodes, 2, 3)?;
    Some((clip.limb_quats[0], clip.limb_dpos[0]))
}


/// Extract a biped's natural seated/driver/pilot `.antr` pose (`w-driver idle`, `p-rider`, `chair`, `seat`, etc.)
/// so Bridge pilots, Warthog drivers/gunners, and seated crewmen render with authentic Bungie seated posture.
pub fn extract_biped_sit_pose(
    map: &HaloMap,
    mode_path: &str,
    mode_nodes: &[crate::model::ModelNode],
) -> Option<([[i8; 4]; 11], [[i16; 3]; 11])> {
    if mode_nodes.is_empty() {
        return None;
    }
    let mode_tid = map
        .tags
        .iter()
        .find(|t| t.class == *b"edom" && t.path.eq_ignore_ascii_case(mode_path))
        .map(|t| t.id);
    let mut antr_path: Option<String> = None;
    if let Some(mtid) = mode_tid {
        for t in &map.tags {
            if t.class != *b"dpib" || t.data_va < map.magic_delta {
                continue;
            }
            let off = (t.data_va - map.magic_delta) as usize;
            if r_u32(&map.data, off + 0x34) == Some(mtid) {
                if let Some(atid) = r_u32(&map.data, off + 0x44) {
                    if let Some(atag) = map.tags.iter().find(|x| x.id == atid && x.class == *b"rtna") {
                        antr_path = Some(atag.path.clone());
                        break;
                    }
                }
            }
        }
    }
    if antr_path.is_none() {
        if let Some(atag) = map.tags.iter().find(|t| t.class == *b"rtna" && t.path.eq_ignore_ascii_case(mode_path)) {
            antr_path = Some(atag.path.clone());
        } else {
            let low = mode_path.to_ascii_lowercase();
            let dir_key = low.split('\\').nth(1).unwrap_or("");
            if !dir_key.is_empty() {
                if let Some(atag) = map.tags.iter().find(|t| {
                    t.class == *b"rtna"
                        && t.path.to_ascii_lowercase().starts_with("characters\\")
                        && t.path.to_ascii_lowercase().contains(dir_key)
                }) {
                    antr_path = Some(atag.path.clone());
                }
            }
        }
    }
    let antr_path = antr_path?;
    let atag = map
        .tags
        .iter()
        .find(|t| t.class == *b"rtna" && t.path.eq_ignore_ascii_case(&antr_path))?;
    if atag.data_va < map.magic_delta {
        return None;
    }
    let aoff = (atag.data_va - map.magic_delta) as usize;
    let anim_cnt = r_u32(&map.data, aoff + 0x74)? as usize;
    let anim_va = r_u32(&map.data, aoff + 0x78)?;
    if anim_cnt == 0 || anim_va < map.magic_delta {
        return None;
    }
    let abase = (anim_va - map.magic_delta) as usize;
    let mut anims: Vec<(usize, String)> = Vec::with_capacity(anim_cnt);
    for ai in 0..anim_cnt {
        let ao = abase + ai * 180;
        if ao + 180 > map.data.len() { break; }
        let raw = &map.data[ao..ao + 32];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(32);
        anims.push((ao, String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase()));
    }
    let is_cyborg = mode_path.to_ascii_lowercase().contains("cyborg");
    let pats: &[&str] = if is_cyborg {
        &[
            "ct-driver idle",
            "ct-driver",
            "cryo",
            "w-driver idle",
            "driver idle",
        ]
    } else {
        &[
            "w-driver idle",
            "c-driver idle",
            "p-rider",
            "passenger idle",
            "w-passenger idle",
            "chair",
            "seat",
            "driver idle",
        ]
    };
    let mut chosen_ao: Option<usize> = None;
    'outer: for pat in pats {
        for (ao, nm) in &anims {
            if nm.contains(pat) && !nm.contains("enter") && !nm.contains("exit") {
                chosen_ao = Some(*ao);
                break 'outer;
            }
        }
    }
    let ao = chosen_ao?;
    let clip = extract_11_limb_clip_with_mode(map, &antr_path, ao, mode_nodes, 2, 3)?;
    Some((clip.limb_quats[0], clip.limb_dpos[0]))
}


/// Extract exact rest-pose `frame jawbone` pivot and full-open (`mouth_aperture = 1.0`)
/// model-space delta quaternion `[i8; 4]` + translation `[i16; 3]` (mm) from the biped's
/// retail `.antr` `_unit_seat_animation_mouth_aperture` (`stand talk`) overlay clip!
pub fn extract_biped_jaw_talk_pose(
    map: &HaloMap,
    mode_path: &str,
    mode_nodes: &[crate::model::ModelNode],
) -> Option<([f32; 3], [i8; 4], [i16; 3])> {
    if mode_nodes.is_empty() {
        return None;
    }
    let mlow = mode_path.to_ascii_lowercase();
    let jaw_ni_opt = mode_nodes.iter().position(|n| {
        let nl = n.name.to_ascii_lowercase();
        nl.contains("jawbone") || nl.contains("jaw")
    });
    let head_ni_opt = mode_nodes.iter().position(|n| {
        let nl = n.name.to_ascii_lowercase();
        nl.contains("head")
    });
    // For talking human bipeds without a separate `frame jawbone` (Sgt. Avery Johnson / Marines / Crewmen),
    // compute an exact anatomical jaw hinge pivot relative to `bip01 head` so retail `snd!` mouth_data animates their mouth!
    if jaw_ni_opt.is_none() {
        let is_human_talker = mlow.contains("marine") || mlow.contains("crewman") || mlow.contains("johnson");
        let Some(hni) = head_ni_opt.filter(|_| is_human_talker) else {
            return None;
        };
        let q_conj = |q: [f32; 4]| [-q[0], -q[1], -q[2], q[3]];
        let q_mul = |a: [f32; 4], b: [f32; 4]| [
            a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
            a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
            a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
            a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
        ];
        let q_rot = |q: [f32; 4], v: [f32; 3]| {
            let tx = 2.0 * (q[1] * v[2] - q[2] * v[1]);
            let ty = 2.0 * (q[2] * v[0] - q[0] * v[2]);
            let tz = 2.0 * (q[0] * v[1] - q[1] * v[0]);
            [
                v[0] + q[3] * tx + (q[1] * tz - q[2] * ty),
                v[1] + q[3] * ty + (q[2] * tx - q[0] * tz),
                v[2] + q[3] * tz + (q[0] * ty - q[1] * tx),
            ]
        };
        let mut n_pos = vec![[0.0f32; 3]; mode_nodes.len()];
        let mut n_rot = vec![[0.0f32, 0.0, 0.0, 1.0]; mode_nodes.len()];
        for (ni, nd) in mode_nodes.iter().enumerate() {
            let lq = q_conj(nd.rot);
            if nd.parent >= 0 && (nd.parent as usize) < ni {
                let pi = nd.parent as usize;
                let rp = q_rot(n_rot[pi], nd.pos);
                n_pos[ni] = [n_pos[pi][0] + rp[0], n_pos[pi][1] + rp[1], n_pos[pi][2] + rp[2]];
                n_rot[ni] = q_mul(n_rot[pi], lq);
            } else {
                n_pos[ni] = nd.pos;
                n_rot[ni] = lq;
            }
        }
        let hp = n_pos[hni];
        // Anatomical jaw joint sits right below ears, slightly forward of neck pivot, pitching +11 deg downward (+Y)
        let jaw_piv = [hp[0] + 0.008, hp[1], hp[2] + 0.012];
        // sin(5.5 deg) = 0.0958 -> ~12/127 around +Y (clean, clearly visible speech opening without distortion)
        return Some((jaw_piv, [0, 12, 0, 126], [0, 0, 0]));
    }
    let jaw_ni = jaw_ni_opt?;

    // Compute exact model-space rest-pose position & orientation of `jaw_ni`
    let q_conj = |q: [f32; 4]| [-q[0], -q[1], -q[2], q[3]];
    let q_mul = |a: [f32; 4], b: [f32; 4]| [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ];
    let q_rot = |q: [f32; 4], v: [f32; 3]| {
        let tx = 2.0 * (q[1] * v[2] - q[2] * v[1]);
        let ty = 2.0 * (q[2] * v[0] - q[0] * v[2]);
        let tz = 2.0 * (q[0] * v[1] - q[1] * v[0]);
        [
            v[0] + q[3] * tx + (q[1] * tz - q[2] * ty),
            v[1] + q[3] * ty + (q[2] * tx - q[0] * tz),
            v[2] + q[3] * tz + (q[0] * ty - q[1] * tx),
        ]
    };
    let mut n_pos = vec![[0.0f32; 3]; mode_nodes.len()];
    let mut n_rot = vec![[0.0f32, 0.0, 0.0, 1.0]; mode_nodes.len()];
    for (ni, nd) in mode_nodes.iter().enumerate() {
        let lq = q_conj(nd.rot);
        if nd.parent >= 0 && (nd.parent as usize) < ni {
            let pi = nd.parent as usize;
            let rp = q_rot(n_rot[pi], nd.pos);
            n_pos[ni] = [n_pos[pi][0] + rp[0], n_pos[pi][1] + rp[1], n_pos[pi][2] + rp[2]];
            n_rot[ni] = q_mul(n_rot[pi], lq);
        } else {
            n_pos[ni] = nd.pos;
            n_rot[ni] = lq;
        }
    }
    let jaw_pivot = n_pos[jaw_ni];
    let r_jaw = n_rot[jaw_ni];

    // Find the biped's retail `.antr` tag (data-driven `bipd` -> `antr`, then path fallback)
    let mode_tid = map
        .tags
        .iter()
        .find(|t| t.class == *b"edom" && t.path.eq_ignore_ascii_case(mode_path))
        .map(|t| t.id);
    let mut antr_path: Option<String> = None;
    if let Some(mtid) = mode_tid {
        for t in &map.tags {
            if t.class != *b"dpib" || t.data_va < map.magic_delta { continue; }
            let off = (t.data_va - map.magic_delta) as usize;
            if r_u32(&map.data, off + 0x34) == Some(mtid) {
                if let Some(atid) = r_u32(&map.data, off + 0x44) {
                    if let Some(atag) = map.tags.iter().find(|x| x.id == atid && x.class == *b"rtna") {
                        antr_path = Some(atag.path.clone());
                        break;
                    }
                }
            }
        }
    }
    if antr_path.is_none() {
        if let Some(atag) = map.tags.iter().find(|t| t.class == *b"rtna" && t.path.eq_ignore_ascii_case(mode_path)) {
            antr_path = Some(atag.path.clone());
        }
    }

    // Default anatomically accurate Halo CE jaw-open fallback (~20 deg downward hinge) if no `stand talk` clip
    let mut dq_model: [f32; 4] = [0.0, 0.1736, 0.0, 0.9848];
    let mut dpos_model: [f32; 3] = [0.0, 0.0, -0.004];

    if let Some(ap) = antr_path {
        if let Some(atag) = map.tags.iter().find(|t| t.class == *b"rtna" && t.path.eq_ignore_ascii_case(&ap)) {
            if atag.data_va >= map.magic_delta {
                let aoff = (atag.data_va - map.magic_delta) as usize;
                let anim_cnt = r_u32(&map.data, aoff + 0x74).unwrap_or(0) as usize;
                let anim_va = r_u32(&map.data, aoff + 0x78).unwrap_or(0);
                if anim_cnt > 0 && anim_va >= map.magic_delta {
                    let abase = (anim_va - map.magic_delta) as usize;
                    // Prefer `_unit_seat_animation_mouth_aperture` (index 10 in unit_seat.animations), else `"stand talk"`
                    let mut talk_ai: Option<usize> = None;
                    let ucnt = r_u32(&map.data, aoff + 0x0C).unwrap_or(0) as usize;
                    let uva = r_u32(&map.data, aoff + 0x10).unwrap_or(0);
                    if ucnt > 0 && uva >= map.magic_delta {
                        let ubase = (uva - map.magic_delta) as usize;
                        for ui in 0..ucnt {
                            let uo = ubase + ui * 100;
                            let sacnt = r_u32(&map.data, uo + 64).unwrap_or(0) as usize;
                            let sava = r_u32(&map.data, uo + 68).unwrap_or(0);
                            if sacnt > 10 && sava >= map.magic_delta {
                                let sab = (sava - map.magic_delta) as usize;
                                let idx = i16::from_le_bytes([map.data[sab + 20], map.data[sab + 21]]);
                                if idx >= 0 && (idx as usize) < anim_cnt {
                                    talk_ai = Some(idx as usize);
                                    break;
                                }
                            }
                        }
                    }
                    if talk_ai.is_none() {
                        for ai in 0..anim_cnt {
                            let ao = abase + ai * 180;
                            if ao + 180 > map.data.len() { break; }
                            let raw = &map.data[ao..ao + 32];
                            let end = raw.iter().position(|&b| b == 0).unwrap_or(32);
                            let nm = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
                            if nm.contains("talk") || nm.contains("mouth") {
                                talk_ai = Some(ai);
                                break;
                            }
                        }
                    }
                    if let Some(ai) = talk_ai {
                        let ao = abase + ai * 180;
                        let flags = r_u16(&map.data, ao + 0x3A).unwrap_or(0);
                        let tfl = [
                            r_u32(&map.data, ao + 0x5C).unwrap_or(0),
                            r_u32(&map.data, ao + 0x60).unwrap_or(0),
                        ];
                        let rfl = [
                            r_u32(&map.data, ao + 0x6C).unwrap_or(0),
                            r_u32(&map.data, ao + 0x70).unwrap_or(0),
                        ];
                        let jaw_has_t = bit_set(tfl, jaw_ni);
                        let jaw_has_r = bit_set(rfl, jaw_ni);
                        let clip = if (flags & 1) != 0 {
                            decode_compressed_antr_clip(map, ao, mode_nodes.len(), 2, None)
                        } else {
                            decode_antr_clip(map, ao, 0, false, mode_nodes.len(), 2, None)
                        };
                        if let Some(cl) = clip {
                            if let Some(bp) = cl.poses.get(jaw_ni) {
                                // ChupathingyCE `model_animations.c:1233`: ONLY apply rotation/translation
                                // when the overlay animation's node bitmask (`rfl`/`tfl`) enables it!
                                // Never leak `default_data` rest-pose bone offset as an overlay translation!
                                if jaw_has_r {
                                    let q_ov = [
                                        -(bp.rot[0] as f32) / 32767.0,
                                        -(bp.rot[1] as f32) / 32767.0,
                                        -(bp.rot[2] as f32) / 32767.0,
                                        (bp.rot[3] as f32) / 32767.0,
                                    ];
                                    let len = (q_ov[0]*q_ov[0] + q_ov[1]*q_ov[1] + q_ov[2]*q_ov[2] + q_ov[3]*q_ov[3]).sqrt();
                                    if len > 0.1 {
                                        let qn = [q_ov[0]/len, q_ov[1]/len, q_ov[2]/len, q_ov[3]/len];
                                        let qm = q_mul(q_mul(r_jaw, qn), q_conj(r_jaw));
                                        let mlen = (qm[0]*qm[0] + qm[1]*qm[1] + qm[2]*qm[2] + qm[3]*qm[3]).sqrt().max(1e-6);
                                        let sgn = if qm[3] < 0.0 { -1.0 } else { 1.0 };
                                        dq_model = [qm[0]/mlen*sgn, qm[1]/mlen*sgn, qm[2]/mlen*sgn, qm[3]/mlen*sgn];
                                    }
                                }
                                if jaw_has_t {
                                    let tmag = (bp.pos[0]*bp.pos[0] + bp.pos[1]*bp.pos[1] + bp.pos[2]*bp.pos[2]).sqrt();
                                    dpos_model = if tmag < 0.04 { q_rot(r_jaw, bp.pos) } else { [0.0; 3] };
                                } else {
                                    dpos_model = [0.0; 3];
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let q_i8 = [
        (dq_model[0] * 127.0).round().clamp(-127.0, 127.0) as i8,
        (dq_model[1] * 127.0).round().clamp(-127.0, 127.0) as i8,
        (dq_model[2] * 127.0).round().clamp(-127.0, 127.0) as i8,
        (dq_model[3] * 127.0).round().clamp(-127.0, 127.0) as i8,
    ];
    let dp_i16 = [
        (dpos_model[0] * 1000.0).round().clamp(-32767.0, 32767.0) as i16,
        (dpos_model[1] * 1000.0).round().clamp(-32767.0, 32767.0) as i16,
        (dpos_model[2] * 1000.0).round().clamp(-32767.0, 32767.0) as i16,
    ];
    Some((jaw_pivot, q_i8, dp_i16))
}
