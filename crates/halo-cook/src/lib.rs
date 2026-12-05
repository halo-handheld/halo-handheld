//! Offline converter: reads Xbox Halo `.map` files via `halo-tags` and writes PSP `.hpak` packs.
use halo_tags::BspSection;
use pack_format::{
    quantize_pos, rgb_to_psp5650, set_cluster_visible, PackCluster, PackHeader, PackVertex,
    PACK_MAGIC, PACK_VERSION,
};

#[derive(Clone, Copy, Debug)]
pub struct Triangle {
    pub p: [[f32; 3]; 3],
    pub uv: [[f32; 2]; 3],
    pub color565: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct CookOptions {
    /// Edge split limit on floor triangles (PLAN.md: 7.0 m).
    pub floor_edge_limit: f32,
    /// Edge split limit on wall triangles (PLAN.md: 14.0 m).
    pub wall_edge_limit: f32,
    /// Enable Step 1.5 edge splitting.
    pub split_edges: bool,
}

impl Default for CookOptions {
    fn default() -> Self {
        Self {
            floor_edge_limit: 7.0,
            wall_edge_limit: 14.0,
            split_edges: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CookStats {
    pub bsp_name: String,
    pub clusters: usize,
    pub input_triangles: usize,
    pub output_triangles: usize,
    pub added_triangle_pct: f32,
    pub pack_bytes: usize,
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn len3(a: [f32; 3]) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn edge_len(a: [f32; 3], b: [f32; 3]) -> f32 {
    len3(sub3(a, b))
}

/// Returns true if the triangle is mostly horizontal (floor/ceiling) vs vertical (wall).
/// Halo CE uses Z-up: `|normal.z| >= 0.5` is a floor/ceiling.
pub fn is_floor_triangle(p: &[[f32; 3]; 3]) -> bool {
    let n = cross3(sub3(p[1], p[0]), sub3(p[2], p[0]));
    let l = len3(n);
    if l < 1e-6 {
        return true;
    }
    (n[2].abs() / l) >= 0.5
}

/// Recursively split the longest edge of `tri` until all edges are at or under `limit` (Step 1.5).
pub fn split_triangle_to_limit(tri: Triangle, limit: f32, out: &mut Vec<Triangle>) {
    let mut stack = vec![tri];
    while let Some(t) = stack.pop() {
        let d01 = edge_len(t.p[0], t.p[1]);
        let d12 = edge_len(t.p[1], t.p[2]);
        let d20 = edge_len(t.p[2], t.p[0]);
        let max_d = d01.max(d12).max(d20);
        if max_d <= limit + 1e-4 {
            out.push(t);
            continue;
        }
        let mid3 = |a: [f32; 3], b: [f32; 3]| [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5, (a[2] + b[2]) * 0.5];
        let mid2 = |a: [f32; 2], b: [f32; 2]| [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        if d01 >= d12 && d01 >= d20 {
            let mp = mid3(t.p[0], t.p[1]);
            let muv = mid2(t.uv[0], t.uv[1]);
            stack.push(Triangle { p: [t.p[0], mp, t.p[2]], uv: [t.uv[0], muv, t.uv[2]], color565: t.color565 });
            stack.push(Triangle { p: [mp, t.p[1], t.p[2]], uv: [muv, t.uv[1], t.uv[2]], color565: t.color565 });
        } else if d12 >= d01 && d12 >= d20 {
            let mp = mid3(t.p[1], t.p[2]);
            let muv = mid2(t.uv[1], t.uv[2]);
            stack.push(Triangle { p: [t.p[0], t.p[1], mp], uv: [t.uv[0], t.uv[1], muv], color565: t.color565 });
            stack.push(Triangle { p: [t.p[0], mp, t.p[2]], uv: [t.uv[0], muv, t.uv[2]], color565: t.color565 });
        } else {
            let mp = mid3(t.p[2], t.p[0]);
            let muv = mid2(t.uv[2], t.uv[0]);
            stack.push(Triangle { p: [t.p[0], t.p[1], mp], uv: [t.uv[0], t.uv[1], muv], color565: t.color565 });
            stack.push(Triangle { p: [mp, t.p[1], t.p[2]], uv: [muv, t.uv[1], t.uv[2]], color565: t.color565 });
        }
    }
}

/// Distinct flat color per cluster (shaded lightly by triangle normal for readability in Step 1.3).
fn cluster_base_rgb(cluster_idx: usize) -> (u8, u8, u8) {
    // Golden-angle hue palette for visually distinct clusters
    let h = ((cluster_idx as f32) * 137.508) % 360.0;
    let s = 0.55f32;
    let v = 0.85f32;
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h as u32) / 60 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        ((r + m) * 255.0) as u8,
        ((g + m) * 255.0) as u8,
        ((b + m) * 255.0) as u8,
    )
}

fn shade_rgb(base: (u8, u8, u8), p: &[[f32; 3]; 3]) -> u16 {
    let n = cross3(sub3(p[1], p[0]), sub3(p[2], p[0]));
    let l = len3(n);
    let shade = if l > 1e-6 {
        let nx = n[0] / l;
        let ny = n[1] / l;
        let nz = n[2] / l;
        // Directional sun from upper-east-north
        let dot = (nx * 0.4 + ny * 0.3 + nz * 0.86).clamp(-1.0, 1.0);
        0.42 + 0.58 * (dot * 0.5 + 0.5)
    } else {
        0.7
    };
    let r = ((base.0 as f32) * shade).clamp(0.0, 255.0) as u8;
    let g = ((base.1 as f32) * shade).clamp(0.0, 255.0) as u8;
    let b = ((base.2 as f32) * shade).clamp(0.0, 255.0) as u8;
    rgb_to_psp5650(r, g, b)
}

fn align16(buf: &mut Vec<u8>) {
    while buf.len() % 16 != 0 {
        buf.push(0);
    }
}

/// Cook one `BspSection` into a flat, 16-byte-aligned `HPAK` byte buffer (Steps 1.3, 1.5, 1.6).
pub fn cook_bsp(bsp: &BspSection, opts: &CookOptions) -> Result<(Vec<u8>, CookStats), String> {
    // Map each global surface index -> owning material index so we can look up vertices.
    let mut surf_to_mat = vec![usize::MAX; bsp.surfaces.len()];
    for (mi, mat) in bsp.materials.iter().enumerate() {
        let start = mat.surface_start as usize;
        let end = (start + mat.surface_count as usize).min(bsp.surfaces.len());
        for si in start..end {
            surf_to_mat[si] = mi;
        }
    }

    // Assign each unique surface to its first owning cluster (avoids double-drawing shared surfaces).
    let mut surf_assigned = vec![false; bsp.surfaces.len()];
    let mut cluster_tris: Vec<Vec<Triangle>> = Vec::with_capacity(bsp.clusters.len().max(1));
    let mut input_triangles = 0usize;
    let mut output_triangles = 0usize;

    for (ci, cl) in bsp.clusters.iter().enumerate() {
        let base_rgb = cluster_base_rgb(ci);
        let mut tris = Vec::new();
        for &si_u32 in &cl.surface_indices {
            let si = si_u32 as usize;
            if si >= bsp.surfaces.len() || surf_assigned[si] {
                continue;
            }
            let mi = surf_to_mat[si];
            if mi == usize::MAX {
                continue;
            }
            let mat = &bsp.materials[mi];
            let [i0, i1, i2] = bsp.surfaces[si];
            if (i0 as usize) >= mat.vertices.len()
                || (i1 as usize) >= mat.vertices.len()
                || (i2 as usize) >= mat.vertices.len()
            {
                continue;
            }
            surf_assigned[si] = true;
            input_triangles += 1;

            let v0 = mat.vertices[i0 as usize];
            let v1 = mat.vertices[i1 as usize];
            let v2 = mat.vertices[i2 as usize];
            let p = [v0.pos, v1.pos, v2.pos];
            let color565 = shade_rgb(base_rgb, &p);
            let tri = Triangle {
                p,
                uv: [v0.uv, v1.uv, v2.uv],
                color565,
            };
            if opts.split_edges {
                let is_water = mat.shader_class == "swat"
                    || mat.shader_path.to_ascii_lowercase().contains("water");
                let limit = if is_water {
                    256.0
                } else if is_floor_triangle(&tri.p) {
                    opts.floor_edge_limit
                } else {
                    opts.wall_edge_limit
                };
                split_triangle_to_limit(tri, limit, &mut tris);
            } else {
                tris.push(tri);
            }
        }
        output_triangles += tris.len();
        cluster_tris.push(tris);
    }

    // Any surfaces not listed in a cluster subcluster go into cluster 0 so nothing is lost.
    if !cluster_tris.is_empty() {
        let base_rgb = cluster_base_rgb(0);
        for si in 0..bsp.surfaces.len() {
            if surf_assigned[si] {
                continue;
            }
            let mi = surf_to_mat[si];
            if mi == usize::MAX {
                continue;
            }
            let mat = &bsp.materials[mi];
            let [i0, i1, i2] = bsp.surfaces[si];
            if (i0 as usize) >= mat.vertices.len()
                || (i1 as usize) >= mat.vertices.len()
                || (i2 as usize) >= mat.vertices.len()
            {
                continue;
            }
            input_triangles += 1;
            let v0 = mat.vertices[i0 as usize];
            let v1 = mat.vertices[i1 as usize];
            let v2 = mat.vertices[i2 as usize];
            let p = [v0.pos, v1.pos, v2.pos];
            let tri = Triangle {
                p,
                uv: [v0.uv, v1.uv, v2.uv],
                color565: shade_rgb(base_rgb, &p),
            };
            let before = cluster_tris[0].len();
            if opts.split_edges {
                let is_water = mat.shader_class == "swat"
                    || mat.shader_path.to_ascii_lowercase().contains("water");
                let limit = if is_water {
                    256.0
                } else if is_floor_triangle(&tri.p) {
                    opts.floor_edge_limit
                } else {
                    opts.wall_edge_limit
                };
                split_triangle_to_limit(tri, limit, &mut cluster_tris[0]);
            } else {
                cluster_tris[0].push(tri);
            }
            output_triangles += cluster_tris[0].len() - before;
        }
    }

    let cluster_count = cluster_tris.len() as u32;
    let row_bytes = ((cluster_count as usize) + 7) / 8;
    let mut vis_table = vec![0u8; cluster_count as usize * row_bytes];
    // Populate visibility bit table from Halo's `cluster_pvs` (or all-visible fallback).
    let pvs_row = if cluster_count > 0 && !bsp.cluster_pvs.is_empty() {
        bsp.cluster_pvs.len() / cluster_count as usize
    } else {
        0
    };
    for from in 0..cluster_count {
        set_cluster_visible(&mut vis_table, cluster_count, from, from);
        if pvs_row >= row_bytes {
            let src_row = &bsp.cluster_pvs[from as usize * pvs_row..];
            for to in 0..cluster_count {
                if (src_row[(to / 8) as usize] & (1 << (to % 8))) != 0 {
                    set_cluster_visible(&mut vis_table, cluster_count, from, to);
                }
            }
        } else {
            for to in 0..cluster_count {
                set_cluster_visible(&mut vis_table, cluster_count, from, to);
            }
        }
    }

    // Lay out flat HPAK buffer:
    // [0..40] PackHeader (padded to 48)
    // [clusters_offset..] PackCluster[cluster_count]
    // [visibility_offset..] vis_table (padded to 16)
    // [vertex_data..] PackVertex[] per cluster (each 16-byte aligned)
    let mut buf = Vec::with_capacity(output_triangles * 36 + 8192);
    buf.resize(std::mem::size_of::<PackHeader>(), 0);
    align16(&mut buf);

    let clusters_offset = buf.len() as u32;
    let mut pack_clusters = vec![PackCluster::default(); cluster_count as usize];
    buf.resize(buf.len() + pack_clusters.len() * std::mem::size_of::<PackCluster>(), 0);
    align16(&mut buf);

    let visibility_offset = buf.len() as u32;
    buf.extend_from_slice(&vis_table);
    align16(&mut buf);

    for (ci, tris) in cluster_tris.iter().enumerate() {
        align16(&mut buf);
        let mut aabb_min = [f32::INFINITY; 3];
        let mut aabb_max = [f32::NEG_INFINITY; 3];
        for t in tris {
            for p in &t.p {
                for k in 0..3 {
                    if p[k] < aabb_min[k] { aabb_min[k] = p[k]; }
                    if p[k] > aabb_max[k] { aabb_max[k] = p[k]; }
                }
            }
        }
        if !aabb_min[0].is_finite() {
            aabb_min = [0.0; 3];
            aabb_max = [0.0; 3];
        }
        let center = [
            (aabb_min[0] + aabb_max[0]) * 0.5,
            (aabb_min[1] + aabb_max[1]) * 0.5,
            (aabb_min[2] + aabb_max[2]) * 0.5,
        ];
        let scale = [
            ((aabb_max[0] - aabb_min[0]) * 0.5).max(1e-3),
            ((aabb_max[1] - aabb_min[1]) * 0.5).max(1e-3),
            ((aabb_max[2] - aabb_min[2]) * 0.5).max(1e-3),
        ];

        let vertices_offset = buf.len() as u32;
        for t in tris {
            for vi in 0..3 {
                let q = quantize_pos(t.p[vi], center, scale);
                let u = (t.uv[vi][0].clamp(-16.0, 16.0) * 1024.0) as i16;
                let v = (t.uv[vi][1].clamp(-16.0, 16.0) * 1024.0) as i16;
                let pv = PackVertex {
                    u,
                    v,
                    color565: t.color565,
                    x: q[0],
                    y: q[1],
                    z: q[2],
                };
                buf.extend_from_slice(bytemuck::bytes_of(&pv));
            }
        }

        let (r, g, b) = cluster_base_rgb(ci);
        pack_clusters[ci] = PackCluster {
            center,
            scale,
            aabb_min,
            aabb_max,
            vertices_offset,
            vertex_count: (tris.len() * 3) as u32,
            display_list_offset: 0,
            flat_color565: rgb_to_psp5650(r, g, b),
            _pad: 0,
        };
    }

    let hdr = PackHeader {
        magic: PACK_MAGIC,
        version: PACK_VERSION,
        cluster_count,
        clusters_offset,
        texture_count: 0,
        textures_offset: 0,
        visibility_offset,
        collision_offset: 0,
        far_tiles_offset: 0,
        pathfinding_offset: 0,
    };
    buf[..std::mem::size_of::<PackHeader>()].copy_from_slice(bytemuck::bytes_of(&hdr));
    let cl_bytes = bytemuck::cast_slice(&pack_clusters);
    let cl_start = clusters_offset as usize;
    buf[cl_start..cl_start + cl_bytes.len()].copy_from_slice(cl_bytes);

    let added_triangle_pct = if input_triangles > 0 {
        ((output_triangles as f32 - input_triangles as f32) / input_triangles as f32) * 100.0
    } else {
        0.0
    };

    Ok((
        buf.clone(),
        CookStats {
            bsp_name: bsp.name.clone(),
            clusters: cluster_count as usize,
            input_triangles,
            output_triangles,
            added_triangle_pct,
            pack_bytes: buf.len(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_split_enforces_floor_and_wall_limits() {
        let floor = Triangle {
            p: [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [0.0, 20.0, 0.0]],
            uv: [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            color565: 0xFFFF,
        };
        assert!(is_floor_triangle(&floor.p));
        let mut out = Vec::new();
        split_triangle_to_limit(floor, 7.0, &mut out);
        assert!(out.len() > 1);
        for t in &out {
            assert!(edge_len(t.p[0], t.p[1]) <= 7.001);
            assert!(edge_len(t.p[1], t.p[2]) <= 7.001);
            assert!(edge_len(t.p[2], t.p[0]) <= 7.001);
        }

        let wall = Triangle {
            p: [[0.0, 0.0, 0.0], [30.0, 0.0, 0.0], [0.0, 0.0, 30.0]],
            uv: [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            color565: 0xFFFF,
        };
        assert!(!is_floor_triangle(&wall.p));
        let mut out_w = Vec::new();
        split_triangle_to_limit(wall, 14.0, &mut out_w);
        assert!(out_w.len() > 1);
        for t in &out_w {
            assert!(edge_len(t.p[0], t.p[1]) <= 14.001);
            assert!(edge_len(t.p[1], t.p[2]) <= 14.001);
            assert!(edge_len(t.p[2], t.p[0]) <= 14.001);
        }
    }
}
