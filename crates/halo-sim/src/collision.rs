//! Step 2.3: `no_std` 32-bit raycast and sphere/capsule-triangle collision queries.
use pack_format::{PackCollisionCell, PackCollisionHeader, PackCollisionTri};
use psp_math::sqrtf_approx;

#[derive(Clone, Copy, Debug)]
pub struct RayHit {
    pub t: f32,
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

#[inline]
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Möller–Trumbore raycast against a slice of `PackCollisionTri` (32-bit float only).
pub fn raycast(
    origin: [f32; 3],
    dir: [f32; 3],
    max_t: f32,
    tris: &[PackCollisionTri],
) -> Option<RayHit> {
    let mut best_t = max_t;
    let mut best_normal = [0.0f32; 3];
    let mut hit = false;

    for tri in tris {
        let e1 = sub(tri.v1, tri.v0);
        let e2 = sub(tri.v2, tri.v0);
        let pvec = cross(dir, e2);
        let det = dot(e1, pvec);
        if det.abs() < 1e-6 {
            continue;
        }
        let inv_det = 1.0 / det;
        let tvec = sub(origin, tri.v0);
        let u = dot(tvec, pvec) * inv_det;
        if !(0.0..=1.0).contains(&u) {
            continue;
        }
        let qvec = cross(tvec, e1);
        let v = dot(dir, qvec) * inv_det;
        if v < 0.0 || u + v > 1.0 {
            continue;
        }
        let t = dot(e2, qvec) * inv_det;
        if t > 1e-4 && t < best_t {
            best_t = t;
            best_normal = tri.normal;
            hit = true;
        }
    }

    if hit {
        Some(RayHit {
            t: best_t,
            point: add(origin, scale(dir, best_t)),
            normal: best_normal,
        })
    } else {
        None
    }
}

/// Closest point on triangle `(a, b, c)` to point `p` (Christer Ericson RTCD algorithm).
pub fn closest_point_on_triangle(p: [f32; 3], a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(p, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }

    let bp = sub(p, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }

    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return add(a, scale(ab, v));
    }

    let cp = sub(p, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }

    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return add(a, scale(ac, w));
    }

    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return add(b, scale(sub(c, b), w));
    }

    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    add(a, add(scale(ab, v), scale(ac, w)))
}

#[derive(Clone, Copy, Debug)]
pub struct SlideResult {
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub on_ground: bool,
}

/// Resolve a biped capsule (two stacked spheres: lower feet sphere at `pos.z + r`, upper torso at `pos.z + h - r`)
/// against level collision triangles with iterative depenetration and ground detection.
pub fn resolve_biped_collision(
    mut pos: [f32; 3],
    mut vel: [f32; 3],
    radius: f32,
    height: f32,
    tris: &[PackCollisionTri],
) -> SlideResult {
    let mut on_ground = false;
    let r2 = radius * radius;
    let z_offsets = [radius, (height - radius).max(radius)];

    // Two solver passes handle corners cleanly without oscillation
    for _pass in 0..2 {
        for &z_off in &z_offsets {
            let mut center = [pos[0], pos[1], pos[2] + z_off];
            let cx_min = center[0] - radius;
            let cx_max = center[0] + radius;
            let cy_min = center[1] - radius;
            let cy_max = center[1] + radius;
            let cz_min = center[2] - radius;
            let cz_max = center[2] + radius;
            for tri in tris {
                // Fast AABB reject before plane & closest-point math
                if (tri.v0[0] > cx_max && tri.v1[0] > cx_max && tri.v2[0] > cx_max)
                    || (tri.v0[0] < cx_min && tri.v1[0] < cx_min && tri.v2[0] < cx_min)
                    || (tri.v0[1] > cy_max && tri.v1[1] > cy_max && tri.v2[1] > cy_max)
                    || (tri.v0[1] < cy_min && tri.v1[1] < cy_min && tri.v2[1] < cy_min)
                    || (tri.v0[2] > cz_max && tri.v1[2] > cz_max && tri.v2[2] > cz_max)
                    || (tri.v0[2] < cz_min && tri.v1[2] < cz_min && tri.v2[2] < cz_min)
                {
                    continue;
                }
                let plane_dist = dot(tri.normal, center) + tri.d;
                if plane_dist.abs() > radius {
                    continue;
                }
                let q = closest_point_on_triangle(center, tri.v0, tri.v1, tri.v2);
                let diff = sub(center, q);
                let dist_sq = dot(diff, diff);
                if dist_sq < r2 && dist_sq > 1e-10 {
                    let dist = sqrtf_approx(dist_sq);
                    let pen = radius - dist;
                    if pen <= 1e-5 {
                        if (diff[2] / dist) >= 0.65 { on_ground = true; }
                        continue;
                    }
                    let n = scale(diff, 1.0 / dist);
                    // Push out along contact normal
                    pos[0] += n[0] * pen;
                    pos[1] += n[1] * pen;
                    pos[2] += n[2] * pen;
                    center[0] += n[0] * pen;
                    center[1] += n[1] * pen;
                    center[2] += n[2] * pen;

                    // Cancel inward velocity component (smooth wall slide / floor stop)
                    let vn = dot(vel, n);
                    if vn < 0.0 {
                        vel[0] -= n[0] * vn;
                        vel[1] -= n[1] * vn;
                        vel[2] -= n[2] * vn;
                    }
                    if n[2] >= 0.65 {
                        on_ground = true;
                    }
                }
            }
        }
    }

    // Small downward ground probe (handles walking cleanly down shallow ramps/stairs)
    if !on_ground && vel[2] <= 0.1 {
        let probe_origin = [pos[0], pos[1], pos[2] + radius];
        if let Some(hit) = raycast(probe_origin, [0.0, 0.0, -1.0], radius + 0.06, tris) {
            if hit.normal[2] >= 0.65 {
                pos[2] = hit.point[2];
                if vel[2] < 0.0 {
                    vel[2] = 0.0;
                }
                on_ground = true;
            }
        }
    }

    SlideResult { pos, vel, on_ground }
}

pub fn make_collision_tri(v0: [f32; 3], v1: [f32; 3], v2: [f32; 3]) -> PackCollisionTri {
    let n_raw = cross(sub(v1, v0), sub(v2, v0));
    let l = sqrtf_approx(dot(n_raw, n_raw));
    let normal = if l > 1e-6 { scale(n_raw, 1.0 / l) } else { [0.0, 0.0, 1.0] };
    let d = -dot(normal, v0);
    PackCollisionTri {
        v0,
        _p0: 0.0,
        v1,
        _p1: 0.0,
        v2,
        _p2: 0.0,
        normal,
        d,
    }
}


/// Borrowed level collision geometry (optionally accelerated by a 16x16 2D spatial grid).
#[derive(Clone, Copy)]
pub struct CollisionWorld<'a> {
    pub header: Option<&'a PackCollisionHeader>,
    pub cells: &'a [PackCollisionCell],
    pub tris: &'a [PackCollisionTri],
}

impl<'a> CollisionWorld<'a> {
    pub const EMPTY: Self = Self { header: None, cells: &[], tris: &[] };

    pub fn from_flat(tris: &'a [PackCollisionTri]) -> Self {
        Self { header: None, cells: &[], tris }
    }

    pub fn from_pack(header: &'a PackCollisionHeader, cells: &'a [PackCollisionCell], tris: &'a [PackCollisionTri]) -> Self {
        Self { header: Some(header), cells, tris }
    }
}

/// Grid-accelerated biped capsule collision: only tests cells overlapped by `[pos.x±r, pos.y±r]`.
pub fn resolve_biped_collision_world(
    mut pos: [f32; 3],
    mut vel: [f32; 3],
    radius: f32,
    height: f32,
    passes: usize,
    world: CollisionWorld<'_>,
) -> SlideResult {
    let Some(hdr) = world.header else {
        return resolve_biped_collision(pos, vel, radius, height, world.tris);
    };
    let dim = hdr.grid_dim as i32;
    if dim <= 0 || world.cells.len() < (dim * dim) as usize {
        return resolve_biped_collision(pos, vel, radius, height, world.tris);
    }

    let mut on_ground = false;
    let r2 = radius * radius;
    let z_offsets = [radius, (height - radius).max(radius)];

    for _pass in 0..passes.max(1) {
        let gx0 = (((pos[0] - radius - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
        let gx1 = (((pos[0] + radius - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
        let gy0 = (((pos[1] - radius - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
        let gy1 = (((pos[1] + radius - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);

        for &z_off in &z_offsets {
            let mut center = [pos[0], pos[1], pos[2] + z_off];
            let cx_min = center[0] - radius;
            let cx_max = center[0] + radius;
            let cy_min = center[1] - radius;
            let cy_max = center[1] + radius;
            let cz_min = center[2] - radius;
            let cz_max = center[2] + radius;

            for gy in gy0..=gy1 {
                for gx in gx0..=gx1 {
                    let cell = world.cells[(gy * dim + gx) as usize];
                    let start = cell.start as usize;
                    let end = (start + cell.count as usize).min(world.tris.len());
                    for tri in &world.tris[start..end] {
                        if (tri.v0[0] > cx_max && tri.v1[0] > cx_max && tri.v2[0] > cx_max)
                            || (tri.v0[0] < cx_min && tri.v1[0] < cx_min && tri.v2[0] < cx_min)
                            || (tri.v0[1] > cy_max && tri.v1[1] > cy_max && tri.v2[1] > cy_max)
                            || (tri.v0[1] < cy_min && tri.v1[1] < cy_min && tri.v2[1] < cy_min)
                            || (tri.v0[2] > cz_max && tri.v1[2] > cz_max && tri.v2[2] > cz_max)
                            || (tri.v0[2] < cz_min && tri.v1[2] < cz_min && tri.v2[2] < cz_min)
                        {
                            continue;
                        }
                        let plane_dist = dot(tri.normal, center) + tri.d;
                        if plane_dist.abs() > radius {
                            continue;
                        }
                        let q = closest_point_on_triangle(center, tri.v0, tri.v1, tri.v2);
                        let diff = sub(center, q);
                        let dist_sq = dot(diff, diff);
                        if dist_sq < r2 && dist_sq > 1e-10 {
                            let dist = sqrtf_approx(dist_sq);
                            let pen = radius - dist;
                            if pen <= 1e-5 {
                                if (diff[2] / dist) >= 0.65 { on_ground = true; }
                                continue;
                            }
                            let n = scale(diff, 1.0 / dist);
                            pos[0] += n[0] * pen;
                            pos[1] += n[1] * pen;
                            pos[2] += n[2] * pen;
                            center[0] += n[0] * pen;
                            center[1] += n[1] * pen;
                            center[2] += n[2] * pen;
                            let vn = dot(vel, n);
                            if vn < 0.0 {
                                vel[0] -= n[0] * vn;
                                vel[1] -= n[1] * vn;
                                vel[2] -= n[2] * vn;
                            }
                            if n[2] >= 0.65 {
                                on_ground = true;
                            }
                        }
                    }
                }
            }
        }
    }

    if !on_ground && vel[2] <= 0.1 {
        let gx = (((pos[0] - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
        let gy = (((pos[1] - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
        let cell = world.cells[(gy * dim + gx) as usize];
        let start = cell.start as usize;
        let end = (start + cell.count as usize).min(world.tris.len());
        let probe_origin = [pos[0], pos[1], pos[2] + radius];
        if let Some(hit) = raycast(probe_origin, [0.0, 0.0, -1.0], radius + 0.06, &world.tris[start..end]) {
            if hit.normal[2] >= 0.65 {
                pos[2] = hit.point[2];
                if vel[2] < 0.0 { vel[2] = 0.0; }
                on_ground = true;
            }
        }
    }

    SlideResult { pos, vel, on_ground }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raycast_hits_floor_and_misses_parallel_plane() {
        let floor = [
            make_collision_tri([-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0]),
            make_collision_tri([-10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]),
        ];
        let hit = raycast([0.0, 0.0, 5.0], [0.0, 0.0, -1.0], 20.0, &floor).expect("floor hit");
        assert!((hit.t - 5.0).abs() < 1e-4);
        assert!((hit.point[2] - 0.0).abs() < 1e-4);

        let miss = raycast([0.0, 0.0, 5.0], [1.0, 0.0, 0.0], 20.0, &floor);
        assert!(miss.is_none());
    }

    #[test]
    fn biped_stands_on_floor_and_stops_at_wall() {
        let geom = [
            // Floor at z = 0
            make_collision_tri([-5.0, -5.0, 0.0], [5.0, -5.0, 0.0], [5.0, 5.0, 0.0]),
            make_collision_tri([-5.0, -5.0, 0.0], [5.0, 5.0, 0.0], [-5.0, 5.0, 0.0]),
            // Wall at x = 2.0 (facing -X)
            make_collision_tri([2.0, -5.0, 0.0], [2.0, -5.0, 4.0], [2.0, 5.0, 4.0]),
            make_collision_tri([2.0, -5.0, 0.0], [2.0, 5.0, 4.0], [2.0, 5.0, 0.0]),
        ];
        let res = resolve_biped_collision([1.9, 0.0, -0.05], [2.0, 0.0, -1.0], 0.24, 0.70, &geom);
        assert!(res.on_ground);
        assert!(res.pos[2] >= -1e-3, "fell through floor: z={}", res.pos[2]);
        assert!(res.pos[0] <= 2.0 - 0.23, "passed through wall: x={}", res.pos[0]);
    }
}

/// Grid-accelerated raycast using 2D DDA across the collision spatial grid.
/// Returns the closest hit along `[0, max_t]`, matching `raycast()` on the full triangle list.
pub fn raycast_world(
    origin: [f32; 3],
    dir: [f32; 3],
    max_t: f32,
    world: CollisionWorld<'_>,
) -> Option<RayHit> {
    let Some(hdr) = world.header else {
        return raycast(origin, dir, max_t, world.tris);
    };
    let dim = hdr.grid_dim as i32;
    if dim <= 0 || world.cells.len() < (dim * dim) as usize {
        return raycast(origin, dir, max_t, world.tris);
    }

    let end_p = [
        origin[0] + dir[0] * max_t,
        origin[1] + dir[1] * max_t,
        origin[2] + dir[2] * max_t,
    ];
    let rx_min = origin[0].min(end_p[0]);
    let rx_max = origin[0].max(end_p[0]);
    let ry_min = origin[1].min(end_p[1]);
    let ry_max = origin[1].max(end_p[1]);
    let rz_min = origin[2].min(end_p[2]);
    let rz_max = origin[2].max(end_p[2]);

    let gx0 = (((rx_min - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
    let gx1 = (((rx_max - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
    let gy0 = (((ry_min - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
    let gy1 = (((ry_max - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);

    let mut best_t = max_t;
    let mut best_hit: Option<RayHit> = None;

    // For short rays spanning <= 9 cells, direct loop over overlapped cells is branch-minimal.
    // For longer rays, step along X/Y grid cells using 2D DDA.
    let span = (gx1 - gx0 + 1) * (gy1 - gy0 + 1);
    if span <= 16 {
        for gy in gy0..=gy1 {
            for gx in gx0..=gx1 {
                let cell = world.cells[(gy * dim + gx) as usize];
                let s = cell.start as usize;
                let e = (s + cell.count as usize).min(world.tris.len());
                test_tri_slice(origin, dir, rx_min, rx_max, ry_min, ry_max, rz_min, rz_max, &world.tris[s..e], &mut best_t, &mut best_hit);
            }
        }
        return best_hit;
    }

    // 2D DDA from start cell to end cell (capped at 2*dim steps)
    let mut cx = (((origin[0] - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
    let mut cy = (((origin[1] - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
    let cell_w = 1.0 / hdr.grid_inv_cell[0].max(1e-6);
    let cell_h = 1.0 / hdr.grid_inv_cell[1].max(1e-6);
    let step_x: i32 = if dir[0] > 1e-6 { 1 } else if dir[0] < -1e-6 { -1 } else { 0 };
    let step_y: i32 = if dir[1] > 1e-6 { 1 } else if dir[1] < -1e-6 { -1 } else { 0 };
    let t_delta_x = if step_x != 0 { (cell_w / dir[0]).abs() } else { 1e30 };
    let t_delta_y = if step_y != 0 { (cell_h / dir[1]).abs() } else { 1e30 };
    let mut t_max_x = if step_x > 0 {
        (hdr.grid_min[0] + ((cx + 1) as f32) * cell_w - origin[0]) / dir[0]
    } else if step_x < 0 {
        (hdr.grid_min[0] + (cx as f32) * cell_w - origin[0]) / dir[0]
    } else {
        1e30
    };
    let mut t_max_y = if step_y > 0 {
        (hdr.grid_min[1] + ((cy + 1) as f32) * cell_h - origin[1]) / dir[1]
    } else if step_y < 0 {
        (hdr.grid_min[1] + (cy as f32) * cell_h - origin[1]) / dir[1]
    } else {
        1e30
    };

    for _ in 0..(dim * 2 + 2) {
        let cell = world.cells[(cy * dim + cx) as usize];
        let s = cell.start as usize;
        let e = (s + cell.count as usize).min(world.tris.len());
        test_tri_slice(origin, dir, rx_min, rx_max, ry_min, ry_max, rz_min, rz_max, &world.tris[s..e], &mut best_t, &mut best_hit);
        let next_t = t_max_x.min(t_max_y);
        if next_t > best_t || next_t > max_t {
            break;
        }
        if t_max_x < t_max_y {
            cx += step_x;
            t_max_x += t_delta_x;
        } else {
            cy += step_y;
            t_max_y += t_delta_y;
        }
        if cx < 0 || cx >= dim || cy < 0 || cy >= dim {
            break;
        }
    }
    best_hit
}

#[inline]
fn test_tri_slice(
    origin: [f32; 3],
    dir: [f32; 3],
    rx_min: f32,
    rx_max: f32,
    ry_min: f32,
    ry_max: f32,
    rz_min: f32,
    rz_max: f32,
    tris: &[PackCollisionTri],
    best_t: &mut f32,
    best_hit: &mut Option<RayHit>,
) {
    for tri in tris {
        if (tri.v0[0] > rx_max && tri.v1[0] > rx_max && tri.v2[0] > rx_max)
            || (tri.v0[0] < rx_min && tri.v1[0] < rx_min && tri.v2[0] < rx_min)
            || (tri.v0[1] > ry_max && tri.v1[1] > ry_max && tri.v2[1] > ry_max)
            || (tri.v0[1] < ry_min && tri.v1[1] < ry_min && tri.v2[1] < ry_min)
            || (tri.v0[2] > rz_max && tri.v1[2] > rz_max && tri.v2[2] > rz_max)
            || (tri.v0[2] < rz_min && tri.v1[2] < rz_min && tri.v2[2] < rz_min)
        {
            continue;
        }
        let e1 = sub(tri.v1, tri.v0);
        let e2 = sub(tri.v2, tri.v0);
        let p = cross(dir, e2);
        let det = dot(e1, p);
        if det.abs() < 1e-6 {
            continue;
        }
        let inv_det = 1.0 / det;
        let tvec = sub(origin, tri.v0);
        let u = dot(tvec, p) * inv_det;
        if u < 0.0 || u > 1.0 {
            continue;
        }
        let q = cross(tvec, e1);
        let v = dot(dir, q) * inv_det;
        if v < 0.0 || u + v > 1.0 {
            continue;
        }
        let t = dot(e2, q) * inv_det;
        if t > 1e-4 && t < *best_t {
            *best_t = t;
            *best_hit = Some(RayHit {
                t,
                point: [
                    origin[0] + dir[0] * t,
                    origin[1] + dir[1] * t,
                    origin[2] + dir[2] * t,
                ],
                normal: tri.normal,
            });
        }
    }
}

/// Fast early-out line-of-sight occlusion test using 2D DDA across spatial grid cells.
/// Returns `true` as soon as ANY triangle blocks `[0, max_t]`.
pub fn raycast_blocked_world(
    origin: [f32; 3],
    dir: [f32; 3],
    max_t: f32,
    world: CollisionWorld<'_>,
) -> bool {
    let Some(hdr) = world.header else {
        return raycast(origin, dir, max_t, world.tris).is_some();
    };
    let dim = hdr.grid_dim as i32;
    if dim <= 0 || world.cells.len() < (dim * dim) as usize {
        return raycast(origin, dir, max_t, world.tris).is_some();
    }

    let end_p = [
        origin[0] + dir[0] * max_t,
        origin[1] + dir[1] * max_t,
        origin[2] + dir[2] * max_t,
    ];
    let rx_min = origin[0].min(end_p[0]);
    let rx_max = origin[0].max(end_p[0]);
    let ry_min = origin[1].min(end_p[1]);
    let ry_max = origin[1].max(end_p[1]);
    let rz_min = origin[2].min(end_p[2]);
    let rz_max = origin[2].max(end_p[2]);

    let mut cx = (((origin[0] - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
    let mut cy = (((origin[1] - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
    let end_x = (((end_p[0] - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
    let end_y = (((end_p[1] - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);

    let cell_w = 1.0 / hdr.grid_inv_cell[0].max(1e-6);
    let cell_h = 1.0 / hdr.grid_inv_cell[1].max(1e-6);
    let step_x: i32 = if dir[0] > 1e-6 { 1 } else if dir[0] < -1e-6 { -1 } else { 0 };
    let step_y: i32 = if dir[1] > 1e-6 { 1 } else if dir[1] < -1e-6 { -1 } else { 0 };
    let t_delta_x = if step_x != 0 { (cell_w / dir[0]).abs() } else { 1e30 };
    let t_delta_y = if step_y != 0 { (cell_h / dir[1]).abs() } else { 1e30 };
    let mut t_max_x = if step_x > 0 {
        (hdr.grid_min[0] + ((cx + 1) as f32) * cell_w - origin[0]) / dir[0]
    } else if step_x < 0 {
        (hdr.grid_min[0] + (cx as f32) * cell_w - origin[0]) / dir[0]
    } else {
        1e30
    };
    let mut t_max_y = if step_y > 0 {
        (hdr.grid_min[1] + ((cy + 1) as f32) * cell_h - origin[1]) / dir[1]
    } else if step_y < 0 {
        (hdr.grid_min[1] + (cy as f32) * cell_h - origin[1]) / dir[1]
    } else {
        1e30
    };

    for _ in 0..(dim * 2 + 2) {
        let cell = world.cells[(cy * dim + cx) as usize];
        let s = cell.start as usize;
        let e = (s + cell.count as usize).min(world.tris.len());
        for tri in &world.tris[s..e] {
            if (tri.v0[0] > rx_max && tri.v1[0] > rx_max && tri.v2[0] > rx_max)
                || (tri.v0[0] < rx_min && tri.v1[0] < rx_min && tri.v2[0] < rx_min)
                || (tri.v0[1] > ry_max && tri.v1[1] > ry_max && tri.v2[1] > ry_max)
                || (tri.v0[1] < ry_min && tri.v1[1] < ry_min && tri.v2[1] < ry_min)
                || (tri.v0[2] > rz_max && tri.v1[2] > rz_max && tri.v2[2] > rz_max)
                || (tri.v0[2] < rz_min && tri.v1[2] < rz_min && tri.v2[2] < rz_min)
            {
                continue;
            }
            let e1 = sub(tri.v1, tri.v0);
            let e2 = sub(tri.v2, tri.v0);
            let p = cross(dir, e2);
            let det = dot(e1, p);
            if det.abs() < 1e-6 {
                continue;
            }
            let inv_det = 1.0 / det;
            let tvec = sub(origin, tri.v0);
            let u = dot(tvec, p) * inv_det;
            if u < 0.0 || u > 1.0 {
                continue;
            }
            let q = cross(tvec, e1);
            let v = dot(dir, q) * inv_det;
            if v < 0.0 || u + v > 1.0 {
                continue;
            }
            let t = dot(e2, q) * inv_det;
            if t > 1e-4 && t < max_t {
                return true;
            }
        }
        if cx == end_x && cy == end_y {
            break;
        }
        if t_max_x.min(t_max_y) > max_t {
            break;
        }
        if t_max_x < t_max_y {
            cx += step_x;
            t_max_x += t_delta_x;
        } else {
            cy += step_y;
            t_max_y += t_delta_y;
        }
        if cx < 0 || cx >= dim || cy < 0 || cy >= dim {
            break;
        }
    }
    false
}
