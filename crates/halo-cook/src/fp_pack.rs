//! Cooks Master Chief's armored FP hands (`characters\cyborg\fp\fp`) merged into each weapon's
//! unified Bungie `antr` skeleton (`AssaultRifle`, `Pistol`, `PlasmaRifle`, `PlasmaPistol`)
//! into ONE shared `packs/ui/fp_weapons.hpak` pack (Phase 10C).
//!
//! - Hand bones & weapon bones are 100% disjoint inside each weapon's 41..44-node `antr` skeleton.
//! - Pre-computes exact `Inv(GlobalBind)` per node from `cyborg\fp\fp` (for hand nodes) and from
//!   `weapons\<w>\fp\fp` (for weapon nodes) right at cook time.
//! - Applies Master Chief's authentic olive-green MJOLNIR armor color-change tint to `armor hands`.
//! - Splits every shader group into `<= 8`-bone PSP GE hardware-skinned subparts (`PackSkinnedVertex`).
//! - Includes all 10 Bungie `numbers_plate[0..9]` textures for the live 3D MA5B digital ammo counter!

use halo_tags::{
    anim::{extract_antr_nodes, extract_fp_weapon_anims},
    bitmap::DecodedBitmap,
    model::{ExtractedModel, ModelTriangle, ModelVertex},
    HaloMap, ShaderSurfaceKind,
};
use pack_format::fp_pack::{
    FpAnimClip, FpNode, FpPackHeader, FpPart, FpQuantPose, FpTexDesc, FpWeaponEntry,
    PackFpLitVert, FP_BLEND_ADDITIVE, FP_BLEND_ALPHA, FP_BLEND_OPAQUE, FP_FMT_CLUT8_SWZ,
    FP_FMT_RGB565, FP_FMT_RGBA4444, FP_NODE_ROLE_NEEDLE_MAX, FP_NODE_ROLE_NEEDLE_MIN,
    FP_NODE_ROLE_NONE, FP_NODE_ROLE_PR_ROD_LEFT, FP_NODE_ROLE_PR_ROD_RIGHT,
    FP_NODE_ROLE_PR_WING_LEFT, FP_NODE_ROLE_PR_WING_RIGHT, FP_PACK_MAGIC, FP_PACK_VERSION,
    FP_PART_FLAG_NORMALS, FP_POS_QUANT, FP_SPECIAL_AR_DIGIT_ONES, FP_SPECIAL_AR_DIGIT_TENS,
    FP_SPECIAL_EMISSIVE_CYAN, FP_SPECIAL_NONE,
};

pub struct CookedFpStats {
    pub pack_bytes: usize,
    pub weapon_count: usize,
    pub tex_count: usize,
    pub summary: Vec<(String, usize, usize, usize, usize)>, // (name, nodes, parts, tris, clips)
}

fn align16(buf: &mut Vec<u8>) {
    while buf.len() % 16 != 0 {
        buf.push(0);
    }
}

fn write_raw<T: Copy>(buf: &mut Vec<u8>, val: &T) {
    let bytes = unsafe {
        core::slice::from_raw_parts((val as *const T) as *const u8, core::mem::size_of::<T>())
    };
    buf.extend_from_slice(bytes);
}

fn qmul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn qconj(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

fn qnorm(q: [f32; 4]) -> [f32; 4] {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l > 1e-6 {
        [q[0] / l, q[1] / l, q[2] / l, q[3] / l]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

fn qrot(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let r = qmul(qmul(q, [v[0], v[1], v[2], 0.0]), qconj(q));
    [r[0], r[1], r[2]]
}

/// Compute global bind-pose `(rot, pos)` for every node of a Bungie `mode` (using Bungie conjugate quats!).
fn compute_mode_global_bind(model: &ExtractedModel) -> Vec<([f32; 4], [f32; 3])> {
    let n = model.nodes.len();
    let mut grot = vec![[0.0f32, 0.0, 0.0, 1.0]; n];
    let mut gpos = vec![[0.0f32; 3]; n];
    for i in 0..n {
        let nd = &model.nodes[i];
        // Bungie `mode` stores conjugate local quaternions (-x, -y, -z, w)!
        let lr = qnorm([-nd.rot[0], -nd.rot[1], -nd.rot[2], nd.rot[3]]);
        let lp = nd.pos;
        if nd.parent >= 0 && (nd.parent as usize) < i {
            let p = nd.parent as usize;
            grot[i] = qnorm(qmul(grot[p], lr));
            let rp = qrot(grot[p], lp);
            gpos[i] = [gpos[p][0] + rp[0], gpos[p][1] + rp[1], gpos[p][2] + rp[2]];
        } else {
            grot[i] = lr;
            gpos[i] = lp;
        }
    }
    (0..n).map(|i| (grot[i], gpos[i])).collect()
}

fn resample_rgba(src: &DecodedBitmap, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let sw = src.width as f32;
    let sh = src.height as f32;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let mut out = vec![0u8; dw * dh * 4];
    let sx = sw / dst_w as f32;
    let sy = sh / dst_h as f32;
    for y in 0..dh {
        let iy0 = ((y as f32 * sy).floor() as u32).min(src.height - 1);
        let iy1 = (((y + 1) as f32 * sy).ceil() as u32).max(iy0 + 1).min(src.height);
        for x in 0..dw {
            let ix0 = ((x as f32 * sx).floor() as u32).min(src.width - 1);
            let ix1 = (((x + 1) as f32 * sx).ceil() as u32).max(ix0 + 1).min(src.width);
            let mut acc = [0.0f32; 4];
            let mut cnt = 0.0f32;
            for py in iy0..iy1 {
                for px in ix0..ix1 {
                    let o = ((py * src.width + px) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += src.rgba[o + c] as f32;
                    }
                    cnt += 1.0;
                }
            }
            let inv = if cnt > 0.0 { 1.0 / cnt } else { 1.0 };
            let d = (y * dw + x) * 4;
            for c in 0..4 {
                out[d + c] = (acc[c] * inv).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

fn rgba_to_psm5650(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len() / 2);
    for px in rgba.chunks_exact(4) {
        let v = ((px[0] as u16) >> 3) | (((px[1] as u16) >> 2) << 5) | (((px[2] as u16) >> 3) << 11);
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn rgba_to_psm4444(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len() / 2);
    for px in rgba.chunks_exact(4) {
        let v = ((px[0] as u16) >> 4)
            | (((px[1] as u16) >> 4) << 4)
            | (((px[2] as u16) >> 4) << 8)
            | (((px[3] as u16) >> 4) << 12);
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

struct RemappedTri {
    verts: [ModelVertex; 3],
    tex_index: u16,
    blend: u8,
    special: u8,
}

/// Split triangles belonging to one `(tex_index, blend, special)` into `<= 8`-bone PSP GE clusters.
fn split_into_8bone_subparts(tris: &[&RemappedTri]) -> Vec<([u8; 8], u8, Vec<[ModelVertex; 3]>)> {
    let mut clusters: Vec<(Vec<u8>, Vec<[ModelVertex; 3]>)> = Vec::new();
    for t in tris {
        let mut needed: Vec<u8> = Vec::new();
        for v in &t.verts {
            if !needed.contains(&v.node0) {
                needed.push(v.node0);
            }
            if v.weight0 < 0.999 && !needed.contains(&v.node1) {
                needed.push(v.node1);
            }
        }
        let mut placed = false;
        for (bones, ctris) in &mut clusters {
            let extra = needed.iter().filter(|b| !bones.contains(b)).count();
            if bones.len() + extra <= 8 {
                for &b in &needed {
                    if !bones.contains(&b) {
                        bones.push(b);
                    }
                }
                ctris.push(t.verts);
                placed = true;
                break;
            }
        }
        if !placed {
            let mut b = needed;
            b.truncate(8);
            clusters.push((b, vec![t.verts]));
        }
    }
    clusters
        .into_iter()
        .map(|(bones, ctris)| {
            let mut map = [0u8; 8];
            for (i, &b) in bones.iter().take(8).enumerate() {
                map[i] = b;
            }
            (map, bones.len().min(8) as u8, ctris)
        })
        .collect()
}

pub fn cook_fp_weapons_pack(map: &HaloMap) -> Result<(Vec<u8>, CookedFpStats), String> {
    let hands_mode = map
        .extract_model("characters\\cyborg\\fp\\fp")
        .ok_or_else(|| "missing characters\\cyborg\\fp\\fp mode".to_string())?;
    let hands_bind = compute_mode_global_bind(&hands_mode);

    let mut out = vec![0u8; core::mem::size_of::<FpPackHeader>()];
    align16(&mut out);

    // Texture pool deduplicated by `(tag_key)`
    let mut textures: Vec<FpTexDesc> = Vec::new();
    let mut tex_keys: Vec<String> = Vec::new();

    fn add_tex(
        out: &mut Vec<u8>,
        textures: &mut Vec<FpTexDesc>,
        tex_keys: &mut Vec<String>,
        key: &str,
        rgba: &[u8],
        w: u32,
        h: u32,
        fallback_fmt: u16,
    ) -> u16 {
        if let Some(pos) = tex_keys.iter().position(|k| k == key) {
            return pos as u16;
        }
        align16(out);
        let off = out.len() as u32;
        if w >= 16 && h >= 8 && w.is_power_of_two() && h.is_power_of_two() {
            let (ct, _) = crate::texture::cook_texture_clut8(rgba, w, h, w as u16, h as u16);
            for &entry in &ct.palette_abgr {
                out.extend_from_slice(&entry.to_le_bytes());
            }
            out.extend_from_slice(&ct.swizzled_pixels);
            let idx = textures.len() as u16;
            textures.push(FpTexDesc {
                width: w as u16,
                height: h as u16,
                fmt: FP_FMT_CLUT8_SWZ,
                _pad: 0,
                data_off: off,
                data_len: (1024 + ct.swizzled_pixels.len()) as u32,
            });
            tex_keys.push(key.to_string());
            return idx;
        }
        let raw = if fallback_fmt == FP_FMT_RGB565 {
            rgba_to_psm5650(rgba)
        } else {
            rgba_to_psm4444(rgba)
        };
        out.extend_from_slice(&raw);
        let idx = textures.len() as u16;
        textures.push(FpTexDesc {
            width: w as u16,
            height: h as u16,
            fmt: fallback_fmt,
            _pad: 0,
            data_off: off,
            data_len: raw.len() as u32,
        });
        tex_keys.push(key.to_string());
        idx
    }

    // Cook Master Chief's FP hands textures once:
    // - `armor hands` (`256x256` swizzled CLUT8): iconic Master Chief MJOLNIR olive-green armor!
    // - `rubber hands` (`128x128` swizzled CLUT8): matte dark charcoal-slate tactical under-suit!
    let hands_bm = map
        .decode_bitmap_by_path("characters\\cyborg\\fp\\bitmaps\\cyborg hands", 0)
        .ok_or_else(|| "missing cyborg hands bitmap".to_string())?;
    let hands_rubber_tex = {
        let mut rgba = resample_rgba(&hands_bm, 128, 128);
        for px in rgba.chunks_exact_mut(4) {
            // Crisp charcoal-slate tactical glove sheen (matches Xbox Halo CE Chief gloves, never crushed black!)
            px[0] = ((px[0] as f32 * 1.38 + 20.0).min(255.0)) as u8;
            px[1] = ((px[1] as f32 * 1.42 + 22.0).min(255.0)) as u8;
            px[2] = ((px[2] as f32 * 1.52 + 26.0).min(255.0)) as u8;
            px[3] = 255;
        }
        add_tex(&mut out, &mut textures, &mut tex_keys, "hands_rubber", &rgba, 128, 128, FP_FMT_RGB565)
    };
    let hands_armor_tex = {
        let mut rgba = resample_rgba(&hands_bm, 256, 256);
        for px in rgba.chunks_exact_mut(4) {
            // Bungie color-change mask sits in alpha -> iconic Halo CE Chief olive-sage MJOLNIR armor!
            let m = px[3] as f32 / 255.0;
            let inv = 1.0 - m;
            let base_r = (px[0] as f32 * 1.32 + 16.0).min(255.0);
            let base_g = (px[1] as f32 * 1.36 + 18.0).min(255.0);
            let base_b = (px[2] as f32 * 1.42 + 20.0).min(255.0);
            let r_arm = (base_r * 0.72).min(255.0);
            let g_arm = (base_g * 0.92).min(255.0);
            let b_arm = (base_b * 0.54).min(255.0);
            px[0] = (r_arm * m + base_r * inv).min(255.0) as u8;
            px[1] = (g_arm * m + base_g * inv).min(255.0) as u8;
            px[2] = (b_arm * m + base_b * inv).min(255.0) as u8;
            px[3] = 255;
        }
        add_tex(&mut out, &mut textures, &mut tex_keys, "hands_armor", &rgba, 256, 256, FP_FMT_RGB565)
    };

    // Cook all 10 MA5B `numbers_plate[0..9]` luminous sky-cyan LED counter textures (`32x32` Psm4444).
    // IMPORTANT: Keep RGB un-premultiplied pure glowing cyan-white so `SrcAlpha + 1` additive never double-dims!
    let mut ar_digit_tex = [u16::MAX; 10];
    for d in 0..10usize {
        if let Some(dbm) = map.decode_bitmap_by_path("weapons\\assault rifle\\fp\\bitmaps\\numbers_plate", d) {
            let mut rgba = resample_rgba(&dbm, 32, 32);
            for px in rgba.chunks_exact_mut(4) {
                let luma = px[0].max(px[1]).max(px[2]) as f32;
                let a = (luma * 1.55).min(255.0) as u8;
                px[0] = 175;
                px[1] = 248;
                px[2] = 255;
                px[3] = a;
            }
            ar_digit_tex[d] = add_tex(&mut out, &mut textures, &mut tex_keys, &format!("ar_digit_{}", d), &rgba, 32, 32, FP_FMT_RGBA4444);
        }
    }

    // Cook real Bungie Xbox FP muzzle flash bitmaps (`64x64` Psm4444), cropping the exact centered
    // front-view starburst sprite rectangle from each Bungie sprite-plate `bitm` tag!
    let mut muzzle_flash_tex = [u16::MAX; 4];
    let muzzle_specs: [(usize, &str, &str, [f32; 4], [f32; 3]); 4] = [
        // flash h ar fp seq[6]: centered front-view golden-white starburst
        (0, "muzzle_ar", "effects\\particles\\flash\\bitmaps\\flash h ar fp", [0.531, 0.797, 0.562, 0.836], [1.15, 1.05, 0.85]),
        // flash h pistol seq[7]: centered front-view starburst
        (1, "muzzle_pistol", "effects\\particles\\flash\\bitmaps\\flash h pistol", [0.547, 0.781, 0.562, 0.797], [1.15, 1.05, 0.88]),
        // flash c generic muzzle seq[3]: centered front-view plasma starburst
        (2, "muzzle_pr", "effects\\particles\\energy\\bitmaps\\flash c generic muzzle", [0.656, 0.984, 0.656, 0.977], [0.45, 0.95, 1.35]),
        (3, "muzzle_pp", "effects\\particles\\energy\\bitmaps\\flash c generic muzzle", [0.656, 0.984, 0.656, 0.977], [0.45, 1.35, 0.65]),
    ];
    for (mi, key, bpath, uv, tint) in muzzle_specs {
        if let Some(mbm) = map.decode_bitmap_by_path(bpath, 0) {
            let bw = mbm.width as f32;
            let bh = mbm.height as f32;
            let mut rgba = vec![0u8; 64 * 64 * 4];
            for y in 0..64usize {
                let v = uv[2] + (y as f32 + 0.5) / 64.0 * (uv[3] - uv[2]);
                let sy = ((v * bh) as usize).min(mbm.height.saturating_sub(1) as usize);
                for x in 0..64usize {
                    let u = uv[0] + (x as f32 + 0.5) / 64.0 * (uv[1] - uv[0]);
                    let sx = ((u * bw) as usize).min(mbm.width.saturating_sub(1) as usize);
                    let si = (sy * mbm.width as usize + sx) * 4;
                    let di = (y * 64 + x) * 4;
                    rgba[di..di + 4].copy_from_slice(&mbm.rgba[si..si + 4]);
                }
            }
            for y in 0..64usize {
                for x in 0..64usize {
                    let i = (y * 64 + x) * 4;
                    let dx = (x as f32 + 0.5) / 32.0 - 1.0;
                    let dy = (y as f32 + 0.5) / 32.0 - 1.0;
                    let r2 = dx * dx + dy * dy;
                    let edge_fade = (1.0 - ((r2 - 0.55).max(0.0) / 0.45)).clamp(0.0, 1.0);
                    let r = rgba[i] as f32 * tint[0];
                    let g = rgba[i + 1] as f32 * tint[1];
                    let b = rgba[i + 2] as f32 * tint[2];
                    let luma = (r.max(g).max(b) * edge_fade).min(255.0);
                    let boost = if luma > 4.0 { (255.0 / luma.max(64.0)).min(2.2) } else { 0.0 };
                    rgba[i] = (r * boost).min(255.0) as u8;
                    rgba[i + 1] = (g * boost).min(255.0) as u8;
                    rgba[i + 2] = (b * boost).min(255.0) as u8;
                    rgba[i + 3] = (luma * 1.15).min(255.0) as u8;
                }
            }
            muzzle_flash_tex[mi] = add_tex(&mut out, &mut textures, &mut tex_keys, key, &rgba, 64, 64, FP_FMT_RGBA4444);
        }
    }

    // Cook all 8 iconic Halo CE FP weapons + CTF Flag pole (`wid=8`) + Oddball Skull (`wid=9`) merged with Master Chief's hands!
    let specs: [(u8, &str, &str); 10] = [
        (0, "AssaultRifle", "weapons\\assault rifle\\fp\\fp"),
        (1, "Pistol", "weapons\\pistol\\fp\\fp"),
        (2, "PlasmaRifle", "weapons\\plasma rifle\\fp\\fp"),
        (3, "PlasmaPistol", "weapons\\plasma pistol\\fp\\fp"),
        (4, "SniperRifle", "weapons\\sniper rifle\\fp\\fp"),
        (5, "Needler", "weapons\\needler\\fp\\fp"),
        (6, "RocketLauncher", "weapons\\rocket launcher\\fp\\fp"),
        (7, "Shotgun", "weapons\\shotgun\\fp\\fp"),
        (8, "Flag", "weapons\\flag\\fp\\fp"),
        (9, "Oddball", "weapons\\ball\\fp\\fp"),
    ];

    let mut weapon_entries: Vec<FpWeaponEntry> = Vec::new();
    let mut summary = Vec::new();

    for (wid, wlabel, wpath) in specs {
        let Some(wmode) = map.extract_model(wpath) else {
            continue;
        };
        let antr_nodes = extract_antr_nodes(map, wpath);
        if antr_nodes.is_empty() {
            continue;
        }
        let wbind = compute_mode_global_bind(&wmode);

        // Map `hands_mode` node indices and `wmode` node indices into unified `antr_nodes` by exact name!
        let mut hands_to_antr = vec![0u8; hands_mode.nodes.len()];
        for (hi, hnd) in hands_mode.nodes.iter().enumerate() {
            if let Some(ai) = antr_nodes.iter().position(|an| an.name.eq_ignore_ascii_case(&hnd.name)) {
                hands_to_antr[hi] = ai as u8;
            }
        }
        let mut weap_to_antr = vec![0u8; wmode.nodes.len()];
        for (wi, wnd) in wmode.nodes.iter().enumerate() {
            if let Some(ai) = antr_nodes.iter().position(|an| an.name.eq_ignore_ascii_case(&wnd.name)) {
                weap_to_antr[wi] = ai as u8;
            }
        }

        // Build unified `FpNode` table with exact pre-computed `Inv(GlobalBind)`!
        let mut fp_nodes_vec: Vec<FpNode> = Vec::with_capacity(antr_nodes.len());
        for (ai, an) in antr_nodes.iter().enumerate() {
            let (is_weapon, (brot, bpos)) = if let Some(wi) = wmode.nodes.iter().position(|n| n.name.eq_ignore_ascii_case(&an.name)) {
                (1u8, wbind[wi])
            } else if let Some(hi) = hands_mode.nodes.iter().position(|n| n.name.eq_ignore_ascii_case(&an.name)) {
                (0u8, hands_bind[hi])
            } else {
                (0u8, ([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0]))
            };
            let inv_rot = qconj(brot);
            let neg_p = qrot(inv_rot, [-bpos[0], -bpos[1], -bpos[2]]);
            let nlow = an.name.to_ascii_lowercase();
            let role = if wid == 5 && nlow.contains("needle") {
                // Parse Bungie `frame needle01..needle16` & `frame eneedle13` -> role 1..=16!
                let digits: String = nlow.chars().filter(|c| c.is_ascii_digit()).collect();
                digits
                    .parse::<u8>()
                    .ok()
                    .filter(|&v| v >= FP_NODE_ROLE_NEEDLE_MIN && v <= FP_NODE_ROLE_NEEDLE_MAX)
                    .unwrap_or(FP_NODE_ROLE_NONE)
            } else if wid == 2 && nlow.contains("wing_left") {
                FP_NODE_ROLE_PR_WING_LEFT
            } else if wid == 2 && nlow.contains("wing_right") {
                FP_NODE_ROLE_PR_WING_RIGHT
            } else if wid == 2 && nlow.contains("rod_left") {
                FP_NODE_ROLE_PR_ROD_LEFT
            } else if wid == 2 && nlow.contains("rod_right") {
                FP_NODE_ROLE_PR_ROD_RIGHT
            } else {
                FP_NODE_ROLE_NONE
            };
            fp_nodes_vec.push(FpNode {
                parent: an.parent,
                is_weapon,
                role,
                inv_bind_rot: inv_rot,
                inv_bind_pos: neg_p,
            });
            let _ = ai;
        }

        // Cook textures for each weapon shader (primary hero body -> 256x256 swizzled CLUT8, secondary -> 128x128)
        let mut w_shader_meta: Vec<(u16, u8, u8)> = Vec::with_capacity(wmode.shaders.len());
        let mut ar_num_seen = 0usize;
        let mut hero_256_used = false;
        for (si, sh) in wmode.shaders.iter().enumerate() {
            let low = sh.path.to_ascii_lowercase();
            // MA5B Assault Rifle live 3D digital ammo number quads (`sh=4` tens, `sh=5` ones!)
            if wid == 0 && low.contains("numbers") {
                let spec = if ar_num_seen == 0 { FP_SPECIAL_AR_DIGIT_TENS } else { FP_SPECIAL_AR_DIGIT_ONES };
                ar_num_seen += 1;
                let tidx = if ar_digit_tex[0] != u16::MAX { ar_digit_tex[0] } else { 0 };
                w_shader_meta.push((tidx, FP_BLEND_ADDITIVE, spec));
                continue;
            }
            let (mut tw, mut th, fmt, blend, special) = if low.contains("compass") || low.contains("ar data") || low.contains("icons") {
                (64u32, 64u32, FP_FMT_RGBA4444, FP_BLEND_ADDITIVE, FP_SPECIAL_EMISSIVE_CYAN)
            } else if low.contains("display") || low.contains("gauge") || low.contains("screen") {
                (64u32, 64u32, FP_FMT_RGB565, FP_BLEND_OPAQUE, FP_SPECIAL_EMISSIVE_CYAN)
            } else if low.contains("luminous") {
                (64u32, 64u32, FP_FMT_RGB565, FP_BLEND_OPAQUE, FP_SPECIAL_EMISSIVE_CYAN)
            } else {
                let bl = match sh.surface_kind {
                    ShaderSurfaceKind::Additive => FP_BLEND_ADDITIVE,
                    ShaderSurfaceKind::AlphaBlend => FP_BLEND_ALPHA,
                    _ => FP_BLEND_OPAQUE,
                };
                (
                    128u32,
                    128u32,
                    if bl == FP_BLEND_OPAQUE { FP_FMT_RGB565 } else { FP_FMT_RGBA4444 },
                    bl,
                    FP_SPECIAL_NONE,
                )
            };

            let bm_opt = if low.contains("compass") {
                map.decode_bitmap_by_path("weapons\\assault rifle\\fp\\bitmaps\\compass_plate", 0)
            } else if low.contains("ar data") || low.contains("icons") || (wid == 0 && low.contains("display")) {
                map.decode_bitmap_by_path("weapons\\assault rifle\\fp\\bitmaps\\display_fp", 0)
            } else {
                sh.bitmap.clone()
            };

            let tidx = if let Some(bm) = bm_opt {
                if !hero_256_used
                    && special == FP_SPECIAL_NONE
                    && blend == FP_BLEND_OPAQUE
                    && (bm.width >= 256 || bm.height >= 256)
                    && !low.contains("grip")
                    && !low.contains("clip")
                    && !low.contains("ammo")
                    && !low.contains("rubber")
                    && !low.contains("sight")
                {
                    tw = 256;
                    th = 256;
                    hero_256_used = true;
                }
                let mut rgba = resample_rgba(&bm, tw, th);
                // Enhance gunmetal / metallic sheen slightly so weapons pop like Xbox Halo CE (not crushed dark!)
                if wid == 0 && (low.contains("gun") || low.contains("grip")) {
                    let boost = if low.contains("gun") { 1.32f32 } else { 1.10f32 };
                    for px in rgba.chunks_exact_mut(4) {
                        px[0] = ((px[0] as f32 * boost).min(255.0)) as u8;
                        px[1] = ((px[1] as f32 * boost).min(255.0)) as u8;
                        px[2] = ((px[2] as f32 * boost * 1.04).min(255.0)) as u8;
                        px[3] = 255;
                    }
                } else if wid == 1 && low.contains("silver") {
                    for px in rgba.chunks_exact_mut(4) {
                        px[0] = ((px[0] as f32 * 1.38).min(255.0)) as u8;
                        px[1] = ((px[1] as f32 * 1.38).min(255.0)) as u8;
                        px[2] = ((px[2] as f32 * 1.44).min(255.0)) as u8;
                        px[3] = 255;
                    }
                } else if wid == 8 {
                    // Authentic Halo CE brushed silver-steel CTF flagpole metallic finish
                    for px in rgba.chunks_exact_mut(4) {
                        px[0] = ((px[0] as f32 * 1.35 + 14.0).min(255.0)) as u8;
                        px[1] = ((px[1] as f32 * 1.36 + 15.0).min(255.0)) as u8;
                        px[2] = ((px[2] as f32 * 1.42 + 18.0).min(255.0)) as u8;
                        px[3] = 255;
                    }
                } else if wid == 9 {
                    // Iconic Halo CE Oddball bone-ivory skull sheen
                    for px in rgba.chunks_exact_mut(4) {
                        px[0] = ((px[0] as f32 * 1.28 + 18.0).min(255.0)) as u8;
                        px[1] = ((px[1] as f32 * 1.24 + 16.0).min(255.0)) as u8;
                        px[2] = ((px[2] as f32 * 1.15 + 12.0).min(255.0)) as u8;
                        px[3] = 255;
                    }
                } else if wid == 2 && (low.contains("gun") || low.contains("dull")) {
                    // Iconic Covenant Plasma Rifle cobalt-blue metal sheen
                    for px in rgba.chunks_exact_mut(4) {
                        px[0] = ((px[0] as f32 * 0.95).min(255.0)) as u8;
                        px[1] = ((px[1] as f32 * 1.05).min(255.0)) as u8;
                        px[2] = ((px[2] as f32 * 1.45).min(255.0)) as u8;
                        px[3] = 255;
                    }
                } else if blend == FP_BLEND_ADDITIVE {
                    for px in rgba.chunks_exact_mut(4) {
                        let luma = px[0].max(px[1]).max(px[2]) as f32;
                        px[0] = 155;
                        px[1] = 240;
                        px[2] = 255;
                        px[3] = (luma * 1.45).min(255.0) as u8;
                    }
                } else if wid == 5 && (low.contains("luminous") || low.contains("core")) {
                    // Iconic Halo CE glowing pink-magenta Covenant Needler crystal spikes!
                    for px in rgba.chunks_exact_mut(4) {
                        let lum = (px[0] as f32 * 0.30 + px[1] as f32 * 0.59 + px[2] as f32 * 0.11).max(90.0);
                        px[0] = ((lum * 1.55 + 40.0).min(255.0)) as u8;
                        px[1] = ((lum * 0.45 + 15.0).min(255.0)) as u8;
                        px[2] = ((lum * 1.65 + 45.0).min(255.0)) as u8;
                        px[3] = 255;
                    }
                } else if special == FP_SPECIAL_EMISSIVE_CYAN {
                    for px in rgba.chunks_exact_mut(4) {
                        px[0] = ((px[0] as f32 * 1.25).min(255.0)) as u8;
                        px[1] = ((px[1] as f32 * 1.45).min(255.0)) as u8;
                        px[2] = ((px[2] as f32 * 1.55).min(255.0)) as u8;
                        px[3] = 255;
                    }
                }
                add_tex(&mut out, &mut textures, &mut tex_keys, &format!("w{}_sh{}_{}", wid, si, sh.path), &rgba, tw, th, fmt)
            } else {
                hands_rubber_tex
            };
            w_shader_meta.push((tidx, blend, special));
        }

        // Merge remapped triangles: Hands first, then Weapon!
        let mut all_tris: Vec<RemappedTri> = Vec::with_capacity(hands_mode.triangles.len() + wmode.triangles.len());
        let mut remap_tri = |tri: &ModelTriangle, node_map: &[u8], tex_index: u16, blend: u8, special: u8| {
            let mut vs = tri.verts;
            for v in &mut vs {
                v.node0 = node_map.get(v.node0 as usize).copied().unwrap_or(0);
                v.node1 = node_map.get(v.node1 as usize).copied().unwrap_or(v.node0);
            }
            all_tris.push(RemappedTri { verts: vs, tex_index, blend, special });
        };

        for tri in &hands_mode.triangles {
            let tex = if tri.shader_index == 1 { hands_armor_tex } else { hands_rubber_tex };
            remap_tri(tri, &hands_to_antr, tex, FP_BLEND_OPAQUE, FP_SPECIAL_NONE);
        }
        for tri in &wmode.triangles {
            let (tex, blend, spec) = w_shader_meta
                .get(tri.shader_index)
                .copied()
                .unwrap_or((hands_rubber_tex, FP_BLEND_OPAQUE, FP_SPECIAL_NONE));
            remap_tri(tri, &weap_to_antr, tex, blend, spec);
        }

        // Compute tight quantization box `(center, scale)` across ALL merged bind vertices
        let mut bmin = [f32::INFINITY; 3];
        let mut bmax = [f32::NEG_INFINITY; 3];
        for t in &all_tris {
            for v in &t.verts {
                for a in 0..3 {
                    bmin[a] = bmin[a].min(v.pos[a]);
                    bmax[a] = bmax[a].max(v.pos[a]);
                }
            }
        }
        let center = [
            0.5 * (bmin[0] + bmax[0]),
            0.5 * (bmin[1] + bmax[1]),
            0.5 * (bmin[2] + bmax[2]),
        ];
        // Uniform unit scale (`>= 1.0`, `[1.0, 1.0, 1.0]` for all 7 weapons) preserves exact unit-length
        // orthonormal normals through PSP GE hardware bone skinning & `Model` transform with 0.09 mm precision!
        let max_s = (0.5 * (bmax[0] - bmin[0]))
            .max(0.5 * (bmax[1] - bmin[1]))
            .max(0.5 * (bmax[2] - bmin[2]))
            .max(1.0);
        let scale = [max_s, max_s, max_s];

        // Group triangles by `(tex_index, blend, special)` (opaque first, additive/numbers last!)
        let mut groups: Vec<(u16, u8, u8)> = Vec::new();
        for t in &all_tris {
            let k = (t.tex_index, t.blend, t.special);
            if !groups.contains(&k) {
                groups.push(k);
            }
        }
        groups.sort_by_key(|&(_, blend, spec)| (blend, spec));

        let mut parts_vec: Vec<FpPart> = Vec::new();
        let mut total_tris = 0usize;

        for (tex_index, blend, special) in groups {
            let gtris: Vec<&RemappedTri> = all_tris
                .iter()
                .filter(|t| t.tex_index == tex_index && t.blend == blend && t.special == special)
                .collect();
            let subparts = split_into_8bone_subparts(&gtris);
            for (bone_map, bone_count, ctris) in subparts {
                let mut verts: Vec<PackFpLitVert> = Vec::with_capacity(ctris.len() * 3);
                for tri_v in &ctris {
                    // Fallback outward face normal (Halo front faces are CW -> `cross(e2, e1)` points outward!)
                    let e1 = [
                        tri_v[1].pos[0] - tri_v[0].pos[0],
                        tri_v[1].pos[1] - tri_v[0].pos[1],
                        tri_v[1].pos[2] - tri_v[0].pos[2],
                    ];
                    let e2 = [
                        tri_v[2].pos[0] - tri_v[0].pos[0],
                        tri_v[2].pos[1] - tri_v[0].pos[1],
                        tri_v[2].pos[2] - tri_v[0].pos[2],
                    ];
                    let fnx = e2[1] * e1[2] - e2[2] * e1[1];
                    let fny = e2[2] * e1[0] - e2[0] * e1[2];
                    let fnz = e2[0] * e1[1] - e2[1] * e1[0];
                    let fnl = (fnx * fnx + fny * fny + fnz * fnz).sqrt().max(1e-6);
                    let fnorm = [fnx / fnl, fny / fnl, fnz / fnl];

                    let du = crate::non_negative_uv_shift(
                        [tri_v[0].uv[0], tri_v[1].uv[0], tri_v[2].uv[0]],
                        15.9,
                        8.0,
                    );
                    let dv = crate::non_negative_uv_shift(
                        [tri_v[0].uv[1], tri_v[1].uv[1], tri_v[2].uv[1]],
                        15.9,
                        8.0,
                    );
                    for v in tri_v {
                        let mut weights = [0u8; 8];
                        let s0 = bone_map[..bone_count as usize].iter().position(|&b| b == v.node0).unwrap_or(0);
                        let s1 = bone_map[..bone_count as usize].iter().position(|&b| b == v.node1).unwrap_or(s0);
                        let w0 = (v.weight0.clamp(0.0, 1.0) * 128.0).round() as u8;
                        let w1 = 128u8.saturating_sub(w0);
                        if s0 == s1 || w1 == 0 {
                            weights[s0] = 128;
                        } else {
                            weights[s0] = w0;
                            weights[s1] = w1;
                        }
                        // Use Bungie's artist-authored per-vertex normal from `.mode`, falling back to outward face normal!
                        let nlen = (v.normal[0] * v.normal[0] + v.normal[1] * v.normal[1] + v.normal[2] * v.normal[2]).sqrt();
                        let n = if nlen > 0.1 {
                            [v.normal[0] / nlen, v.normal[1] / nlen, v.normal[2] / nlen]
                        } else {
                            fnorm
                        };
                        let qnx = (n[0] * 127.0).round().clamp(-127.0, 127.0) as i8;
                        let qny = (n[1] * 127.0).round().clamp(-127.0, 127.0) as i8;
                        let qnz = (n[2] * 127.0).round().clamp(-127.0, 127.0) as i8;
                        // Subtle neutral material base color (`0xFFFF` white -> hardware GE lights drive all shading & tint!)
                        let color565: u16 = 0xFFFF;
                        let qx = (((v.pos[0] - center[0]) / scale[0]).clamp(-1.0, 1.0) * 32767.0).round() as i16;
                        let qy = (((v.pos[1] - center[1]) / scale[1]).clamp(-1.0, 1.0) * 32767.0).round() as i16;
                        let qz = (((v.pos[2] - center[2]) / scale[2]).clamp(-1.0, 1.0) * 32767.0).round() as i16;
                        // Match unsigned PSP GE `TEXTURE_16BIT` with `sceGuTexScale(16.0, 16.0)`: keep in `[0..15.99]`!
                        let qu = ((v.uv[0] - du).clamp(0.0, 15.99) * 2048.0).round().clamp(0.0, 32767.0) as i16;
                        let qv = ((v.uv[1] - dv).clamp(0.0, 15.99) * 2048.0).round().clamp(0.0, 32767.0) as i16;
                        verts.push(PackFpLitVert {
                            weights,
                            u: qu,
                            v: qv,
                            color: color565,
                            nx: qnx,
                            ny: qny,
                            nz: qnz,
                            _pad: 0,
                            x: qx,
                            y: qy,
                            z: qz,
                        });
                    }
                }
                total_tris += verts.len() / 3;
                align16(&mut out);
                let voff = out.len() as u32;
                for sv in &verts {
                    write_raw(&mut out, sv);
                }
                parts_vec.push(FpPart {
                    tex_index,
                    blend,
                    special,
                    bone_count,
                    _pad: [0, FP_PART_FLAG_NORMALS, 0],
                    bone_map,
                    vert_off: voff,
                    vert_count: verts.len() as u32,
                });
            }
        }

        // Write nodes table
        align16(&mut out);
        let nodes_off = out.len() as u32;
        for nd in &fp_nodes_vec {
            write_raw(&mut out, nd);
        }

        // Write parts table
        align16(&mut out);
        let parts_off = out.len() as u32;
        for pt in &parts_vec {
            write_raw(&mut out, pt);
        }

        // Extract and write all real Bungie `antr` clips for this weapon!
        let extracted_clips = extract_fp_weapon_anims(map, wpath, antr_nodes.len());
        let mut clips_vec: Vec<FpAnimClip> = Vec::with_capacity(extracted_clips.len());
        for ec in &extracted_clips {
            let ncnt_c = fp_nodes_vec.len();
            let fcnt_c = ec.frame_count;
            let qpos = |p: [f32; 3]| -> [i16; 3] {
                [
                    (p[0] * FP_POS_QUANT).round().clamp(-32767.0, 32767.0) as i16,
                    (p[1] * FP_POS_QUANT).round().clamp(-32767.0, 32767.0) as i16,
                    (p[2] * FP_POS_QUANT).round().clamp(-32767.0, 32767.0) as i16,
                ]
            };
            // Frame 0 serves as the static base pose for all unchanged channels!
            let mut base_poses: Vec<FpQuantPose> = Vec::with_capacity(ncnt_c);
            for n in 0..ncnt_c {
                let p0 = &ec.poses[n];
                base_poses.push(FpQuantPose { rot: p0.rot, pos: qpos(p0.pos) });
            }
            // Detect which node channels actually vary across frames (typically ~20% of channels!)
            let mut rot_mask: u64 = 0;
            let mut pos_mask: u64 = 0;
            for f in 1..fcnt_c {
                for n in 0..ncnt_c.min(64) {
                    let pf = &ec.poses[f * ncnt_c + n];
                    if pf.rot != base_poses[n].rot {
                        rot_mask |= 1u64 << n;
                    }
                    let qp = qpos(pf.pos);
                    if qp != base_poses[n].pos {
                        pos_mask |= 1u64 << n;
                    }
                }
            }
            let frame_stride_i16 = (rot_mask.count_ones() * 4 + pos_mask.count_ones() * 3) as u16;
            align16(&mut out);
            let base_pose_off = out.len() as u32;
            for bp in &base_poses {
                write_raw(&mut out, bp);
            }
            align16(&mut out);
            let frame_data_off = out.len() as u32;
            if frame_stride_i16 > 0 {
                for f in 0..fcnt_c {
                    for n in 0..ncnt_c.min(64) {
                        if (rot_mask & (1u64 << n)) != 0 {
                            let r = ec.poses[f * ncnt_c + n].rot;
                            for c in r {
                                out.extend_from_slice(&c.to_le_bytes());
                            }
                        }
                    }
                    for n in 0..ncnt_c.min(64) {
                        if (pos_mask & (1u64 << n)) != 0 {
                            let qp = qpos(ec.poses[f * ncnt_c + n].pos);
                            for c in qp {
                                out.extend_from_slice(&c.to_le_bytes());
                            }
                        }
                    }
                }
            }
            clips_vec.push(FpAnimClip {
                kind: ec.clip_kind,
                looping: if ec.looping { 1 } else { 0 },
                fps: ec.fps,
                _pad: 0,
                frame_count: fcnt_c as u16,
                orig_frames: ec.orig_frames,
                rot_mask,
                pos_mask,
                base_pose_off,
                frame_data_off,
                frame_stride_i16,
                _pad2: 0,
            });
        }
        align16(&mut out);
        let clips_off = out.len() as u32;
        for cl in &clips_vec {
            write_raw(&mut out, cl);
        }

        // Find `frame gun` node & exact barrel tip in `frame gun` local Halo space (`+X` forward!)
        let gun_wi = wmode
            .nodes
            .iter()
            .position(|n| n.name.eq_ignore_ascii_case("frame gun"))
            .unwrap_or(0);
        let gun_node = weap_to_antr.get(gun_wi).copied().unwrap_or(0);
        let (grot, gpos) = wbind.get(gun_wi).copied().unwrap_or(([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0]));
        let ginv = qconj(grot);
        let mut max_lx = f32::NEG_INFINITY;
        let mut locals: Vec<[f32; 3]> = Vec::new();
        for tri in &wmode.triangles {
            for v in &tri.verts {
                let lp = qrot(ginv, [v.pos[0] - gpos[0], v.pos[1] - gpos[1], v.pos[2] - gpos[2]]);
                if lp[0] > max_lx {
                    max_lx = lp[0];
                }
                locals.push(lp);
            }
        }
        let mut sum = [0.0f32; 3];
        let mut cnt = 0.0f32;
        for lp in &locals {
            if lp[0] >= max_lx - 0.025 {
                sum[0] += lp[0];
                sum[1] += lp[1];
                sum[2] += lp[2];
                cnt += 1.0;
            }
        }
        let muzzle_local_pos = if cnt > 0.0 {
            [sum[0] / cnt + 0.025, sum[1] / cnt, sum[2] / cnt]
        } else {
            [0.35, 0.0, 0.05]
        };

        weapon_entries.push(FpWeaponEntry {
            weapon_id: wid,
            node_count: fp_nodes_vec.len() as u8,
            part_count: parts_vec.len() as u16,
            clip_count: clips_vec.len() as u16,
            gun_node,
            _pad: 0,
            center,
            scale,
            muzzle_local_pos,
            nodes_off,
            parts_off,
            clips_off,
        });
        summary.push((
            wlabel.to_string(),
            fp_nodes_vec.len(),
            parts_vec.len(),
            total_tris,
            clips_vec.len(),
        ));
    }

    // Write textures table + weapons table
    align16(&mut out);
    let tex_off = out.len() as u32;
    for td in &textures {
        write_raw(&mut out, td);
    }
    align16(&mut out);
    let weapons_off = out.len() as u32;
    for we in &weapon_entries {
        write_raw(&mut out, we);
    }

    let hdr = FpPackHeader {
        magic: FP_PACK_MAGIC,
        version: FP_PACK_VERSION,
        weapon_count: weapon_entries.len() as u32,
        weapons_off,
        tex_count: textures.len() as u32,
        tex_off,
        ar_digit_tex,
        muzzle_flash_tex,
    };
    let hdr_bytes = unsafe {
        core::slice::from_raw_parts(
            (&hdr as *const FpPackHeader) as *const u8,
            core::mem::size_of::<FpPackHeader>(),
        )
    };
    out[..hdr_bytes.len()].copy_from_slice(hdr_bytes);

    let stats = CookedFpStats {
        pack_bytes: out.len(),
        weapon_count: weapon_entries.len(),
        tex_count: textures.len(),
        summary,
    };
    Ok((out, stats))
}
