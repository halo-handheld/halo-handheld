//! Steps 2.7, 3.1, 3.3: Cooks weapon, projectile, and character models into `shared.hpak`.
//! - First-person weapons: 128 px swizzled 8-bit CLUT8 textures.
//! - Characters (Elite, Grunt, Marine): lowest LOD, 64 px swizzled 4-bit CLUT4 textures,
//!   split into parts using at most 8 bones per draw (PSP GE hardware skinning limit).
use crate::map_shader_preset;
use crate::texture::{cook_texture_clut4, cook_texture_clut8};
use halo_tags::{
    model::{ExtractedModel, ModelTriangle},
    HaloMap,
};
use pack_format::{
    quantize_pos, rgb_to_psp5650, ModelId, PackBoneNode, PackModel, PackModelPart,
    PackModelTexture, PackVertex, SharedPackHeader, SHARED_MAGIC, SHARED_VERSION,
};
use std::collections::BTreeMap;

pub const MAX_GE_BONES_PER_PART: usize = 8;

/// Split a list of triangles into sub-parts such that each part references at most `max_bones` unique bones (Step 3.3).
/// Preserves every triangle with 0 lost triangles.
pub fn split_tris_by_max_bones<'a>(
    tris: &'a [&'a ModelTriangle],
    max_bones: usize,
) -> Vec<(Vec<u8>, Vec<&'a ModelTriangle>)> {
    let mut parts: Vec<(Vec<u8>, Vec<&'a ModelTriangle>)> = Vec::new();
    for &tri in tris {
        // Collect unique bones referenced by this triangle (up to 6)
        let mut tri_bones = Vec::with_capacity(6);
        for v in &tri.verts {
            if !tri_bones.contains(&v.node0) {
                tri_bones.push(v.node0);
            }
            if v.weight0 < 0.99 && !tri_bones.contains(&v.node1) {
                tri_bones.push(v.node1);
            }
        }
        // Try placing into an existing part whose bone set union stays <= max_bones
        let mut placed = false;
        for (bones, list) in &mut parts {
            let extra = tri_bones.iter().filter(|b| !bones.contains(b)).count();
            if bones.len() + extra <= max_bones {
                for &b in &tri_bones {
                    if !bones.contains(&b) {
                        bones.push(b);
                    }
                }
                list.push(tri);
                placed = true;
                break;
            }
        }
        if !placed {
            tri_bones.truncate(max_bones);
            parts.push((tri_bones, vec![tri]));
        }
    }
    parts
}

#[derive(Clone, Debug)]
pub struct SharedCookStats {
    pub model_count: usize,
    pub texture_count: usize,
    pub texture_vram_bytes: usize,
    pub pack_bytes: usize,
    pub model_summary: Vec<(String, usize, usize)>, // (name, parts, tris)
}

fn align16(buf: &mut Vec<u8>) {
    while buf.len() % 16 != 0 {
        buf.push(0);
    }
}

struct CookedSharedTex {
    width: u16,
    height: u16,
    bpp: u8,
    preset: u8,
    palette_bytes: Vec<u8>,
    pixel_bytes: Vec<u8>,
}

/// Cook the mission's shared models (`shared.hpak`) from `map`.
pub fn cook_shared_pack(map: &HaloMap) -> (Vec<u8>, SharedCookStats) {
    let specs: &[(ModelId, &str, bool)] = &[
        (ModelId::AssaultRifleFp, "weapons\\assault rifle\\fp\\fp", true),
        (ModelId::PistolFp, "weapons\\pistol\\fp\\fp", true),
        (ModelId::FragGrenade, "weapons\\frag grenade\\frag grenade", false),
        (ModelId::Elite, "characters\\elite\\elite", false),
        (ModelId::Grunt, "characters\\grunt\\grunt", false),
        (ModelId::Marine, "characters\\marine_armored\\marine_armored", false),
    ];

    let mut extracted: Vec<(ModelId, bool, ExtractedModel)> = Vec::new();
    for &(id, path, is_fp_weapon) in specs {
        if let Some(m) = map.extract_model(path) {
            if !m.triangles.is_empty() {
                extracted.push((id, is_fp_weapon, m));
            }
        }
    }

    let mut textures: Vec<CookedSharedTex> = Vec::new();
    let mut model_tex_maps: Vec<Vec<u16>> = Vec::new();

    for &(_id, is_fp_weapon, ref m) in &extracted {
        let mut s_to_t = vec![u16::MAX; m.shaders.len()];
        for (si, sh) in m.shaders.iter().enumerate() {
            if let Some(bm) = &sh.bitmap {
                if bm.width > 0 && bm.height > 0 && !bm.rgba.is_empty() {
                    let preset = map_shader_preset(sh.surface_kind) as u8;
                    let tex_idx = textures.len() as u16;
                    if is_fp_weapon {
                        // PLAN.md & Step 2.7: First-person weapons = 128 px, 8-bit palette
                        let (ct, _) = cook_texture_clut8(&bm.rgba, bm.width, bm.height, 128, 128);
                        textures.push(CookedSharedTex {
                            width: ct.width,
                            height: ct.height,
                            bpp: 8,
                            preset,
                            palette_bytes: bytemuck::cast_slice(&ct.palette_abgr).to_vec(),
                            pixel_bytes: ct.swizzled_pixels,
                        });
                    } else {
                        // PLAN.md & Step 3.1: Characters & projectiles = 64 px, 4-bit palette!
                        let ct4 = cook_texture_clut4(&bm.rgba, bm.width, bm.height, 64, 64);
                        textures.push(CookedSharedTex {
                            width: ct4.width,
                            height: ct4.height,
                            bpp: 4,
                            preset,
                            palette_bytes: bytemuck::cast_slice(&ct4.palette_abgr).to_vec(),
                            pixel_bytes: ct4.swizzled_pixels,
                        });
                    }
                    s_to_t[si] = tex_idx;
                }
            }
        }
        model_tex_maps.push(s_to_t);
    }

    let mut buf = Vec::with_capacity(512 * 1024);
    buf.resize(std::mem::size_of::<SharedPackHeader>(), 0);
    align16(&mut buf);

    let models_offset = buf.len() as u32;
    let mut pack_models = vec![PackModel::default(); extracted.len()];
    buf.resize(buf.len() + pack_models.len() * std::mem::size_of::<PackModel>(), 0);
    align16(&mut buf);

    let textures_offset = if textures.is_empty() { 0 } else { buf.len() as u32 };
    let mut pack_textures = vec![PackModelTexture::default(); textures.len()];
    buf.resize(buf.len() + pack_textures.len() * std::mem::size_of::<PackModelTexture>(), 0);
    align16(&mut buf);

    let mut texture_vram_bytes = 0usize;
    for (ti, tx) in textures.iter().enumerate() {
        align16(&mut buf);
        let palette_offset = buf.len() as u32;
        buf.extend_from_slice(&tx.palette_bytes);
        align16(&mut buf);
        let pixels_offset = buf.len() as u32;
        buf.extend_from_slice(&tx.pixel_bytes);
        texture_vram_bytes += tx.pixel_bytes.len();
        pack_textures[ti] = PackModelTexture {
            width: tx.width,
            height: tx.height,
            palette_offset,
            pixels_offset,
            pixel_bytes: tx.pixel_bytes.len() as u32,
            bpp: tx.bpp,
            preset: tx.preset,
            _pad: [0; 14],
        };
    }

    let mut model_summary = Vec::new();
    for (mi, (id, _is_fp, m)) in extracted.iter().enumerate() {
        // Compute quantization bounding box for the whole model
        let mut mn = [f32::INFINITY; 3];
        let mut mx = [f32::NEG_INFINITY; 3];
        for t in &m.triangles {
            for v in &t.verts {
                for k in 0..3 {
                    if v.pos[k] < mn[k] { mn[k] = v.pos[k]; }
                    if v.pos[k] > mx[k] { mx[k] = v.pos[k]; }
                }
            }
        }
        let center = [(mn[0] + mx[0]) * 0.5, (mn[1] + mx[1]) * 0.5, (mn[2] + mx[2]) * 0.5];
        let scale = [
            ((mx[0] - mn[0]) * 0.5).max(1e-4),
            ((mx[1] - mn[1]) * 0.5).max(1e-4),
            ((mx[2] - mn[2]) * 0.5).max(1e-4),
        ];

        // Emit skeleton nodes
        align16(&mut buf);
        let nodes_offset = buf.len() as u32;
        for n in &m.nodes {
            let pn = PackBoneNode {
                parent: n.parent,
                _pad: 0,
                pos: n.pos,
                rot: n.rot,
            };
            buf.extend_from_slice(bytemuck::bytes_of(&pn));
        }

        // Vertex-cluster dense FP weapon models (> 1,000 tris) to ~700 tris for PSP 480x272 screen
        let filtered_tris: Vec<ModelTriangle> = if m.triangles.len() > 260 {
            let extent = scale[0].max(scale[1]).max(scale[2]);
            let grid_res = if *_is_fp { 16.0 } else { 9.0 };
            let inv = grid_res / extent.max(1e-4);
            m.triangles
                .iter()
                .filter(|t| {
                    let q = |p: [f32; 3]| ((p[0]*inv).round() as i32, (p[1]*inv).round() as i32, (p[2]*inv).round() as i32);
                    let a = q(t.verts[0].pos);
                    let b = q(t.verts[1].pos);
                    let c = q(t.verts[2].pos);
                    a != b && b != c && a != c
                })
                .cloned()
                .collect()
        } else {
            m.triangles.clone()
        };

        // Group triangles by shader, then split each shader group by <= 8 bones (Step 3.3!)
        let mut by_shader: BTreeMap<usize, Vec<&ModelTriangle>> = BTreeMap::new();
        for t in &filtered_tris {
            by_shader.entry(t.shader_index).or_default().push(t);
        }

        let mut parts = Vec::new();
        for (sh_idx, tris) in by_shader {
            let tex_idx = model_tex_maps[mi].get(sh_idx).copied().unwrap_or(u16::MAX);
            let preset = m
                .shaders
                .get(sh_idx)
                .map(|s| map_shader_preset(s.surface_kind) as u8)
                .unwrap_or(0);
            let split = split_tris_by_max_bones(&tris, MAX_GE_BONES_PER_PART);
            for (bones_vec, part_tris) in split {
                align16(&mut buf);
                let v_off = buf.len() as u32;
                for t in &part_tris {
                    // Simple directional shading baked into vertex color so models read crisply on PSP
                    let e1 = [
                        t.verts[1].pos[0] - t.verts[0].pos[0],
                        t.verts[1].pos[1] - t.verts[0].pos[1],
                        t.verts[1].pos[2] - t.verts[0].pos[2],
                    ];
                    let e2 = [
                        t.verts[2].pos[0] - t.verts[0].pos[0],
                        t.verts[2].pos[1] - t.verts[0].pos[1],
                        t.verts[2].pos[2] - t.verts[0].pos[2],
                    ];
                    let nx = e1[1] * e2[2] - e1[2] * e2[1];
                    let ny = e1[2] * e2[0] - e1[0] * e2[2];
                    let nz = e1[0] * e2[1] - e1[1] * e2[0];
                    let nl = (nx * nx + ny * ny + nz * nz).sqrt();
                    let shade = if nl > 1e-6 {
                        let d = ((nx / nl) * 0.35 + (ny / nl) * 0.25 + (nz / nl) * 0.90).clamp(-1.0, 1.0);
                        (0.62 + 0.38 * (d * 0.5 + 0.5)) * 255.0
                    } else {
                        220.0
                    } as u8;
                    let col565 = rgb_to_psp5650(shade, shade, shade);

                    for v in &t.verts {
                        let q = quantize_pos(v.pos, center, scale);
                        let u = (v.uv[0].clamp(-31.9, 31.9) * 1024.0) as i16;
                        let vv = (v.uv[1].clamp(-31.9, 31.9) * 1024.0) as i16;
                        let pv = PackVertex {
                            u,
                            v: vv,
                            color565: col565,
                            x: q[0],
                            y: q[1],
                            z: q[2],
                        };
                        buf.extend_from_slice(bytemuck::bytes_of(&pv));
                    }
                }
                let mut bones_arr = [0u8; 8];
                for (bi, &b) in bones_vec.iter().take(8).enumerate() {
                    bones_arr[bi] = b;
                }
                parts.push(PackModelPart {
                    texture_index: tex_idx,
                    preset,
                    bone_count: bones_vec.len().min(8) as u8,
                    bones: bones_arr,
                    vertices_offset: v_off,
                    vertex_count: (part_tris.len() * 3) as u32,
                    _pad: [0; 3],
                });
            }
        }

        align16(&mut buf);
        let parts_offset = buf.len() as u32;
        buf.extend_from_slice(bytemuck::cast_slice(&parts));

        pack_models[mi] = PackModel {
            model_id: *id as u32,
            part_count: parts.len() as u32,
            parts_offset,
            node_count: m.nodes.len() as u32,
            nodes_offset,
            total_triangles: filtered_tris.len() as u32,
            center,
            scale,
            uv_scale: m.uv_scale,
            _pad: [0; 2],
        };
        model_summary.push((m.path.clone(), parts.len(), filtered_tris.len()));
    }

    let hdr = SharedPackHeader {
        magic: SHARED_MAGIC,
        version: SHARED_VERSION,
        model_count: pack_models.len() as u32,
        models_offset,
        texture_count: pack_textures.len() as u32,
        textures_offset,
        _pad: [0; 2],
    };
    buf[..std::mem::size_of::<SharedPackHeader>()].copy_from_slice(bytemuck::bytes_of(&hdr));
    if !pack_models.is_empty() {
        let b = bytemuck::cast_slice(&pack_models);
        buf[models_offset as usize..models_offset as usize + b.len()].copy_from_slice(b);
    }
    if !pack_textures.is_empty() {
        let b = bytemuck::cast_slice(&pack_textures);
        buf[textures_offset as usize..textures_offset as usize + b.len()].copy_from_slice(b);
    }

    let stats = SharedCookStats {
        model_count: pack_models.len(),
        texture_count: pack_textures.len(),
        texture_vram_bytes,
        pack_bytes: buf.len(),
        model_summary,
    };
    (buf, stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use halo_tags::model::ModelVertex;

    #[test]
    fn step_3_3_bone_split_caps_at_8_bones_and_loses_0_triangles() {
        // Create 20 triangles referencing 18 distinct bones
        let mut tris = Vec::new();
        for i in 0..20u8 {
            let b0 = i % 18;
            let b1 = (i + 1) % 18;
            let v = ModelVertex { pos: [0.0; 3], uv: [0.0; 2], node0: b0, node1: b1, weight0: 0.5 };
            tris.push(ModelTriangle { verts: [v, v, v], shader_index: 0 });
        }
        let refs: Vec<&ModelTriangle> = tris.iter().collect();
        let parts = split_tris_by_max_bones(&refs, MAX_GE_BONES_PER_PART);
        assert!(parts.len() >= 3);
        let mut total = 0;
        for (bones, list) in &parts {
            assert!(bones.len() <= 8, "part exceeded 8 bones: {}", bones.len());
            total += list.len();
        }
        assert_eq!(total, tris.len(), "triangles lost during bone split");
    }
}
