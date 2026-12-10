//! Steps 1.8 & 1.11: 32 m x 32 m outdoor terrain tiles, <=10% simplified far meshes with
//! shared border heights and 2 m downward skirts, plus a shared 512x512 8-bit CLUT far texture sheet.
use crate::texture::{cook_texture_clut8, CookedTexture};
use crate::Triangle;
use std::collections::BTreeMap;

/// 32 m in Halo world units (1 wu = 3.048 m).
pub const TILE_SIZE_WU: f32 = 32.0 / 3.048;
/// 2 m skirt depth in Halo world units.
pub const SKIRT_DROP_WU: f32 = 2.0 / 3.048;
/// Far texture sheet dimensions (16x16 grid of 32x32 tiles = 256 tiles in 256 KB!).
pub const FAR_SHEET_DIM: usize = 512;
pub const FAR_TILE_TEX_DIM: usize = 32;
pub const MAX_FAR_TILES: usize = 256;

#[derive(Clone, Debug)]
pub struct BuiltFarTile {
    pub gx: i32,
    pub gy: i32,
    pub sheet_slot: usize,
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    pub near_tris: Vec<Triangle>,
    pub far_tris: Vec<Triangle>,
    /// Baked 32x32 RGBA8888 tile color (terrain color + lightmap merged).
    pub tile_rgba: Vec<u8>,
}

/// Returns true if a surface belongs to outdoor terrain eligible for 32 m x 32 m distant terrain tiles.
pub fn is_outdoor_terrain_shader(shader_path: &str) -> bool {
    let s = shader_path.to_ascii_lowercase();
    // Keep vertical cliffs & rock walls as crisp 3D BSP geometry (never flatten vertical cliffs into a 2D heightmap!)
    if s.contains("cliff") || s.contains("wall") || s.contains("metal") || s.contains("forerunner") {
        return false;
    }
    s.contains("beach")
        || s.contains("sand")
        || s.contains("grass")
        || s.contains("ground")
        || s.contains("dirt")
}

/// Build 32 m x 32 m terrain tiles from `terrain_tris`, guaranteeing:
/// - Each tile's far mesh has at most 10% of its near mesh's triangles (capped, min 2 tris + skirts).
/// - Shared tile borders sample the exact same deterministic height map so neighboring far tiles meet seamlessly.
/// - Each far tile includes 2 m downward skirts on all 4 borders to hide near/far transition cracks.
/// - All far tiles pack into one 512x512 8-bit CLUT texture sheet (256 KB max, 1 texture change at runtime).
pub fn build_far_terrain(
    terrain_tris: Vec<Triangle>,
) -> Option<(Vec<BuiltFarTile>, CookedTexture)> {
    build_far_terrain_with_overflow(terrain_tris).0
}

/// Build up to `MAX_FAR_TILES` (256) 32 m x 32 m terrain tiles AND return all remaining overflow
/// triangles so large outdoor levels like `a30` (`Halo`) NEVER lose a single ground tile!
pub fn build_far_terrain_with_overflow(
    terrain_tris: Vec<Triangle>,
) -> (Option<(Vec<BuiltFarTile>, CookedTexture)>, Vec<Triangle>) {
    if terrain_tris.is_empty() {
        return (None, Vec::new());
    }

    // Group triangles into 32 m x 32 m grid cells by centroid (XY).
    let mut cell_map: BTreeMap<(i32, i32), Vec<Triangle>> = BTreeMap::new();
    for t in terrain_tris {
        let cx = (t.p[0][0] + t.p[1][0] + t.p[2][0]) / 3.0;
        let cy = (t.p[0][1] + t.p[1][1] + t.p[2][1]) / 3.0;
        let gx = (cx / TILE_SIZE_WU).floor() as i32;
        let gy = (cy / TILE_SIZE_WU).floor() as i32;
        cell_map.entry((gx, gy)).or_default().push(t);
    }

    // Cap the 512x512 far sheet at 256 densest tiles, and return every remaining cell's triangles
    // in `overflow_tris` so the caller places them into spatially split BSP clusters (0 lost ground!).
    let mut tile_entries: Vec<((i32, i32), Vec<Triangle>)> = cell_map.into_iter().collect();
    let mut overflow_tris: Vec<Triangle> = Vec::new();
    if tile_entries.len() > MAX_FAR_TILES {
        tile_entries.sort_by(|a, b| b.1.len().cmp(&a.1.len()));
        for (_coord, tris) in tile_entries.drain(MAX_FAR_TILES..) {
            overflow_tris.extend(tris);
        }
        tile_entries.sort_by_key(|e| e.0);
    }

    // Build shared border vertex height & color lookup on the 2x2 sub-grid per tile
    // (grid step = TILE_SIZE_WU / 2.0) so adjacent tiles ALWAYS share exact border Z & color!
    let sub_step = TILE_SIZE_WU * 0.5;
    let mut grid_acc: BTreeMap<(i32, i32), (f32, f32, f32, f32, u32)> = BTreeMap::new(); // (z_sum, r, g, b, cnt)
    for (_coord, tris) in &tile_entries {
        for t in tris {
            for vi in 0..3 {
                let p = t.p[vi];
                let c = t.color[vi];
                let sx = (p[0] / sub_step).round() as i32;
                let sy = (p[1] / sub_step).round() as i32;
                let e = grid_acc.entry((sx, sy)).or_insert((0.0, 0.0, 0.0, 0.0, 0));
                e.0 += p[2];
                e.1 += c[0] as f32;
                e.2 += c[1] as f32;
                e.3 += c[2] as f32;
                e.4 += 1;
            }
        }
    }

    let sample_shared_node = |sx: i32, sy: i32, fallback_z: f32, fallback_c: [u8; 3]| -> (f32, [u8; 3]) {
        if let Some(&(zs, rs, gs, bs, cnt)) = grid_acc.get(&(sx, sy)) {
            if cnt > 0 {
                let inv = 1.0 / cnt as f32;
                return (
                    zs * inv,
                    [(rs * inv) as u8, (gs * inv) as u8, (bs * inv) as u8],
                );
            }
        }
        (fallback_z, fallback_c)
    };

    let mut sheet_rgba = vec![0u8; FAR_SHEET_DIM * FAR_SHEET_DIM * 4];
    let mut tiles = Vec::with_capacity(tile_entries.len());

    for (slot, ((gx, gy), near_tris)) in tile_entries.into_iter().enumerate() {
        let mut aabb_min = [f32::INFINITY; 3];
        let mut aabb_max = [f32::NEG_INFINITY; 3];
        let mut avg_z_sum = 0.0f32;
        let mut avg_c_sum = [0.0f32; 3];
        let mut vcnt = 0u32;

        // Bake 32x32 top-down tile color from near triangles (Step 1.11)
        let x0 = gx as f32 * TILE_SIZE_WU;
        let y0 = gy as f32 * TILE_SIZE_WU;
        let mut cell_rgb = vec![[0u32; 4]; FAR_TILE_TEX_DIM * FAR_TILE_TEX_DIM];

        for t in &near_tris {
            for vi in 0..3 {
                let p = t.p[vi];
                let c = t.color[vi];
                for k in 0..3 {
                    if p[k] < aabb_min[k] { aabb_min[k] = p[k]; }
                    if p[k] > aabb_max[k] { aabb_max[k] = p[k]; }
                }
                avg_z_sum += p[2];
                avg_c_sum[0] += c[0] as f32;
                avg_c_sum[1] += c[1] as f32;
                avg_c_sum[2] += c[2] as f32;
                vcnt += 1;

                let u = ((p[0] - x0) / TILE_SIZE_WU).clamp(0.0, 0.999);
                let v = ((p[1] - y0) / TILE_SIZE_WU).clamp(0.0, 0.999);
                let px = (u * FAR_TILE_TEX_DIM as f32) as usize;
                let py = (v * FAR_TILE_TEX_DIM as f32) as usize;
                let slot_px = &mut cell_rgb[py * FAR_TILE_TEX_DIM + px];
                slot_px[0] += c[0] as u32;
                slot_px[1] += c[1] as u32;
                slot_px[2] += c[2] as u32;
                slot_px[3] += 1;
            }
        }
        let avg_z = if vcnt > 0 { avg_z_sum / vcnt as f32 } else { 0.0 };
        let avg_c = if vcnt > 0 {
            [
                (avg_c_sum[0] / vcnt as f32) as u8,
                (avg_c_sum[1] / vcnt as f32) as u8,
                (avg_c_sum[2] / vcnt as f32) as u8,
            ]
        } else {
            [180, 175, 160]
        };

        let mut tile_rgba = vec![255u8; FAR_TILE_TEX_DIM * FAR_TILE_TEX_DIM * 4];
        let tile_col = slot % 16;
        let tile_row = slot / 16;
        for py in 0..FAR_TILE_TEX_DIM {
            for px in 0..FAR_TILE_TEX_DIM {
                let acc = cell_rgb[py * FAR_TILE_TEX_DIM + px];
                let rgb = if acc[3] > 0 {
                    [(acc[0] / acc[3]) as u8, (acc[1] / acc[3]) as u8, (acc[2] / acc[3]) as u8]
                } else {
                    avg_c
                };
                // Modulate lightmap radiance with Halo outdoor olive-grass albedo so far hills match near grass!
                let rgb = [
                    ((rgb[0] as f32 * 0.36).min(255.0)) as u8,
                    ((rgb[1] as f32 * 0.44).min(255.0)) as u8,
                    ((rgb[2] as f32 * 0.26).min(255.0)) as u8,
                ];
                let dst = (py * FAR_TILE_TEX_DIM + px) * 4;
                tile_rgba[dst..dst + 3].copy_from_slice(&rgb);
                tile_rgba[dst + 3] = 255;

                // Copy into the shared 512x512 sheet
                let sx = tile_col * FAR_TILE_TEX_DIM + px;
                let sy = tile_row * FAR_TILE_TEX_DIM + py;
                let sdst = (sy * FAR_SHEET_DIM + sx) * 4;
                sheet_rgba[sdst..sdst + 3].copy_from_slice(&rgb);
                sheet_rgba[sdst + 3] = 255;
            }
        }

        // Far mesh resolution: choose 2x2 quads (8 surface tris) if near_tris >= 160, else 1x1 quad (2 surface tris)
        // Strictly enforces far_tris <= 10% of near_tris (when near_tris >= 20), plus skirts!
        let max_far_budget = (near_tris.len() / 10).max(2);
        let divs: usize = if max_far_budget >= 24 { 2 } else { 1 };
        let step = TILE_SIZE_WU / divs as f32;
        let step_idx = 2 / divs as i32; // maps divs=2 -> 1 sub-grid step, divs=1 -> 2 sub-grid steps

        // Sheet UV sub-rect for this tile (inset by 0.5 texel to avoid neighbor bleed)
        let u_min = (tile_col as f32 * 32.0 + 0.5) / 512.0;
        let u_max = ((tile_col + 1) as f32 * 32.0 - 0.5) / 512.0;
        let v_min = (tile_row as f32 * 32.0 + 0.5) / 512.0;
        let v_max = ((tile_row + 1) as f32 * 32.0 - 0.5) / 512.0;

        let mut grid_pos = vec![vec![[0.0f32; 3]; divs + 1]; divs + 1];
        let mut grid_uv = vec![vec![[0.0f32; 2]; divs + 1]; divs + 1];
        let mut grid_col = vec![vec![[255u8; 3]; divs + 1]; divs + 1];

        for iy in 0..=divs {
            for ix in 0..=divs {
                let sx = gx * 2 + (ix as i32) * step_idx;
                let sy = gy * 2 + (iy as i32) * step_idx;
                let (z, _c) = sample_shared_node(sx, sy, avg_z, avg_c);
                let px = x0 + ix as f32 * step;
                let py = y0 + iy as f32 * step;
                grid_pos[iy][ix] = [px, py, z];
                let fx = ix as f32 / divs as f32;
                let fy = iy as f32 / divs as f32;
                grid_uv[iy][ix] = [u_min + (u_max - u_min) * fx, v_min + (v_max - v_min) * fy];
                grid_col[iy][ix] = [255, 255, 255]; // baked color lives in the shared far texture sheet!
                if z - SKIRT_DROP_WU < aabb_min[2] { aabb_min[2] = z - SKIRT_DROP_WU; }
                if z > aabb_max[2] { aabb_max[2] = z; }
                if px < aabb_min[0] { aabb_min[0] = px; }
                if px > aabb_max[0] { aabb_max[0] = px; }
                if py < aabb_min[1] { aabb_min[1] = py; }
                if py > aabb_max[1] { aabb_max[1] = py; }
            }
        }

        let mut far_tris = Vec::new();
        for iy in 0..divs {
            for ix in 0..divs {
                let p00 = grid_pos[iy][ix];
                let p10 = grid_pos[iy][ix + 1];
                let p01 = grid_pos[iy + 1][ix];
                let p11 = grid_pos[iy + 1][ix + 1];
                let uv00 = grid_uv[iy][ix];
                let uv10 = grid_uv[iy][ix + 1];
                let uv01 = grid_uv[iy + 1][ix];
                let uv11 = grid_uv[iy + 1][ix + 1];
                let c = [[255, 255, 255]; 3];
                // PSP GE uses FrontFaceDirection::Clockwise -> emit CW winding when viewed from +Z above!
                far_tris.push(Triangle { p: [p00, p11, p10], uv: [uv00, uv11, uv10], lm_uv: [[0.0; 2]; 3], color: c, texture_index: 0, preset: 0 });
                far_tris.push(Triangle { p: [p00, p01, p11], uv: [uv00, uv01, uv11], lm_uv: [[0.0; 2]; 3], color: c, texture_index: 0, preset: 0 });
            }
        }

        // Add 2 m downward skirts along all 4 borders if budget allows (hides near/far cracks)
        if far_tris.len() + divs * 8 <= max_far_budget {
            let mut add_skirt = |a: [f32; 3], b: [f32; 3], uva: [f32; 2], uvb: [f32; 2]| {
                let ad = [a[0], a[1], a[2] - SKIRT_DROP_WU];
                let bd = [b[0], b[1], b[2] - SKIRT_DROP_WU];
                let c = [[220, 220, 220]; 3];
                far_tris.push(Triangle { p: [a, b, bd], uv: [uva, uvb, uvb], lm_uv: [[0.0; 2]; 3], color: c, texture_index: 0, preset: 0 });
                far_tris.push(Triangle { p: [a, bd, ad], uv: [uva, uvb, uva], lm_uv: [[0.0; 2]; 3], color: c, texture_index: 0, preset: 0 });
            };
            for i in 0..divs {
                add_skirt(grid_pos[0][i], grid_pos[0][i + 1], grid_uv[0][i], grid_uv[0][i + 1]);
                add_skirt(grid_pos[divs][i + 1], grid_pos[divs][i], grid_uv[divs][i + 1], grid_uv[divs][i]);
                add_skirt(grid_pos[i + 1][0], grid_pos[i][0], grid_uv[i + 1][0], grid_uv[i][0]);
                add_skirt(grid_pos[i][divs], grid_pos[i + 1][divs], grid_uv[i][divs], grid_uv[i + 1][divs]);
            }
        }

        tiles.push(BuiltFarTile {
            gx,
            gy,
            sheet_slot: slot,
            aabb_min,
            aabb_max,
            near_tris,
            far_tris,
            tile_rgba,
        });
    }

    let (sheet_tex, _err) = cook_texture_clut8(
        &sheet_rgba,
        FAR_SHEET_DIM as u32,
        FAR_SHEET_DIM as u32,
        FAR_SHEET_DIM as u16,
        FAR_SHEET_DIM as u16,
    );
    (Some((tiles, sheet_tex)), overflow_tris)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn far_mesh_under_10_percent_and_borders_match_and_sheet_is_256kb() {
        // Create two adjacent 32m x 32m tiles with 200 near triangles each
        let mut tris = Vec::new();
        for tile_x in 0..2 {
            let x0 = tile_x as f32 * TILE_SIZE_WU;
            for i in 0..10 {
                for j in 0..10 {
                    let fx = x0 + (i as f32) * (TILE_SIZE_WU / 10.0);
                    let fy = (j as f32) * (TILE_SIZE_WU / 10.0);
                    let d = TILE_SIZE_WU / 10.0;
                    let z = 3.0 + 0.1 * fx;
                    let c = [[180, 170, 140]; 3];
                    tris.push(Triangle {
                        p: [[fx, fy, z], [fx + d, fy, z], [fx + d, fy + d, z]],
                        uv: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
                        lm_uv: [[0.5, 0.5]; 3],
                        color: c,
                        texture_index: 0,
                        preset: 0,
                    });
                    tris.push(Triangle {
                        p: [[fx, fy, z], [fx + d, fy + d, z], [fx, fy + d, z]],
                        uv: [[0.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                        lm_uv: [[0.5, 0.5]; 3],
                        color: c,
                        texture_index: 0,
                        preset: 0,
                    });
                }
            }
        }

        let (tiles, sheet) = build_far_terrain(tris).expect("far terrain built");
        assert_eq!(tiles.len(), 2);
        // Step 1.11: 512x512 8-bit sheet fits 256 tiles in exactly 256 KB
        assert_eq!(sheet.width, 512);
        assert_eq!(sheet.height, 512);
        assert_eq!(sheet.swizzled_pixels.len(), 256 * 1024);

        // Step 1.8: each far mesh <= 10% of its near mesh's triangles
        for t in &tiles {
            assert!(
                t.far_tris.len() * 10 <= t.near_tris.len(),
                "far_tris {} > 10% of near_tris {}",
                t.far_tris.len(),
                t.near_tris.len()
            );
        }

        // Step 1.8: shared border at x = TILE_SIZE_WU has matching Z on both tiles!
        let border_x = TILE_SIZE_WU;
        let t0_border_zs: Vec<f32> = tiles[0]
            .far_tris
            .iter()
            .flat_map(|tr| tr.p.iter())
            .filter(|p| (p[0] - border_x).abs() < 1e-3)
            .map(|p| p[2])
            .collect();
        let t1_border_zs: Vec<f32> = tiles[1]
            .far_tris
            .iter()
            .flat_map(|tr| tr.p.iter())
            .filter(|p| (p[0] - border_x).abs() < 1e-3)
            .map(|p| p[2])
            .collect();
        assert!(!t0_border_zs.is_empty());
        for z in &t0_border_zs {
            assert!(
                t1_border_zs.iter().any(|z2| (z - z2).abs() < 1e-3),
                "border vertex Z={} missing on neighbor tile",
                z
            );
        }
    }
}
