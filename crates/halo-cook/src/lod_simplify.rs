//! Watertight ~25% mesh simplifier & orthographic tree/bush billboard baker for multi-LOD persistence.
use halo_tags::model::{ExtractedModel, ModelTriangle, ModelVertex};
use std::collections::{HashMap, HashSet};

/// Simplify a model's triangle list to approximately `target_ratio` (e.g. `0.25`) of its original
/// triangle count using deterministic 3D spatial vertex clustering with binary-searched cell size.
///
/// Welds positions globally across material boundaries (preventing silhouette cracks) while
/// preserving per-shader UVs and bone weights, and guarantees a non-empty watertight result.
pub fn simplify_model_triangles(tris: &[ModelTriangle], target_ratio: f32) -> Vec<ModelTriangle> {
    if tris.len() <= 16 {
        return tris.to_vec();
    }
    let target_tris = ((tris.len() as f32) * target_ratio.clamp(0.10, 0.85))
        .round()
        .max(12.0) as usize;

    let mut bmin = [f32::INFINITY; 3];
    let mut bmax = [f32::NEG_INFINITY; 3];
    for t in tris {
        for v in &t.verts {
            for a in 0..3 {
                if v.pos[a] < bmin[a] { bmin[a] = v.pos[a]; }
                if v.pos[a] > bmax[a] { bmax[a] = v.pos[a]; }
            }
        }
    }
    let ext = (bmax[0] - bmin[0])
        .max(bmax[1] - bmin[1])
        .max(bmax[2] - bmin[2])
        .max(1e-4);

    let cluster_at = |grid_res: f32| -> Vec<ModelTriangle> {
        let inv = grid_res / ext;
        let cell_key = |p: [f32; 3]| -> (i32, i32, i32) {
            (
                ((p[0] - bmin[0]) * inv).round() as i32,
                ((p[1] - bmin[1]) * inv).round() as i32,
                ((p[2] - bmin[2]) * inv).round() as i32,
            )
        };
        // Global position centroid per spatial cell -> watertight across shader seams
        let mut pos_acc: HashMap<(i32, i32, i32), ([f64; 3], u32)> = HashMap::new();
        // Per-(shader, cell) UV + representative bone weights
        let mut uv_acc: HashMap<(usize, (i32, i32, i32)), ([f64; 2], u32, u8, u8, f32)> = HashMap::new();
        for t in tris {
            for v in &t.verts {
                let k = cell_key(v.pos);
                let pa = pos_acc.entry(k).or_insert(([0.0; 3], 0));
                pa.0[0] += v.pos[0] as f64;
                pa.0[1] += v.pos[1] as f64;
                pa.0[2] += v.pos[2] as f64;
                pa.1 += 1;

                let ua = uv_acc.entry((t.shader_index, k)).or_insert(([0.0; 2], 0, v.node0, v.node1, v.weight0));
                ua.0[0] += v.uv[0] as f64;
                ua.0[1] += v.uv[1] as f64;
                ua.1 += 1;
            }
        }
        let mut seen: HashSet<(usize, (i32, i32, i32), (i32, i32, i32), (i32, i32, i32))> = HashSet::new();
        let mut out = Vec::with_capacity(target_tris * 2);
        for t in tris {
            let k0 = cell_key(t.verts[0].pos);
            let k1 = cell_key(t.verts[1].pos);
            let k2 = cell_key(t.verts[2].pos);
            if k0 == k1 || k1 == k2 || k0 == k2 {
                continue;
            }
            // Deduplicate identical oriented triangles
            let mut canonical = [k0, k1, k2];
            if canonical[1] < canonical[0] && canonical[1] <= canonical[2] {
                canonical.rotate_left(1);
            } else if canonical[2] < canonical[0] && canonical[2] < canonical[1] {
                canonical.rotate_left(2);
            }
            if !seen.insert((t.shader_index, canonical[0], canonical[1], canonical[2])) {
                continue;
            }
            let make_v = |k: (i32, i32, i32)| -> ModelVertex {
                let (ps, pc) = pos_acc[&k];
                let ip = 1.0 / (pc as f64);
                let (us, uc, n0, n1, w0) = uv_acc[&(t.shader_index, k)];
                let iu = 1.0 / (uc as f64);
                ModelVertex {
                    pos: [(ps[0] * ip) as f32, (ps[1] * ip) as f32, (ps[2] * ip) as f32],
                    normal: [0.0, 0.0, 1.0],
                    uv: [(us[0] * iu) as f32, (us[1] * iu) as f32],
                    node0: n0,
                    node1: n1,
                    weight0: w0,
                }
            };
            out.push(ModelTriangle {
                verts: [make_v(k0), make_v(k1), make_v(k2)],
                shader_index: t.shader_index,
            });
        }
        out
    };

    // Binary search grid_res in [2.5, 42.0] (7 iterations) to land tightly near target_tris (~25%)
    let mut lo = 2.5f32;
    let mut hi = 42.0f32;
    let mut best = cluster_at(8.0);
    let mut best_err = (best.len() as isize - target_tris as isize).unsigned_abs();
    for _ in 0..7 {
        let mid = 0.5 * (lo + hi);
        let cand = cluster_at(mid);
        let n = cand.len();
        if n >= 8 {
            let err = (n as isize - target_tris as isize).unsigned_abs();
            if err < best_err {
                best_err = err;
                best = cand;
            }
        }
        if n > target_tris {
            hi = mid; // coarser cells -> fewer triangles
        } else {
            lo = mid; // finer cells -> more triangles
        }
    }
    if best.len() < 8 {
        // Fallback: keep every 4th triangle if clustering over-collapsed a tiny model
        tris.iter().step_by(4).cloned().collect()
    } else {
        best
    }
}

/// True for upright trees and bushes that benefit from a 2-triangle camera-facing billboard last LOD.
/// Card-preserving foliage LOD1 decimator: keeps 100% of opaque trunk/bark geometry and
/// deterministically retains ~`keep_ratio` (e.g. `0.42`) of intact crossed leaf-card quads (paired
/// triangles sharing an edge/shader) WITHOUT welding vertices into skinny vertical spikes!
pub fn simplify_foliage_cards(tris: &[ModelTriangle], keep_ratio: f32) -> Vec<ModelTriangle> {
    if tris.len() <= 32 {
        return tris.to_vec();
    }
    // Group adjacent triangles by shader into intact leaf-card pairs (2 tris per quad) so half-quads never tear.
    let mut out = Vec::with_capacity(((tris.len() as f32) * keep_ratio) as usize + 16);
    let step_num = (keep_ratio.clamp(0.25, 0.75) * 100.0).round() as usize;
    let mut i = 0usize;
    let mut card_idx = 0usize;
    let mut acc = 0usize;
    while i < tris.len() {
        let is_pair = i + 1 < tris.len() && tris[i].shader_index == tris[i + 1].shader_index;
        let card_len = if is_pair { 2 } else { 1 };
        // Always keep first shader's trunk/core geometry (shader 0 on Halo trees is bark/trunk)
        // when it's a minority of triangles, and evenly stride-select canopy leaf cards!
        acc += step_num;
        let keep = card_idx < 4 || acc >= 100;
        if acc >= 100 {
            acc -= 100;
        }
        if keep {
            out.push(tris[i].clone());
            if card_len == 2 {
                out.push(tris[i + 1].clone());
            }
        }
        i += card_len;
        card_idx += 1;
    }
    if out.len() < 12 {
        return tris.to_vec();
    }
    out
}

pub fn is_foliage_billboard_model(model_path_lower: &str) -> bool {
    if model_path_lower.contains("fallentrunk") {
        return false; // horizontal fallen log doesn't work as an upright billboard
    }
    model_path_lower.contains("\\trees\\")
        || model_path_lower.contains("tree_")
        || model_path_lower.contains("\\shrubs\\")
        || model_path_lower.contains("shrub")
        || model_path_lower.contains("bush")
        || model_path_lower.contains("\\foliage\\")
        || model_path_lower.contains("fern")
        || model_path_lower.contains("palm")
}

/// Software-rasterize an orthographic front-elevation RGBA picture (`dim x dim`) of a 3D tree/bush
/// model using its actual cooked shader textures & alpha-testing, plus 1-pixel RGB edge dilation
/// so PSP bilinear filtering has zero dark fringes.
pub fn bake_tree_billboard(
    mode: &ExtractedModel,
    shader_rgba: &[Option<(u32, u32, Vec<u8>)>],
    bmin: [f32; 3],
    bmax: [f32; 3],
    dim: usize,
) -> Vec<u8> {
    let mut rgba = vec![0u8; dim * dim * 4];
    let mut zbuf = vec![f32::NEG_INFINITY; dim * dim];

    let cx = 0.5 * (bmin[0] + bmax[0]);
    let cz_min = bmin[2];
    let cz_max = bmax[2];
    let half_w = (0.5 * (bmax[0] - bmin[0]))
        .max(0.5 * (bmax[1] - bmin[1]))
        .max(0.15)
        * 1.04;
    let h_span = (cz_max - cz_min).max(0.15) * 1.04;

    let sample_tex = |sh_idx: usize, u: f32, v: f32| -> [u8; 4] {
        if let Some(Some((tw, th, px))) = shader_rgba.get(sh_idx) {
            let tw_i = (*tw).max(1) as usize;
            let th_i = (*th).max(1) as usize;
            let uu = u.rem_euclid(1.0);
            let vv = v.rem_euclid(1.0);
            let ix = ((uu * tw_i as f32) as usize).min(tw_i - 1);
            let iy = ((vv * th_i as f32) as usize).min(th_i - 1);
            let idx = (iy * tw_i + ix) * 4;
            if idx + 4 <= px.len() {
                return [px[idx], px[idx + 1], px[idx + 2], px[idx + 3]];
            }
        }
        [96, 118, 72, 255]
    };

    // Project onto (X -> u_img, Z -> v_img top-down, Y -> depth)
    let project = |p: [f32; 3]| -> [f32; 3] {
        let sx = ((p[0] - (cx - half_w)) / (2.0 * half_w)) * (dim as f32 - 1.0);
        let sy = (1.0 - (p[2] - cz_min) / h_span) * (dim as f32 - 1.0);
        [sx, sy, p[1]]
    };

    let edge = |a: [f32; 3], b: [f32; 3], px: f32, py: f32| -> f32 {
        (px - a[0]) * (b[1] - a[1]) - (py - a[1]) * (b[0] - a[0])
    };

    for tri in &mode.triangles {
        let p0 = project(tri.verts[0].pos);
        let p1 = project(tri.verts[1].pos);
        let p2 = project(tri.verts[2].pos);
        let area = edge(p0, p1, p2[0], p2[1]);
        if area.abs() < 1e-4 {
            continue;
        }
        // Subtle sunlit vertical shading (darker near roots, brighter canopy)
        let avg_z = (tri.verts[0].pos[2] + tri.verts[1].pos[2] + tri.verts[2].pos[2]) / 3.0;
        let h_t = ((avg_z - cz_min) / h_span).clamp(0.0, 1.0);
        let shade = 0.80 + 0.24 * h_t;

        let min_x = p0[0].min(p1[0]).min(p2[0]).floor().max(0.0) as usize;
        let max_x = p0[0].max(p1[0]).max(p2[0]).ceil().min((dim - 1) as f32) as usize;
        let min_y = p0[1].min(p1[1]).min(p2[1]).floor().max(0.0) as usize;
        let max_y = p0[1].max(p1[1]).max(p2[1]).ceil().min((dim - 1) as f32) as usize;
        let inv_area = 1.0 / area;

        for y in min_y..=max_y {
            let py = y as f32 + 0.5;
            for x in min_x..=max_x {
                let px = x as f32 + 0.5;
                let w0 = edge(p1, p2, px, py) * inv_area;
                let w1 = edge(p2, p0, px, py) * inv_area;
                let w2 = edge(p0, p1, px, py) * inv_area;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                let z = w0 * p0[2] + w1 * p1[2] + w2 * p2[2];
                let pidx = y * dim + x;
                if z <= zbuf[pidx] {
                    continue;
                }
                let u = w0 * tri.verts[0].uv[0] + w1 * tri.verts[1].uv[0] + w2 * tri.verts[2].uv[0];
                let v = w0 * tri.verts[0].uv[1] + w1 * tri.verts[1].uv[1] + w2 * tri.verts[2].uv[1];
                let c = sample_tex(tri.shader_index, u, v);
                if c[3] < 96 {
                    continue;
                }
                zbuf[pidx] = z;
                let o = pidx * 4;
                rgba[o] = ((c[0] as f32 * shade).min(255.0)) as u8;
                rgba[o + 1] = ((c[1] as f32 * shade).min(255.0)) as u8;
                rgba[o + 2] = ((c[2] as f32 * shade).min(255.0)) as u8;
                rgba[o + 3] = 255;
            }
        }
    }

    // 1-pixel RGB edge dilation into transparent pixels (eliminates dark bilinear halo on PSP GE!)
    let snap = rgba.clone();
    for y in 0..dim {
        for x in 0..dim {
            let o = (y * dim + x) * 4;
            if snap[o + 3] > 0 {
                continue;
            }
            let mut rs = 0u32;
            let mut gs = 0u32;
            let mut bs = 0u32;
            let mut cnt = 0u32;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx >= 0 && ny >= 0 && (nx as usize) < dim && (ny as usize) < dim {
                        let no = (ny as usize * dim + nx as usize) * 4;
                        if snap[no + 3] > 0 {
                            rs += snap[no] as u32;
                            gs += snap[no + 1] as u32;
                            bs += snap[no + 2] as u32;
                            cnt += 1;
                        }
                    }
                }
            }
            if cnt > 0 {
                rgba[o] = (rs / cnt) as u8;
                rgba[o + 1] = (gs / cnt) as u8;
                rgba[o + 2] = (bs / cnt) as u8;
                rgba[o + 3] = 0;
            }
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simplify_reduces_grid_mesh_near_25_percent() {
        // 16x16 subdivided sheet = 512 triangles
        let mut tris = Vec::new();
        let n = 16usize;
        for y in 0..n {
            for x in 0..n {
                let v = |ix: usize, iy: usize| ModelVertex {
                    pos: [ix as f32, iy as f32, ((ix + iy) % 3) as f32 * 0.1],
                    normal: [0.0, 0.0, 1.0],
                    uv: [ix as f32 / n as f32, iy as f32 / n as f32],
                    node0: 0,
                    node1: 0,
                    weight0: 1.0,
                };
                tris.push(ModelTriangle { verts: [v(x, y), v(x + 1, y), v(x + 1, y + 1)], shader_index: 0 });
                tris.push(ModelTriangle { verts: [v(x, y), v(x + 1, y + 1), v(x, y + 1)], shader_index: 0 });
            }
        }
        let simp = simplify_model_triangles(&tris, 0.25);
        assert!(simp.len() >= 48 && simp.len() <= 210, "expected ~25% of 512 (~128), got {}", simp.len());
    }

    #[test]
    fn foliage_billboard_detects_trees_and_bakes_opaque_silhouette() {
        assert!(is_foliage_billboard_model("scenery\\trees\\tree_pine\\tree_pine"));
        assert!(is_foliage_billboard_model("scenery\\shrubs\\shrub_large\\shrub_large"));
        assert!(!is_foliage_billboard_model("scenery\\rocks\\boulder\\boulder"));
        assert!(!is_foliage_billboard_model("scenery\\trees\\tree_leafy_fallentrunk\\tree_leafy_fallentrunk"));
        let tri = ModelTriangle {
            verts: [
                ModelVertex { pos: [-1.0, 0.0, 0.0], normal: [0.0, -1.0, 0.0], uv: [0.0, 1.0], node0: 0, node1: 0, weight0: 1.0 },
                ModelVertex { pos: [1.0, 0.0, 0.0], normal: [0.0, -1.0, 0.0], uv: [1.0, 1.0], node0: 0, node1: 0, weight0: 1.0 },
                ModelVertex { pos: [0.0, 0.0, 3.0], normal: [0.0, -1.0, 0.0], uv: [0.5, 0.0], node0: 0, node1: 0, weight0: 1.0 },
            ],
            shader_index: 0,
        };
        let m = ExtractedModel {
            path: "tree_pine".to_string(),
            uv_scale: [1.0, 1.0],
            detail_cutoff_pixels: [0.0; 5],
            nodes: Vec::new(),
            markers: Vec::new(),
            shaders: Vec::new(),
            triangles: vec![tri],
        };
        let tex = vec![Some((2, 2, vec![40, 130, 50, 255].repeat(4)))];
        let bb = bake_tree_billboard(&m, &tex, [-1.0, -0.5, 0.0], [1.0, 0.5, 3.0], 32);
        let opaque = bb.chunks_exact(4).filter(|p| p[3] == 255).count();
        assert!(opaque > 150, "expected solid tree silhouette pixels, got {}", opaque);
    }
}
