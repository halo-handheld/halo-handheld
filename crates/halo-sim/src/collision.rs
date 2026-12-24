//! Step 2.3: `no_std` 32-bit raycast and sphere/capsule-triangle collision queries.
use pack_format::{COL_FLAG_BREAKABLE, COL_FLAG_CLIMBABLE, PackCollisionCell, PackCollisionHeader, PackCollisionTri};
use psp_math::sqrtf_approx;

#[derive(Clone, Copy, Debug)]
pub struct RayHit {
    pub t: f32,
    pub point: [f32; 3],
    pub normal: [f32; 3],
    pub flags: u32,
    pub tri_idx: u32,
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
    let mut best_flags = 0u32;
    let mut best_idx = 0u32;
    let mut hit = false;

    for (ti, tri) in tris.iter().enumerate() {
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
            best_normal = if dot(dir, tri.normal) > 0.0 {
                [-tri.normal[0], -tri.normal[1], -tri.normal[2]]
            } else {
                tri.normal
            };
            best_flags = tri.flags;
            best_idx = ti as u32;
            hit = true;
        }
    }

    if hit {
        Some(RayHit {
            t: best_t,
            point: add(origin, scale(dir, best_t)),
            normal: best_normal,
            flags: best_flags,
            tri_idx: best_idx,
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
    pub on_ladder: bool,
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
    let mut on_ladder = false;
    let r2 = radius * radius;
    let grab_r = radius + 0.14;
    let grab_r2 = grab_r * grab_r;
    let z_offsets = [radius, (height - radius).max(radius)];

    // Two solver passes handle corners cleanly without oscillation
    for _pass in 0..2 {
        for &z_off in &z_offsets {
            let mut center = [pos[0], pos[1], pos[2] + z_off];
            let cx_min = center[0] - grab_r;
            let cx_max = center[0] + grab_r;
            let cy_min = center[1] - grab_r;
            let cy_max = center[1] + grab_r;
            let cz_min = center[2] - grab_r;
            let cz_max = center[2] + grab_r;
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
                let is_climbable = (tri.flags & COL_FLAG_CLIMBABLE) != 0;
                let plane_dist = dot(tri.normal, center) + tri.d;
                let max_dist = if is_climbable { grab_r } else { radius };
                if plane_dist.abs() > max_dist {
                    continue;
                }
                let q = closest_point_on_triangle(center, tri.v0, tri.v1, tri.v2);
                let diff = sub(center, q);
                let dist_sq = dot(diff, diff);
                if is_climbable && dist_sq < grab_r2 {
                    on_ladder = true;
                }
                if dist_sq < r2 && dist_sq > 1e-10 {
                    let dist = sqrtf_approx(dist_sq);
                    // In CW-wound retail Halo CE BSPs (`FrontFaceDirection::Clockwise`), `tri.normal`
                    // points INTO the solid, so walkable floors have `tri.normal[2] <= -0.55` while
                    // ceilings / overhanging rock banks have `tri.normal[2] >= +0.55`.
                    // Only rescue feet upward on true floor/slope triangles (`tri.normal[2] <= -0.55`);
                    // NEVER flip an overhang/ceiling normal into an upward elevator that shoves
                    // crouching players or bots up through canyon walls!
                    let is_feet = z_off <= radius + 1e-3;
                    let is_cw_floor = tri.normal[2] <= -0.55;
                    let up_n = [-tri.normal[0], -tri.normal[1], -tri.normal[2]];
                    let (n, pen) = if is_feet && is_cw_floor && vel[2] <= 0.1 && dot(diff, up_n) < 0.0 {
                        let signed_up = dot(sub(center, tri.v0), up_n);
                        (up_n, (radius - signed_up).clamp(0.0, radius * 2.0))
                    } else {
                        (scale(diff, 1.0 / dist), radius - dist)
                    };
                    if pen <= 1e-5 {
                        if n[2] >= 0.65 { on_ground = true; }
                        continue;
                    }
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
                    } else if (tri.flags & COL_FLAG_CLIMBABLE) != 0 {
                        on_ladder = true;
                    }
                }
            }
        }
    }

    // Small downward ground probe (handles walking cleanly down shallow ramps/stairs)
    if !on_ground && vel[2] <= 0.1 {
        let probe_origin = [pos[0], pos[1], pos[2] + radius];
        if let Some(hit) = raycast(probe_origin, [0.0, 0.0, -1.0], radius + 0.06, tris) {
            if hit.normal[2].abs() >= 0.65 {
                pos[2] = hit.point[2];
                if vel[2] < 0.0 {
                    vel[2] = 0.0;
                }
                on_ground = true;
            }
        }
    }

    SlideResult { pos, vel, on_ground, on_ladder }
}

pub fn make_collision_tri(v0: [f32; 3], v1: [f32; 3], v2: [f32; 3]) -> PackCollisionTri {
    let n_raw = cross(sub(v1, v0), sub(v2, v0));
    let l = sqrtf_approx(dot(n_raw, n_raw));
    let normal = if l > 1e-6 { scale(n_raw, 1.0 / l) } else { [0.0, 0.0, 1.0] };
    let d = -dot(normal, v0);
    PackCollisionTri {
        v0,
        flags: 0,
        v1,
        _p1: 0.0,
        v2,
        _p2: 0.0,
        normal,
        d,
    }
}


/// Borrowed level collision geometry (optionally accelerated by a 16x16 2D spatial grid)
/// plus optional cooked `props.hpak` bytes for exact zero-alloc static object collision.
#[derive(Clone, Copy)]
pub struct CollisionWorld<'a> {
    pub header: Option<&'a PackCollisionHeader>,
    pub cells: &'a [PackCollisionCell],
    pub tris: &'a [PackCollisionTri],
    pub prop_bytes: &'a [u8],
    pub bsp_mask: u16,
    pub broken_glass: &'a [u32],
    pub prop_grid: Option<&'a PropCollisionGrid>,
    pub nav_overlay: Option<&'a crate::ai::NavEdgeOverlay>,
}

impl<'a> CollisionWorld<'a> {
    pub const EMPTY: Self = Self {
        header: None,
        cells: &[],
        tris: &[],
        prop_bytes: &[],
        bsp_mask: 0xFFFF,
        broken_glass: &[],
        prop_grid: None,
        nav_overlay: None,
    };

    pub fn from_flat(tris: &'a [PackCollisionTri]) -> Self {
        Self {
            header: None,
            cells: &[],
            tris,
            prop_bytes: &[],
            bsp_mask: 0xFFFF,
            broken_glass: &[],
            prop_grid: None,
            nav_overlay: None,
        }
    }

    pub fn from_pack(header: &'a PackCollisionHeader, cells: &'a [PackCollisionCell], tris: &'a [PackCollisionTri]) -> Self {
        Self {
            header: Some(header),
            cells,
            tris,
            prop_bytes: &[],
            bsp_mask: 0xFFFF,
            broken_glass: &[],
            prop_grid: None,
            nav_overlay: None,
        }
    }

    #[inline]
    pub fn with_broken_glass(mut self, broken_glass: &'a [u32]) -> Self {
        self.broken_glass = broken_glass;
        self
    }

    #[inline]
    pub fn with_props(mut self, prop_bytes: &'a [u8], bsp_mask: u16) -> Self {
        self.prop_bytes = prop_bytes;
        self.bsp_mask = bsp_mask;
        self
    }

    #[inline]
    pub fn with_prop_grid(mut self, grid: &'a PropCollisionGrid) -> Self {
        self.prop_grid = Some(grid);
        self
    }

    #[inline]
    pub fn with_nav_overlay(mut self, overlay: &'a crate::ai::NavEdgeOverlay) -> Self {
        self.nav_overlay = Some(overlay);
        self
    }

    #[inline]
    pub fn without_props(mut self) -> Self {
        self.prop_bytes = &[];
        self.prop_grid = None;
        self
    }
}

/// Grid-accelerated biped capsule collision: only tests cells overlapped by `[pos.x±r, pos.y±r]`.
/// Check whether the horizontal segment `from -> to` at waist height (`+0.42 wu`) crosses a steep solid wall (`|nz| < 0.55`).
pub fn check_wall_segment(
    from: [f32; 3],
    to: [f32; 3],
    world: CollisionWorld<'_>,
) -> Option<RayHit> {
    if world.tris.is_empty() {
        return None;
    }
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let dz = to[2] - from[2];
    let dist = sqrtf_approx(dx * dx + dy * dy + dz * dz);
    if dist < 1e-4 {
        return None;
    }
    let inv = 1.0 / dist;
    let dir = [dx * inv, dy * inv, dz * inv];
    let orig = [from[0], from[1], from[2] + 0.42];
    if let Some(hit) = raycast_world(orig, dir, dist, world) {
        if hit.normal[2].abs() < 0.55 && hit.t < dist - 0.005 {
            return Some(hit);
        }
    }
    None
}

/// True eye-to-eye line-of-sight check rejecting walls, floors, AND ceilings without adding a waist offset.
pub fn has_line_of_sight(from_eye: [f32; 3], to_eye: [f32; 3], world: CollisionWorld<'_>) -> bool {
    if world.tris.is_empty() {
        return true;
    }
    let dx = to_eye[0] - from_eye[0];
    let dy = to_eye[1] - from_eye[1];
    let dz = to_eye[2] - from_eye[2];
    let dist = sqrtf_approx(dx * dx + dy * dy + dz * dz);
    if dist < 1e-4 {
        return true;
    }
    let inv = 1.0 / dist;
    let dir = [dx * inv, dy * inv, dz * inv];
    match raycast_world(from_eye, dir, dist, world) {
        Some(hit) if hit.t < dist - 0.05 => false,
        _ => true,
    }
}

/// Swept horizontal wall guard + multi-pass capsule collision for BOTH players and NPCs/AI.
/// Prevents characters from tunneling through thin interior bulkheads, glass walls, or 90-degree corners.
/// Returns `(SlideResult, wall_blocked_or_prevented_tunnel)`.
pub fn sweep_and_resolve_biped_world(
    prev_pos: [f32; 3],
    mut next_pos: [f32; 3],
    mut vel: [f32; 3],
    radius: f32,
    height: f32,
    passes: usize,
    world: CollisionWorld<'_>,
) -> (SlideResult, bool) {
    let mut blocked = false;
    let mut floor_swept = false;
    if !world.tris.is_empty() {
        let dx = next_pos[0] - prev_pos[0];
        let dy = next_pos[1] - prev_pos[1];
        let move_xy = sqrtf_approx(dx * dx + dy * dy);
        // For fast steps or player (`passes >= 2`), run waist+shin ray pre-sweep; for slow 1-pass AI walk steps
        // (`move_xy < radius * 0.45`), sphere pushout + post-step `check_wall_segment` below guarantee zero clipping at 3x lower CPU!
        if (passes >= 2 || move_xy >= radius * 0.45) && move_xy > 1e-4 && move_xy < 4.0 {
            let inv = 1.0 / move_xy;
            let dir = [dx * inv, dy * inv, 0.0];
            let probe_len = move_xy + radius * 0.90;
            // Probe at waist height and shin height so characters never clip walls OR waist-high rails!
            let z_waist = prev_pos[2] + (height * 0.58).clamp(0.32, 0.46);
            let z_shin = prev_pos[2] + 0.24;
            let h1 = raycast_world([prev_pos[0], prev_pos[1], z_waist], dir, probe_len, world)
                .filter(|h| h.normal[2].abs() < 0.55);
            let h2 = raycast_world([prev_pos[0], prev_pos[1], z_shin], dir, probe_len, world)
                .filter(|h| h.normal[2].abs() < 0.55);
            let best_hit = match (h1, h2) {
                (Some(a), Some(b)) => Some(if a.t <= b.t { a } else { b }),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            if let Some(hit) = best_hit {
                if hit.t < move_xy + radius * 0.85 {
                    blocked = true;
                    // Orient wall normal in XY back toward prev_pos (handles both front and inverted-winding faces!)
                    let mut wnx = hit.normal[0];
                    let mut wny = hit.normal[1];
                    let wn_len = sqrtf_approx(wnx * wnx + wny * wny).max(1e-4);
                    wnx /= wn_len;
                    wny /= wn_len;
                    if wnx * dir[0] + wny * dir[1] > 0.0 {
                        wnx = -wnx;
                        wny = -wny;
                    }
                    let safe_t = (hit.t - radius * 0.94).max(0.0);
                    let mut cx = prev_pos[0] + dir[0] * safe_t;
                    let mut cy = prev_pos[1] + dir[1] * safe_t;
                    // Project remaining horizontal movement tangentially along the wall plane
                    let rem = (move_xy - safe_t).max(0.0);
                    let rem_dx = dir[0] * rem;
                    let rem_dy = dir[1] * rem;
                    let into = rem_dx * wnx + rem_dy * wny;
                    let sdx = rem_dx - wnx * into;
                    let sdy = rem_dy - wny * into;
                    let slide_len = sqrtf_approx(sdx * sdx + sdy * sdy);
                    if slide_len > 1e-4 {
                        let sdir = [sdx / slide_len, sdy / slide_len, 0.0];
                        let s_probe = slide_len + radius * 0.85;
                        if let Some(sh) = raycast_world([cx, cy, z_waist], sdir, s_probe, world)
                            .filter(|h| h.normal[2].abs() < 0.55)
                        {
                            let s_safe = (sh.t - radius * 0.94).max(0.0).min(slide_len);
                            cx += sdir[0] * s_safe;
                            cy += sdir[1] * s_safe;
                        } else {
                            cx += sdx;
                            cy += sdy;
                        }
                    }
                    next_pos[0] = cx;
                    next_pos[1] = cy;
                    let vn = vel[0] * wnx + vel[1] * wny;
                    if vn < 0.0 {
                        vel[0] -= wnx * vn;
                        vel[1] -= wny * vn;
                    }
                }
            }
        }

        // Swept 3D floor anti-tunneling guard: prevents fast falling bipeds, explosive `death_flying`
        // corpses, and high-speed diagonal hillside impacts from tunneling through thin single-sided
        // terrain/floor triangles in a single 30 Hz tick!
        let sdx = next_pos[0] - prev_pos[0];
        let sdy = next_pos[1] - prev_pos[1];
        let sdz = next_pos[2] - prev_pos[2];
        let sxy2 = sdx * sdx + sdy * sdy;
        if sdz < -0.02 || sxy2 > (radius * 0.45) * (radius * 0.45) {
            let orig = [prev_pos[0], prev_pos[1], prev_pos[2] + radius];
            let dest = [next_pos[0], next_pos[1], next_pos[2]];
            let seg = [dest[0] - orig[0], dest[1] - orig[1], dest[2] - orig[2]];
            let seg_len = sqrtf_approx(seg[0] * seg[0] + seg[1] * seg[1] + seg[2] * seg[2]);
            if seg_len > 1e-4 && seg_len < 6.0 {
                let sdir = [seg[0] / seg_len, seg[1] / seg_len, seg[2] / seg_len];
                if let Some(fhit) = raycast_world(orig, sdir, seg_len, world) {
                    if fhit.normal[2] >= 0.55 && fhit.t < seg_len {
                        if sdz < -0.10 {
                            // Steep downward impact: stop cleanly right on top of the crossed floor!
                            next_pos[0] = fhit.point[0];
                            next_pos[1] = fhit.point[1];
                            next_pos[2] = fhit.point[2] + 0.005;
                            if vel[2] < 0.0 {
                                vel[2] = 0.0;
                            }
                            floor_swept = true;
                        } else if fhit.point[2] <= prev_pos[2] + 0.45 {
                            // Shallow descent or fast horizontal impact into a rising slope/hillside:
                            // preserve XY motion and lift feet cleanly onto the terrain surface at `next_pos[0..2]`!
                            let top_z = prev_pos[2].max(fhit.point[2]) + radius + 0.35;
                            if let Some(dh) = raycast_world(
                                [next_pos[0], next_pos[1], top_z],
                                [0.0, 0.0, -1.0],
                                (top_z - next_pos[2]) + 0.25,
                                world,
                            ) {
                                if dh.normal[2] >= 0.55 && dh.point[2] > next_pos[2] && dh.point[2] <= prev_pos[2] + 0.65 {
                                    next_pos[2] = dh.point[2] + 0.005;
                                    if vel[2] < 0.0 {
                                        vel[2] = 0.0;
                                    }
                                    floor_swept = true;
                                }
                            } else {
                                next_pos[0] = fhit.point[0];
                                next_pos[1] = fhit.point[1];
                                next_pos[2] = fhit.point[2] + 0.005;
                                if vel[2] < 0.0 {
                                    vel[2] = 0.0;
                                }
                                floor_swept = true;
                            }
                        }
                    }
                }
            }
        }
    }

    let mut res = resolve_biped_collision_world(next_pos, vel, radius, height, passes.max(1), world);
    if floor_swept && res.vel[2] <= 0.05 {
        res.on_ground = true;
    }

    // Final airtight anti-tunneling verification against static BSP walls:
    // If multi-pass pushout in an acute corner still crossed a solid wall, reject horizontal crossing cleanly
    // AND re-clamp Z above the floor at `prev_pos[0..2]` so reverting XY on a hillside never embeds below terrain!
    if !world.tris.is_empty() {
        let fdx = res.pos[0] - prev_pos[0];
        let fdy = res.pos[1] - prev_pos[1];
        let fdist = sqrtf_approx(fdx * fdx + fdy * fdy);
        if fdist > 0.01 && fdist < 3.5 {
            if check_wall_segment(prev_pos, res.pos, world.without_props()).is_some() {
                res.pos[0] = prev_pos[0];
                res.pos[1] = prev_pos[1];
                res.vel[0] = 0.0;
                res.vel[1] = 0.0;
                if res.pos[2] < prev_pos[2] {
                    let probe_z = prev_pos[2] + radius;
                    let probe_len = (probe_z - res.pos[2]) + 0.08;
                    if let Some(fh) = raycast_world([prev_pos[0], prev_pos[1], probe_z], [0.0, 0.0, -1.0], probe_len, world) {
                        if fh.normal[2] >= 0.55 && fh.point[2] > res.pos[2] {
                            res.pos[2] = fh.point[2];
                            if res.vel[2] < 0.0 {
                                res.vel[2] = 0.0;
                            }
                            res.on_ground = true;
                        }
                    }
                }
                blocked = true;
            }
        }
    }
    (res, blocked)
}

pub fn resolve_biped_collision_world(
    mut pos: [f32; 3],
    mut vel: [f32; 3],
    radius: f32,
    height: f32,
    passes: usize,
    world: CollisionWorld<'_>,
) -> SlideResult {
    let Some(hdr) = world.header else {
        let mut res = resolve_biped_collision(pos, vel, radius, height, world.tris);
        if !world.prop_bytes.is_empty() {
            resolve_prop_collisions_grid(
                &mut res.pos,
                &mut res.vel,
                radius,
                height,
                &mut res.on_ground,
                world.prop_bytes,
                world.bsp_mask,
                world.prop_grid,
            );
        }
        return res;
    };
    let dim = hdr.grid_dim as i32;
    if dim <= 0 || world.cells.len() < (dim * dim) as usize {
        let mut res = resolve_biped_collision(pos, vel, radius, height, world.tris);
        if !world.prop_bytes.is_empty() {
            resolve_prop_collisions_grid(
                &mut res.pos,
                &mut res.vel,
                radius,
                height,
                &mut res.on_ground,
                world.prop_bytes,
                world.bsp_mask,
                world.prop_grid,
            );
        }
        return res;
    }

    let mut on_ground = false;
    let mut on_ladder = false;
    let r2 = radius * radius;
    let grab_r = radius + 0.14;
    let grab_r2 = grab_r * grab_r;
    let z_offsets = [radius, (height - radius).max(radius)];

    for _pass in 0..passes.max(1) {
        let gx0 = (((pos[0] - grab_r - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
        let gx1 = (((pos[0] + grab_r - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
        let gy0 = (((pos[1] - grab_r - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
        let gy1 = (((pos[1] + grab_r - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);

        for &z_off in &z_offsets {
            let mut center = [pos[0], pos[1], pos[2] + z_off];
            let cx_min = center[0] - grab_r;
            let cx_max = center[0] + grab_r;
            let cy_min = center[1] - grab_r;
            let cy_max = center[1] + grab_r;
            let cz_min = center[2] - grab_r;
            let cz_max = center[2] + grab_r;

            for gy in gy0..=gy1 {
                for gx in gx0..=gx1 {
                    let cell = world.cells[(gy * dim + gx) as usize];
                    let start = cell.start as usize;
                    let end = (start + cell.count as usize).min(world.tris.len());
                    for (rel_ti, tri) in world.tris[start..end].iter().enumerate() {
                        let abs_ti = (start + rel_ti) as u32;
                        if (tri.flags & COL_FLAG_BREAKABLE) != 0 && world.broken_glass.contains(&abs_ti) { continue; }
                        if (tri.v0[0] > cx_max && tri.v1[0] > cx_max && tri.v2[0] > cx_max)
                            || (tri.v0[0] < cx_min && tri.v1[0] < cx_min && tri.v2[0] < cx_min)
                            || (tri.v0[1] > cy_max && tri.v1[1] > cy_max && tri.v2[1] > cy_max)
                            || (tri.v0[1] < cy_min && tri.v1[1] < cy_min && tri.v2[1] < cy_min)
                            || (tri.v0[2] > cz_max && tri.v1[2] > cz_max && tri.v2[2] > cz_max)
                            || (tri.v0[2] < cz_min && tri.v1[2] < cz_min && tri.v2[2] < cz_min)
                        {
                            continue;
                        }
                        let is_climbable = (tri.flags & pack_format::COL_FLAG_CLIMBABLE) != 0;
                        let plane_dist = dot(tri.normal, center) + tri.d;
                        let max_dist = if is_climbable { grab_r } else { radius };
                        if plane_dist.abs() > max_dist {
                            continue;
                        }
                        let q = closest_point_on_triangle(center, tri.v0, tri.v1, tri.v2);
                        let diff = sub(center, q);
                        let dist_sq = dot(diff, diff);
                        if is_climbable && dist_sq < grab_r2 {
                            on_ladder = true;
                        }
                        if dist_sq < r2 && dist_sq > 1e-10 {
                            let dist = sqrtf_approx(dist_sq);
                            // In CW-wound retail Halo CE BSPs (`FrontFaceDirection::Clockwise`), `tri.normal`
                            // points INTO the solid, so walkable floors have `tri.normal[2] <= -0.55` while
                            // ceilings / overhanging rock banks have `tri.normal[2] >= +0.55`.
                            // Only rescue feet upward on true floor/slope triangles (`tri.normal[2] <= -0.55`);
                            // NEVER flip an overhang/ceiling normal into an upward elevator that shoves
                            // crouching players or bots up through canyon walls!
                            let is_feet = z_off <= radius + 1e-3;
                            let is_cw_floor = tri.normal[2] <= -0.55;
                            let up_n = [-tri.normal[0], -tri.normal[1], -tri.normal[2]];
                            let (n, pen) = if is_feet && is_cw_floor && vel[2] <= 0.1 && dot(diff, up_n) < 0.0 {
                                let signed_up = dot(sub(center, tri.v0), up_n);
                                (up_n, (radius - signed_up).clamp(0.0, radius * 2.0))
                            } else {
                                (scale(diff, 1.0 / dist), radius - dist)
                            };
                            if pen <= 1e-5 {
                                if n[2] >= 0.65 { on_ground = true; }
                                continue;
                            }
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
                            if (tri.flags & pack_format::COL_FLAG_CLIMBABLE) != 0 {
                                on_ladder = true;
                            }
                        }
                    }
                }
            }
        }
    }

    if !world.prop_bytes.is_empty() {
        resolve_prop_collisions_grid(
            &mut pos,
            &mut vel,
            radius,
            height,
            &mut on_ground,
            world.prop_bytes,
            world.bsp_mask,
            world.prop_grid,
        );
    }

    if !on_ground && vel[2] <= 0.1 {
        let gx = (((pos[0] - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
        let gy = (((pos[1] - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
        let cell = world.cells[(gy * dim + gx) as usize];
        let start = cell.start as usize;
        let end = (start + cell.count as usize).min(world.tris.len());
        let probe_origin = [pos[0], pos[1], pos[2] + radius];
        let mut best_t = radius + 0.06;
        let mut best_hit = raycast(probe_origin, [0.0, 0.0, -1.0], best_t, &world.tris[start..end]);
        if let Some(h) = best_hit {
            best_t = h.t;
        }
        if !world.prop_bytes.is_empty() {
            raycast_props_grid(
                probe_origin,
                [0.0, 0.0, -1.0],
                &mut best_t,
                &mut best_hit,
                world.prop_bytes,
                world.bsp_mask,
                world.prop_grid,
            );
        }
        if let Some(hit) = best_hit {
            if hit.normal[2].abs() >= 0.65 {
                pos[2] = hit.point[2];
                if vel[2] < 0.0 { vel[2] = 0.0; }
                on_ground = true;
            }
        }
    }

    SlideResult { pos, vel, on_ground, on_ladder }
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

    #[test]
    fn beavercreek_creek_crouch_walls_never_clip_or_fall_under_map() {
        extern crate std;
        let bsp_path = "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs/beavercreek/bsp0.hpak";
        let Ok(bsp_bytes) = std::fs::read(bsp_path) else { return };
        let hdr = pack_format::parse_header(&bsp_bytes).unwrap();
        let (chdr, cells, tris) = pack_format::pack_collision(&bsp_bytes, hdr).unwrap();
        let col = CollisionWorld::from_pack(chdr, cells, tris);

        // Start strictly on true CW playable floor (`tri.normal[2] < -0.55`) in the creek bed
        // and walk straight into BOTH canyon walls across the entire playable width.
        let mut issues = 0usize;
        for crouch in [false, true] {
            let h = if crouch { 0.48 } else { 0.70 };
            for dir_y in [-1.0f32, 1.0f32] {
                for xi in 0..=88 {
                    let x = 3.0 + xi as f32 * 0.25;
                    let start_y = 13.5f32;
                    let Some(fh) = raycast_world([x, start_y, 0.5], [0.0, 0.0, -1.0], 3.0, col) else {
                        continue;
                    };
                    // Skip starting positions inside solid rock/under ceilings.
                    let raw_n = tris[fh.tri_idx as usize].normal;
                    if raw_n[2] > -0.55 {
                        continue;
                    }
                    let mut pos = [x, start_y, fh.point[2]];
                    let mut vel = [0.0f32; 3];
                    for step in 0..240 {
                        let prev = pos;
                        vel[0] = 0.0;
                        vel[1] = dir_y * 2.1;
                        vel[2] -= 10.0 * (1.0 / 30.0);
                        let next = [
                            pos[0] + vel[0] * (1.0 / 30.0),
                            pos[1] + vel[1] * (1.0 / 30.0),
                            pos[2] + vel[2] * (1.0 / 30.0),
                        ];
                        let (res, _blk) = sweep_and_resolve_biped_world(pos, next, vel, 0.24, h, 2, col);
                        // Overhang teleport check: walking straight into a rock wall must never
                        // suddenly warp upward > 0.30 wu in 1 tick or fall below the creek bed (-1.45).
                        if res.pos[2] - prev[2] > 0.30 || res.pos[2] < -1.45 {
                            std::println!(
                                "CLIP crouch={crouch} dir_y={dir_y:+.0} x={x:.2} step={step}: ({:.2},{:.2},{:.2}) -> ({:.2},{:.2},{:.2}) gnd={}",
                                prev[0], prev[1], prev[2], res.pos[0], res.pos[1], res.pos[2], res.on_ground
                            );
                            issues += 1;
                            break;
                        }
                        pos = res.pos;
                        vel = res.vel;
                        if res.on_ground {
                            vel[2] = 0.0;
                        }
                    }
                }
            }
        }
        assert_eq!(issues, 0, "Battle Creek canyon walls had {issues} crouch/walk clipping failures!");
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

    let Some(hdr) = world.header else {
        let mut best_t = max_t;
        let mut best_hit = None;
        test_tri_slice(origin, dir, rx_min, rx_max, ry_min, ry_max, rz_min, rz_max, world.tris, 0, world.broken_glass, &mut best_t, &mut best_hit);
        if !world.prop_bytes.is_empty() {
            raycast_props_grid(origin, dir, &mut best_t, &mut best_hit, world.prop_bytes, world.bsp_mask, world.prop_grid);
        }
        return best_hit;
    };
    let dim = hdr.grid_dim as i32;
    if dim <= 0 || world.cells.len() < (dim * dim) as usize {
        let mut best_t = max_t;
        let mut best_hit = None;
        test_tri_slice(origin, dir, rx_min, rx_max, ry_min, ry_max, rz_min, rz_max, world.tris, 0, world.broken_glass, &mut best_t, &mut best_hit);
        if !world.prop_bytes.is_empty() {
            raycast_props_grid(origin, dir, &mut best_t, &mut best_hit, world.prop_bytes, world.bsp_mask, world.prop_grid);
        }
        return best_hit;
    }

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
                test_tri_slice(origin, dir, rx_min, rx_max, ry_min, ry_max, rz_min, rz_max, &world.tris[s..e], s as u32, world.broken_glass, &mut best_t, &mut best_hit);
            }
        }
        if !world.prop_bytes.is_empty() {
            raycast_props_grid(origin, dir, &mut best_t, &mut best_hit, world.prop_bytes, world.bsp_mask, world.prop_grid);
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
        test_tri_slice(origin, dir, rx_min, rx_max, ry_min, ry_max, rz_min, rz_max, &world.tris[s..e], s as u32, world.broken_glass, &mut best_t, &mut best_hit);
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
    if !world.prop_bytes.is_empty() {
        raycast_props_grid(origin, dir, &mut best_t, &mut best_hit, world.prop_bytes, world.bsp_mask, world.prop_grid);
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
    base_idx: u32,
    broken_glass: &[u32],
    best_t: &mut f32,
    best_hit: &mut Option<RayHit>,
) {
    for (local_i, tri) in tris.iter().enumerate() {
        let abs_ti = base_idx + local_i as u32;
        if (tri.flags & pack_format::COL_FLAG_BREAKABLE) != 0 && broken_glass.contains(&abs_ti) {
            continue;
        }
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
            let normal = if dot(dir, tri.normal) > 0.0 {
                [-tri.normal[0], -tri.normal[1], -tri.normal[2]]
            } else {
                tri.normal
            };
            *best_hit = Some(RayHit {
                t,
                point: [
                    origin[0] + dir[0] * t,
                    origin[1] + dir[1] * t,
                    origin[2] + dir[2] * t,
                ],
                normal,
                flags: tri.flags,
                tri_idx: abs_ti,
            });
        }
    }
}

/// Fast early-out line-of-sight occlusion test using 2D DDA across spatial grid cells.
/// Returns `true` as soon as ANY triangle blocks `[0, max_t]`.
#[inline]
fn tri_slice_blocks(
    origin: [f32; 3],
    dir: [f32; 3],
    max_t: f32,
    rx_min: f32,
    rx_max: f32,
    ry_min: f32,
    ry_max: f32,
    rz_min: f32,
    rz_max: f32,
    tris: &[PackCollisionTri],
    base_idx: u32,
    broken_glass: &[u32],
) -> bool {
    for (local_i, tri) in tris.iter().enumerate() {
        let abs_ti = base_idx + local_i as u32;
        if (tri.flags & pack_format::COL_FLAG_BREAKABLE) != 0 && broken_glass.contains(&abs_ti) {
            continue;
        }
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
    false
}

pub fn raycast_blocked_world(
    origin: [f32; 3],
    dir: [f32; 3],
    max_t: f32,
    world: CollisionWorld<'_>,
) -> bool {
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

    let bsp_blocked = if let Some(hdr) = world.header {
        let dim = hdr.grid_dim as i32;
        if dim <= 0 || world.cells.len() < (dim * dim) as usize {
            tri_slice_blocks(origin, dir, max_t, rx_min, rx_max, ry_min, ry_max, rz_min, rz_max, world.tris, 0, world.broken_glass)
        } else {
            let gx0 = (((rx_min - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
            let gx1 = (((rx_max - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
            let gy0 = (((ry_min - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
            let gy1 = (((ry_max - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
            let span = (gx1 - gx0 + 1) * (gy1 - gy0 + 1);
            if span <= 16 {
                let mut hit = false;
                'cell_scan: for gy in gy0..=gy1 {
                    for gx in gx0..=gx1 {
                        let cell = world.cells[(gy * dim + gx) as usize];
                        let s = cell.start as usize;
                        let e = (s + cell.count as usize).min(world.tris.len());
                        if tri_slice_blocks(origin, dir, max_t, rx_min, rx_max, ry_min, ry_max, rz_min, rz_max, &world.tris[s..e], s as u32, world.broken_glass) {
                            hit = true;
                            break 'cell_scan;
                        }
                    }
                }
                hit
            } else {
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

                let mut hit = false;
                for _ in 0..(dim * 2 + 2) {
                    let cell = world.cells[(cy * dim + cx) as usize];
                    let s = cell.start as usize;
                    let e = (s + cell.count as usize).min(world.tris.len());
                    if tri_slice_blocks(origin, dir, max_t, rx_min, rx_max, ry_min, ry_max, rz_min, rz_max, &world.tris[s..e], s as u32, world.broken_glass) {
                        hit = true;
                        break;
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
                hit
            }
        }
    } else {
        tri_slice_blocks(origin, dir, max_t, rx_min, rx_max, ry_min, ry_max, rz_min, rz_max, world.tris, 0, world.broken_glass)
    };
    if bsp_blocked {
        return true;
    }
    if !world.prop_bytes.is_empty() {
        return raycast_props_blocked_grid(origin, dir, max_t, world.prop_bytes, world.bsp_mask, world.prop_grid);
    }
    false
}

// ---------------------------------------------------------------------------
// Phase 10D/10E: Exact zero-alloc collision for cooked `props.hpak` scenery
// (rocks, boulders, crashed escape pod, pine tree trunks, crates, consoles,
// Cryo tubes, light bridge) + reusable OBB collision for Vehicles & Doors.
// ---------------------------------------------------------------------------

const INV_PROP_Q: f32 = 1.0 / 32767.0;

/// Build 3x3 orthogonal rotation basis `R = Rz(yaw) * Ry(pitch) * Rx(roll)` matching `prop_renderer.rs`.
/// Columns are `(R*x_hat, R*y_hat, R*z_hat)`.
#[inline]
pub fn prop_rot_basis(rot: [f32; 3]) -> [[f32; 3]; 3] {
    let (sy, cy) = crate::sim_sin_cos(rot[0]);
    let (sp, cp) = crate::sim_sin_cos(rot[1]);
    let (sr, cr) = crate::sim_sin_cos(rot[2]);
    // Column 0 = R * (1,0,0)
    let c0 = [cy * cp, sy * cp, -sp];
    // Column 1 = R * (0,1,0)
    let c1 = [cy * sp * sr - sy * cr, sy * sp * sr + cy * cr, cp * sr];
    // Column 2 = R * (0,0,1)
    let c2 = [cy * sp * cr + sy * sr, sy * sp * cr - cy * sr, cp * cr];
    [c0, c1, c2]
}

#[inline]
fn rot_local_to_world(r: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        r[0][0] * v[0] + r[1][0] * v[1] + r[2][0] * v[2],
        r[0][1] * v[0] + r[1][1] * v[1] + r[2][1] * v[2],
        r[0][2] * v[0] + r[1][2] * v[1] + r[2][2] * v[2],
    ]
}

#[inline]
fn rot_world_to_local(r: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        r[0][0] * v[0] + r[0][1] * v[1] + r[0][2] * v[2],
        r[1][0] * v[0] + r[1][1] * v[1] + r[1][2] * v[2],
        r[2][0] * v[0] + r[2][1] * v[1] + r[2][2] * v[2],
    ]
}

/// Returns `true` if this `PackPropPlacement` is a static solid collider (scenery or static machine).
#[inline]
fn is_static_solid_prop(pl: &pack_format::prop_pack::PackPropPlacement, m: &pack_format::prop_pack::PackPropModel) -> bool {
    use pack_format::prop_pack::*;
    if (pl.flags & PROP_FLAG_NOT_PLACED_AUTO) != 0 || m.radius < 0.24 {
        return false;
    }
    match pl.kind {
        PROP_KIND_SCENERY => {
            // Never treat unnamed static vehicle scenery (e.g. legacy MP `props.hpak` `scnr.vehicles`)
            // as solid boulders — drivable `world.vehicles` own their collision boxes!
            let is_static_drivable_veh = pl.name_index < 0
                && (m.flags & PROP_MODEL_VEHICLE) != 0
                && (m.flags & (PROP_MODEL_CRASH_POD | PROP_MODEL_AIRCRAFT)) == 0
                && m.radius >= 1.2;
            !is_static_drivable_veh
        }
        PROP_KIND_MACHINE => match pl.subtype {
            MACH_SUB_CRYOTUBE | MACH_SUB_SHIELD_PAD => true,
            // Walkable light bridge is flat (scale.z <= 20), whereas vertical beam emitters (177 wu tall) are non-solid!
            MACH_SUB_BRIDGE_OR_BEAM => m.scale[2] <= 20.0,
            MACH_SUB_DECOR => m.radius >= 0.40,
            _ => false,
        },
        _ => false,
    }
}

/// Classify a prop model's collision shape from its cooked parts (100% data-driven):
/// - `(true, false)`  => solid opaque triangle mesh (rocks, boulders, escape pod, crates, consoles, Cryo tubes)
/// - `(false, true)`  => tall alpha-test tree (solid narrow wooden trunk cylinder, walk through canopy!)
/// - `(false, false)` => non-solid (additive beam emitter, glass decal, tiny foliage)
#[inline]
fn classify_prop_model(
    prop_bytes: &[u8],
    m: &pack_format::prop_pack::PackPropModel,
) -> (bool, bool) {
    use pack_format::prop_pack::{
        prop_parts, PROP_BLEND_ALPHA_TEST, PROP_BLEND_OPAQUE, PROP_MODEL_BILLBOARD_LAST,
    };
    let mut has_opaque = false;
    let mut has_alpha_test = false;
    for part in prop_parts(prop_bytes, m) {
        if part.vert_count < 3 {
            continue;
        }
        if part.blend == PROP_BLEND_OPAQUE {
            has_opaque = true;
        } else if part.blend == PROP_BLEND_ALPHA_TEST {
            has_alpha_test = true;
        }
    }
    // Tall outdoor trees with billboard LOD + alpha-test canopy (e.g. b30 palms, Blood Gulch trees, a30 pines):
    // use a slim wooden trunk cylinder instead of treating a 7-wu leafy canopy as a 278-tri solid mesh!
    if (m.flags & PROP_MODEL_BILLBOARD_LAST) != 0 && has_alpha_test && m.scale[2] >= 2.0 {
        (false, true)
    } else if has_opaque {
        (true, false)
    } else if has_alpha_test && m.scale[2] > 1.5 * m.scale[0].max(m.scale[1]) {
        (false, true)
    } else {
        (false, false)
    }
}

/// Exact zero-alloc capsule collision against all solid static props in `props.hpak`.
/// Fast broad-phase cylinder/AABB prop collision for AI bipeds (avoids 1000-tri Pelican/rock
/// scans x 25 AI per tick on PSP-3000 while keeping AI solidly blocked by trunks, rocks & cover!).
pub fn resolve_prop_collisions_fast(
    pos: &mut [f32; 3],
    vel: &mut [f32; 3],
    radius: f32,
    height: f32,
    prop_bytes: &[u8],
    bsp_mask: u16,
) {
    use pack_format::prop_pack::{parse_prop_header, prop_models, prop_placements};
    let Some(hdr) = parse_prop_header(prop_bytes) else {
        return;
    };
    let models = prop_models(prop_bytes, hdr);
    let placements = prop_placements(prop_bytes, hdr);
    let r = radius.clamp(0.14, 0.22);
    for pl in placements {
        if pl.kind >= 2 || (pl.bsp_mask & bsp_mask) == 0 || pl.model_index == u16::MAX {
            continue;
        }
        let quick_r = pl.radius + r + 0.5;
        let dx = pos[0] - pl.pos[0];
        if dx.abs() > quick_r { continue; }
        let dy = pos[1] - pl.pos[1];
        if dy.abs() > quick_r { continue; }
        let Some(m) = models.get(pl.model_index as usize) else { continue };
        if !is_static_solid_prop(pl, m) { continue; }
        let z_lo = pl.pos[2] + m.center[2] - m.scale[2] - 0.25;
        let z_hi = pl.pos[2] + m.center[2] + m.scale[2];
        if pos[2] + height < z_lo || pos[2] > z_hi { continue; }
        // Keep cylinder slim so AI still weave around boulders/trees cleanly
        let cyl_r = (m.scale[0].min(m.scale[1]) * 0.42).clamp(0.18, 1.35);
        let cx = pl.pos[0] + m.center[0];
        let cy = pl.pos[1] + m.center[1];
        let rx = pos[0] - cx;
        let ry = pos[1] - cy;
        let min_d = cyl_r + r;
        let d2 = rx * rx + ry * ry;
        if d2 < min_d * min_d {
            let d = sqrtf_approx(d2);
            let (nx, ny) = if d > 1e-4 { (rx / d, ry / d) } else { (1.0, 0.0) };
            let push = min_d - d;
            pos[0] += nx * push;
            pos[1] += ny * push;
            let vn = vel[0] * nx + vel[1] * ny;
            if vn < 0.0 {
                vel[0] -= nx * vn;
                vel[1] -= ny * vn;
            }
        }
    }
}

pub fn resolve_prop_collisions(
    pos: &mut [f32; 3],
    vel: &mut [f32; 3],
    radius: f32,
    height: f32,
    on_ground: &mut bool,
    prop_bytes: &[u8],
    bsp_mask: u16,
) {
    use pack_format::prop_pack::{
        parse_prop_header, prop_models, prop_parts, prop_placements, prop_verts, PROP_BLEND_OPAQUE,
    };
    let Some(hdr) = parse_prop_header(prop_bytes) else {
        return;
    };
    let models = prop_models(prop_bytes, hdr);
    let placements = prop_placements(prop_bytes, hdr);
    // Match Halo CE's nimble cyborg prop-clearance capsule (0.18 wu radius, 0.58 wu doorway headroom)
    // so narrow ship doorways (like a30's Bumblebee escape pod) remain cleanly walkable while rocks/walls block solidly!
    let radius = if radius < 0.40 { (radius * 0.80).clamp(0.14, 0.18) } else { radius };
    let r2 = radius * radius;
    let prop_h = height.min(0.58);
    let z_offsets = [radius, (prop_h - radius).max(radius)];

    for pl in placements {
        if pl.kind >= 2 || (pl.bsp_mask & bsp_mask) == 0 || pl.model_index == u16::MAX {
            continue;
        }
        // Fast 2D reject before model lookup (pl.radius covers the placement hull)
        let quick_r = pl.radius + radius + 2.5;
        let dx0 = pos[0] - pl.pos[0];
        if dx0.abs() > quick_r {
            continue;
        }
        let dy0 = pos[1] - pl.pos[1];
        if dy0.abs() > quick_r {
            continue;
        }
        let Some(m) = models.get(pl.model_index as usize) else {
            continue;
        };
        if !is_static_solid_prop(pl, m) {
            continue;
        }
        let broad_r = m.radius + m.center[0].abs() + m.center[1].abs() + radius + 1.0;
        let dz0 = pos[2] - (pl.pos[2] + m.center[2]);
        if dx0 * dx0 + dy0 * dy0 > broad_r * broad_r || dz0.abs() > m.scale[2] + height + 1.0 {
            continue;
        }

        let (has_opaque, is_tree) = classify_prop_model(prop_bytes, m);
        if is_tree {
            // Solid vertical wooden trunk cylinder; outer pine branches remain walkthrough
            let z_lo = pl.pos[2] - 0.5;
            let z_hi = pl.pos[2] + m.center[2] + m.scale[2];
            if pos[2] + height < z_lo || pos[2] > z_hi {
                continue;
            }
            let trunk_r = (m.scale[0].min(m.scale[1]) * 0.14).clamp(0.16, 0.28);
            let min_d = trunk_r + radius;
            let d2 = dx0 * dx0 + dy0 * dy0;
            if d2 < min_d * min_d {
                let d = sqrtf_approx(d2);
                let (nx, ny) = if d > 1e-4 { (dx0 / d, dy0 / d) } else { (1.0, 0.0) };
                let push = min_d - d;
                pos[0] += nx * push;
                pos[1] += ny * push;
                let vn = vel[0] * nx + vel[1] * ny;
                if vn < 0.0 {
                    vel[0] -= nx * vn;
                    vel[1] -= ny * vn;
                }
            }
            continue;
        }
        if !has_opaque {
            continue;
        }

        let basis = prop_rot_basis(pl.rot);
        let sx = m.scale[0];
        let sy = m.scale[1];
        let sz = m.scale[2];
        let inv_qx = if sx > 1e-5 { 32767.0 / sx } else { 0.0 };
        let inv_qy = if sy > 1e-5 { 32767.0 / sy } else { 0.0 };
        let inv_qz = if sz > 1e-5 { 32767.0 / sz } else { 0.0 };
        let sx_q = sx * INV_PROP_Q;
        let sy_q = sy * INV_PROP_Q;
        let sz_q = sz * INV_PROP_Q;

        for &z_off in &z_offsets {
            let rel = [pos[0] - pl.pos[0], pos[1] - pl.pos[1], pos[2] + z_off - pl.pos[2]];
            let mut lcenter = rot_world_to_local(&basis, rel);
            // Local-space AABB reject
            if (lcenter[0] - m.center[0]).abs() > sx + radius + 0.05
                || (lcenter[1] - m.center[1]).abs() > sy + radius + 0.05
                || (lcenter[2] - m.center[2]).abs() > sz + radius + 0.05
            {
                continue;
            }

            // Compute quantized i16 AABB once per sphere for fast integer triangle rejection
            let qx0 = (((lcenter[0] - radius - m.center[0]) * inv_qx) as i32 - 2).clamp(-32768, 32767);
            let qx1 = (((lcenter[0] + radius - m.center[0]) * inv_qx) as i32 + 2).clamp(-32768, 32767);
            let qy0 = (((lcenter[1] - radius - m.center[1]) * inv_qy) as i32 - 2).clamp(-32768, 32767);
            let qy1 = (((lcenter[1] + radius - m.center[1]) * inv_qy) as i32 + 2).clamp(-32768, 32767);
            let qz0 = (((lcenter[2] - radius - m.center[2]) * inv_qz) as i32 - 2).clamp(-32768, 32767);
            let qz1 = (((lcenter[2] + radius - m.center[2]) * inv_qz) as i32 + 2).clamp(-32768, 32767);

            for part in prop_parts(prop_bytes, m) {
                if part.blend != PROP_BLEND_OPAQUE {
                    continue;
                }
                let verts = prop_verts(prop_bytes, part);
                let tri_count = verts.len() / 3;
                for ti in 0..tri_count {
                    let a = &verts[ti * 3];
                    let b = &verts[ti * 3 + 1];
                    let c = &verts[ti * 3 + 2];
                    let ax = a.x as i32; let bx = b.x as i32; let cx = c.x as i32;
                    if (ax > qx1 && bx > qx1 && cx > qx1) || (ax < qx0 && bx < qx0 && cx < qx0) {
                        continue;
                    }
                    let ay = a.y as i32; let by = b.y as i32; let cy = c.y as i32;
                    if (ay > qy1 && by > qy1 && cy > qy1) || (ay < qy0 && by < qy0 && cy < qy0) {
                        continue;
                    }
                    let az = a.z as i32; let bz = b.z as i32; let cz = c.z as i32;
                    if (az > qz1 && bz > qz1 && cz > qz1) || (az < qz0 && bz < qz0 && cz < qz0) {
                        continue;
                    }
                    let v0 = [m.center[0] + (a.x as f32) * sx_q, m.center[1] + (a.y as f32) * sy_q, m.center[2] + (a.z as f32) * sz_q];
                    let v1 = [m.center[0] + (b.x as f32) * sx_q, m.center[1] + (b.y as f32) * sy_q, m.center[2] + (b.z as f32) * sz_q];
                    let v2 = [m.center[0] + (c.x as f32) * sx_q, m.center[1] + (c.y as f32) * sy_q, m.center[2] + (c.z as f32) * sz_q];
                    // PSP GE FrontFace=Clockwise => visible front normal is cross(v2-v0, v1-v0).
                    // Skip invisible back-faces so hollow ship hulls (a30 escape pod) never trap the player on invisible walls!
                    let fnrm = cross(sub(v2, v0), sub(v1, v0));
                    if dot(sub(lcenter, v0), fnrm) < -0.01 {
                        continue;
                    }
                    let q = closest_point_on_triangle(lcenter, v0, v1, v2);
                    let diff = sub(lcenter, q);
                    let dist_sq = dot(diff, diff);
                    if dist_sq < r2 && dist_sq > 1e-10 {
                        let dist = sqrtf_approx(dist_sq);
                        let pen = radius - dist;
                        let ln = scale(diff, 1.0 / dist);
                        let wn = rot_local_to_world(&basis, ln);
                        if pen <= 1e-5 {
                            if wn[2] >= 0.65 {
                                *on_ground = true;
                            }
                            continue;
                        }
                        // Halo CE step-up (~0.16 wu): smoothly step over low doorway sills (escape pod lip) & small rock ledges
                        if z_off <= radius + 1e-3 && wn[2] < 0.65 {
                            let wq = rot_local_to_world(&basis, q);
                            let contact_z = pl.pos[2] + wq[2];
                            let step_dz = contact_z - pos[2];
                            if step_dz > 0.0 && step_dz <= 0.16 {
                                pos[2] = contact_z;
                                let lstep = rot_world_to_local(&basis, [0.0, 0.0, step_dz]);
                                lcenter[0] += lstep[0];
                                lcenter[1] += lstep[1];
                                lcenter[2] += lstep[2];
                                if vel[2] < 0.0 { vel[2] = 0.0; }
                                *on_ground = true;
                                continue;
                            }
                        }
                        lcenter[0] += ln[0] * pen;
                        lcenter[1] += ln[1] * pen;
                        lcenter[2] += ln[2] * pen;
                        pos[0] += wn[0] * pen;
                        pos[1] += wn[1] * pen;
                        pos[2] += wn[2] * pen;
                        let vn = dot(*vel, wn);
                        if vn < 0.0 {
                            vel[0] -= wn[0] * vn;
                            vel[1] -= wn[1] * vn;
                            vel[2] -= wn[2] * vn;
                        }
                        if wn[2] >= 0.65 {
                            *on_ground = true;
                        }
                    }
                }
            }
        }
    }
}

/// Raycast against all solid static props (opaque meshes + pine tree trunks) in `props.hpak`.
pub fn raycast_props(
    origin: [f32; 3],
    dir: [f32; 3],
    best_t: &mut f32,
    best_hit: &mut Option<RayHit>,
    prop_bytes: &[u8],
    bsp_mask: u16,
) {
    use pack_format::prop_pack::{
        parse_prop_header, prop_models, prop_parts, prop_placements, prop_verts, PROP_BLEND_OPAQUE,
    };
    let Some(hdr) = parse_prop_header(prop_bytes) else {
        return;
    };
    let models = prop_models(prop_bytes, hdr);
    let placements = prop_placements(prop_bytes, hdr);

    let end_p = [
        origin[0] + dir[0] * (*best_t),
        origin[1] + dir[1] * (*best_t),
        origin[2] + dir[2] * (*best_t),
    ];
    let rx_lo = origin[0].min(end_p[0]);
    let rx_hi = origin[0].max(end_p[0]);
    let ry_lo = origin[1].min(end_p[1]);
    let ry_hi = origin[1].max(end_p[1]);

    for pl in placements {
        if pl.kind >= 2 || (pl.bsp_mask & bsp_mask) == 0 || pl.model_index == u16::MAX {
            continue;
        }
        let qr = pl.radius + 0.6;
        if pl.pos[0] + qr < rx_lo || pl.pos[0] - qr > rx_hi || pl.pos[1] + qr < ry_lo || pl.pos[1] - qr > ry_hi {
            continue;
        }
        let Some(m) = models.get(pl.model_index as usize) else {
            continue;
        };
        if !is_static_solid_prop(pl, m) {
            continue;
        }
        let center_mag = m.center[0].abs() + m.center[1].abs() + m.center[2].abs();
        let broad_r = m.radius + center_mag + 0.5;
        let oc = [pl.pos[0] - origin[0], pl.pos[1] - origin[1], pl.pos[2] - origin[2]];
        let proj = dot(oc, dir);
        if proj < -broad_r || proj > *best_t + broad_r {
            continue;
        }
        let clamped_t = proj.clamp(0.0, *best_t);
        let px = origin[0] + dir[0] * clamped_t - pl.pos[0];
        let py = origin[1] + dir[1] * clamped_t - pl.pos[1];
        let pz = origin[2] + dir[2] * clamped_t - pl.pos[2];
        if px * px + py * py + pz * pz > broad_r * broad_r {
            continue;
        }

        let (has_opaque, is_tree) = classify_prop_model(prop_bytes, m);
        if is_tree {
            // 2D ray vs vertical cylinder trunk
            let trunk_r = (m.scale[0].min(m.scale[1]) * 0.14).clamp(0.16, 0.28);
            let a = dir[0] * dir[0] + dir[1] * dir[1];
            if a > 1e-8 {
                let fx = origin[0] - pl.pos[0];
                let fy = origin[1] - pl.pos[1];
                let b = 2.0 * (fx * dir[0] + fy * dir[1]);
                let c = fx * fx + fy * fy - trunk_r * trunk_r;
                let disc = b * b - 4.0 * a * c;
                if disc >= 0.0 {
                    let t = (-b - sqrtf_approx(disc)) / (2.0 * a);
                    if t > 1e-4 && t < *best_t {
                        let hz = origin[2] + dir[2] * t;
                        if hz >= pl.pos[2] - 0.5 && hz <= pl.pos[2] + m.center[2] + m.scale[2] {
                            let hx = origin[0] + dir[0] * t;
                            let hy = origin[1] + dir[1] * t;
                            let nx = hx - pl.pos[0];
                            let ny = hy - pl.pos[1];
                            let nl = sqrtf_approx(nx * nx + ny * ny).max(1e-4);
                            *best_t = t;
                            *best_hit = Some(RayHit {
                                t,
                                point: [hx, hy, hz],
                                normal: [nx / nl, ny / nl, 0.0],
                                flags: 0,
                                tri_idx: u32::MAX,
                            });
                        }
                    }
                }
            }
            continue;
        }
        if !has_opaque {
            continue;
        }

        let basis = prop_rot_basis(pl.rot);
        let lorig = rot_world_to_local(&basis, sub(origin, pl.pos));
        let ldir = rot_world_to_local(&basis, dir);

        // Local ray vs model AABB slab test
        let bmin = [m.center[0] - m.scale[0], m.center[1] - m.scale[1], m.center[2] - m.scale[2]];
        let bmax = [m.center[0] + m.scale[0], m.center[1] + m.scale[1], m.center[2] + m.scale[2]];
        let Some((t_enter, t_exit)) = ray_aabb_interval(lorig, ldir, bmin, bmax, *best_t) else {
            continue;
        };

        let sx = m.scale[0];
        let sy = m.scale[1];
        let sz = m.scale[2];
        let inv_qx = if sx > 1e-5 { 32767.0 / sx } else { 0.0 };
        let inv_qy = if sy > 1e-5 { 32767.0 / sy } else { 0.0 };
        let inv_qz = if sz > 1e-5 { 32767.0 / sz } else { 0.0 };
        let sx_q = sx * INV_PROP_Q;
        let sy_q = sy * INV_PROP_Q;
        let sz_q = sz * INV_PROP_Q;

        let p0 = [lorig[0] + ldir[0] * t_enter, lorig[1] + ldir[1] * t_enter, lorig[2] + ldir[2] * t_enter];
        let p1 = [lorig[0] + ldir[0] * t_exit, lorig[1] + ldir[1] * t_exit, lorig[2] + ldir[2] * t_exit];
        let qx0 = (((p0[0].min(p1[0]) - m.center[0]) * inv_qx) as i32 - 2).clamp(-32768, 32767);
        let qx1 = (((p0[0].max(p1[0]) - m.center[0]) * inv_qx) as i32 + 2).clamp(-32768, 32767);
        let qy0 = (((p0[1].min(p1[1]) - m.center[1]) * inv_qy) as i32 - 2).clamp(-32768, 32767);
        let qy1 = (((p0[1].max(p1[1]) - m.center[1]) * inv_qy) as i32 + 2).clamp(-32768, 32767);
        let qz0 = (((p0[2].min(p1[2]) - m.center[2]) * inv_qz) as i32 - 2).clamp(-32768, 32767);
        let qz1 = (((p0[2].max(p1[2]) - m.center[2]) * inv_qz) as i32 + 2).clamp(-32768, 32767);

        for part in prop_parts(prop_bytes, m) {
            if part.blend != PROP_BLEND_OPAQUE {
                continue;
            }
            let verts = prop_verts(prop_bytes, part);
            let tri_count = verts.len() / 3;
            for ti in 0..tri_count {
                let a = &verts[ti * 3];
                let b = &verts[ti * 3 + 1];
                let c = &verts[ti * 3 + 2];
                let ax = a.x as i32; let bx = b.x as i32; let cx = c.x as i32;
                if (ax > qx1 && bx > qx1 && cx > qx1) || (ax < qx0 && bx < qx0 && cx < qx0) {
                    continue;
                }
                let ay = a.y as i32; let by = b.y as i32; let cy = c.y as i32;
                if (ay > qy1 && by > qy1 && cy > qy1) || (ay < qy0 && by < qy0 && cy < qy0) {
                    continue;
                }
                let az = a.z as i32; let bz = b.z as i32; let cz = c.z as i32;
                if (az > qz1 && bz > qz1 && cz > qz1) || (az < qz0 && bz < qz0 && cz < qz0) {
                    continue;
                }
                let v0 = [m.center[0] + (a.x as f32) * sx_q, m.center[1] + (a.y as f32) * sy_q, m.center[2] + (a.z as f32) * sz_q];
                let v1 = [m.center[0] + (b.x as f32) * sx_q, m.center[1] + (b.y as f32) * sy_q, m.center[2] + (b.z as f32) * sz_q];
                let v2 = [m.center[0] + (c.x as f32) * sx_q, m.center[1] + (c.y as f32) * sy_q, m.center[2] + (c.z as f32) * sz_q];
                let e1 = sub(v1, v0);
                let e2 = sub(v2, v0);
                let pv = cross(ldir, e2);
                let det = dot(e1, pv);
                if det.abs() < 1e-6 {
                    continue;
                }
                let inv_det = 1.0 / det;
                let tvec = sub(lorig, v0);
                let u = dot(tvec, pv) * inv_det;
                if u < 0.0 || u > 1.0 {
                    continue;
                }
                let qv = cross(tvec, e1);
                let v = dot(ldir, qv) * inv_det;
                if v < 0.0 || u + v > 1.0 {
                    continue;
                }
                let t = dot(e2, qv) * inv_det;
                if t > 1e-4 && t < *best_t {
                    let mut ln = cross(e1, e2);
                    let nlen = sqrtf_approx(dot(ln, ln));
                    if nlen > 1e-6 {
                        ln = scale(ln, 1.0 / nlen);
                    } else {
                        ln = [0.0, 0.0, 1.0];
                    }
                    if dot(ln, ldir) > 0.0 {
                        ln = [-ln[0], -ln[1], -ln[2]];
                    }
                    let wn = rot_local_to_world(&basis, ln);
                    *best_t = t;
                    *best_hit = Some(RayHit {
                        t,
                        point: [origin[0] + dir[0] * t, origin[1] + dir[1] * t, origin[2] + dir[2] * t],
                        normal: wn,
                        flags: 0,
                        tri_idx: u32::MAX,
                    });
                }
            }
        }
    }
}

/// Fast early-out occlusion check against all solid static props (rocks, boulders, crates,
/// Covenant barriers, opaque structures, and solid wooden tree trunks — NEVER leaf canopies/bushes).
pub fn raycast_props_blocked(
    origin: [f32; 3],
    dir: [f32; 3],
    max_t: f32,
    prop_bytes: &[u8],
    bsp_mask: u16,
) -> bool {
    use pack_format::prop_pack::{
        parse_prop_header, prop_models, prop_parts, prop_placements, prop_verts, PROP_BLEND_OPAQUE,
    };
    let Some(hdr) = parse_prop_header(prop_bytes) else {
        return false;
    };
    let models = prop_models(prop_bytes, hdr);
    let placements = prop_placements(prop_bytes, hdr);

    let end_p = [
        origin[0] + dir[0] * max_t,
        origin[1] + dir[1] * max_t,
        origin[2] + dir[2] * max_t,
    ];
    let rx_lo = origin[0].min(end_p[0]);
    let rx_hi = origin[0].max(end_p[0]);
    let ry_lo = origin[1].min(end_p[1]);
    let ry_hi = origin[1].max(end_p[1]);

    for pl in placements {
        if pl.kind >= 2 || (pl.bsp_mask & bsp_mask) == 0 || pl.model_index == u16::MAX {
            continue;
        }
        let qr = pl.radius + 0.6;
        if pl.pos[0] + qr < rx_lo || pl.pos[0] - qr > rx_hi || pl.pos[1] + qr < ry_lo || pl.pos[1] - qr > ry_hi {
            continue;
        }
        let Some(m) = models.get(pl.model_index as usize) else {
            continue;
        };
        if !is_static_solid_prop(pl, m) {
            continue;
        }
        let center_mag = m.center[0].abs() + m.center[1].abs() + m.center[2].abs();
        let broad_r = m.radius + center_mag + 0.5;
        let oc = [pl.pos[0] - origin[0], pl.pos[1] - origin[1], pl.pos[2] - origin[2]];
        let proj = dot(oc, dir);
        if proj < -broad_r || proj > max_t + broad_r {
            continue;
        }
        let clamped_t = proj.clamp(0.0, max_t);
        let px = origin[0] + dir[0] * clamped_t - pl.pos[0];
        let py = origin[1] + dir[1] * clamped_t - pl.pos[1];
        let pz = origin[2] + dir[2] * clamped_t - pl.pos[2];
        if px * px + py * py + pz * pz > broad_r * broad_r {
            continue;
        }

        let (has_opaque, is_tree) = classify_prop_model(prop_bytes, m);
        if is_tree {
            let trunk_r = (m.scale[0].min(m.scale[1]) * 0.14).clamp(0.16, 0.28);
            let a = dir[0] * dir[0] + dir[1] * dir[1];
            if a > 1e-8 {
                let fx = origin[0] - pl.pos[0];
                let fy = origin[1] - pl.pos[1];
                let b = 2.0 * (fx * dir[0] + fy * dir[1]);
                let c = fx * fx + fy * fy - trunk_r * trunk_r;
                let disc = b * b - 4.0 * a * c;
                if disc >= 0.0 {
                    let t = (-b - sqrtf_approx(disc)) / (2.0 * a);
                    if t > 1e-4 && t < max_t {
                        let hz = origin[2] + dir[2] * t;
                        if hz >= pl.pos[2] - 0.5 && hz <= pl.pos[2] + m.center[2] + m.scale[2] {
                            return true;
                        }
                    }
                }
            }
            continue;
        }
        if !has_opaque {
            continue;
        }

        let basis = prop_rot_basis(pl.rot);
        let lorig = rot_world_to_local(&basis, sub(origin, pl.pos));
        let ldir = rot_world_to_local(&basis, dir);
        let bmin = [m.center[0] - m.scale[0], m.center[1] - m.scale[1], m.center[2] - m.scale[2]];
        let bmax = [m.center[0] + m.scale[0], m.center[1] + m.scale[1], m.center[2] + m.scale[2]];
        let Some((t_enter, t_exit)) = ray_aabb_interval(lorig, ldir, bmin, bmax, max_t) else {
            continue;
        };

        let sx = m.scale[0];
        let sy = m.scale[1];
        let sz = m.scale[2];
        let inv_qx = if sx > 1e-5 { 32767.0 / sx } else { 0.0 };
        let inv_qy = if sy > 1e-5 { 32767.0 / sy } else { 0.0 };
        let inv_qz = if sz > 1e-5 { 32767.0 / sz } else { 0.0 };
        let sx_q = sx * INV_PROP_Q;
        let sy_q = sy * INV_PROP_Q;
        let sz_q = sz * INV_PROP_Q;

        let p0 = [lorig[0] + ldir[0] * t_enter, lorig[1] + ldir[1] * t_enter, lorig[2] + ldir[2] * t_enter];
        let p1 = [lorig[0] + ldir[0] * t_exit, lorig[1] + ldir[1] * t_exit, lorig[2] + ldir[2] * t_exit];
        let qx0 = (((p0[0].min(p1[0]) - m.center[0]) * inv_qx) as i32 - 2).clamp(-32768, 32767);
        let qx1 = (((p0[0].max(p1[0]) - m.center[0]) * inv_qx) as i32 + 2).clamp(-32768, 32767);
        let qy0 = (((p0[1].min(p1[1]) - m.center[1]) * inv_qy) as i32 - 2).clamp(-32768, 32767);
        let qy1 = (((p0[1].max(p1[1]) - m.center[1]) * inv_qy) as i32 + 2).clamp(-32768, 32767);
        let qz0 = (((p0[2].min(p1[2]) - m.center[2]) * inv_qz) as i32 - 2).clamp(-32768, 32767);
        let qz1 = (((p0[2].max(p1[2]) - m.center[2]) * inv_qz) as i32 + 2).clamp(-32768, 32767);

        for part in prop_parts(prop_bytes, m) {
            if part.blend != PROP_BLEND_OPAQUE {
                continue;
            }
            let verts = prop_verts(prop_bytes, part);
            let tri_count = verts.len() / 3;
            for ti in 0..tri_count {
                let a = &verts[ti * 3];
                let b = &verts[ti * 3 + 1];
                let c = &verts[ti * 3 + 2];
                let ax = a.x as i32; let bx = b.x as i32; let cx = c.x as i32;
                if (ax > qx1 && bx > qx1 && cx > qx1) || (ax < qx0 && bx < qx0 && cx < qx0) {
                    continue;
                }
                let ay = a.y as i32; let by = b.y as i32; let cy = c.y as i32;
                if (ay > qy1 && by > qy1 && cy > qy1) || (ay < qy0 && by < qy0 && cy < qy0) {
                    continue;
                }
                let az = a.z as i32; let bz = b.z as i32; let cz = c.z as i32;
                if (az > qz1 && bz > qz1 && cz > qz1) || (az < qz0 && bz < qz0 && cz < qz0) {
                    continue;
                }
                let v0 = [m.center[0] + (a.x as f32) * sx_q, m.center[1] + (a.y as f32) * sy_q, m.center[2] + (a.z as f32) * sz_q];
                let v1 = [m.center[0] + (b.x as f32) * sx_q, m.center[1] + (b.y as f32) * sy_q, m.center[2] + (b.z as f32) * sz_q];
                let v2 = [m.center[0] + (c.x as f32) * sx_q, m.center[1] + (c.y as f32) * sy_q, m.center[2] + (c.z as f32) * sz_q];
                let e1 = sub(v1, v0);
                let e2 = sub(v2, v0);
                let pv = cross(ldir, e2);
                let det = dot(e1, pv);
                if det.abs() < 1e-6 {
                    continue;
                }
                let inv_det = 1.0 / det;
                let tvec = sub(lorig, v0);
                let u = dot(tvec, pv) * inv_det;
                if u < 0.0 || u > 1.0 {
                    continue;
                }
                let qv = cross(tvec, e1);
                let v = dot(ldir, qv) * inv_det;
                if v < 0.0 || u + v > 1.0 {
                    continue;
                }
                let t = dot(e2, qv) * inv_det;
                if t > 1e-4 && t < max_t {
                    return true;
                }
            }
        }
    }
    false
}

#[inline]
fn ray_aabb_interval(
    orig: [f32; 3],
    dir: [f32; 3],
    bmin: [f32; 3],
    bmax: [f32; 3],
    max_t: f32,
) -> Option<(f32, f32)> {
    let mut tmin = 0.0f32;
    let mut tmax = max_t;
    for a in 0..3 {
        if dir[a].abs() < 1e-7 {
            if orig[a] < bmin[a] || orig[a] > bmax[a] {
                return None;
            }
        } else {
            let inv = 1.0 / dir[a];
            let mut t0 = (bmin[a] - orig[a]) * inv;
            let mut t1 = (bmax[a] - orig[a]) * inv;
            if t0 > t1 {
                core::mem::swap(&mut t0, &mut t1);
            }
            if t0 > tmin { tmin = t0; }
            if t1 < tmax { tmax = t1; }
            if tmax < tmin {
                return None;
            }
        }
    }
    Some((tmin, tmax))
}

/// Resolve a vertical biped capsule against a yaw-oriented bounding box (used for Vehicles & Closed Doors).
/// Supports standing cleanly on top (`on_ground = true`) as well as solid side blocking.
pub fn resolve_capsule_vs_obb(
    pos: &mut [f32; 3],
    vel: &mut [f32; 3],
    radius: f32,
    height: f32,
    on_ground: &mut bool,
    box_pos: [f32; 3],
    box_yaw: f32,
    local_center: [f32; 3],
    local_half: [f32; 3],
) {
    let (sy, cy) = crate::sim_sin_cos(box_yaw);
    let bmin = [
        local_center[0] - local_half[0],
        local_center[1] - local_half[1],
        local_center[2] - local_half[2],
    ];
    let bmax = [
        local_center[0] + local_half[0],
        local_center[1] + local_half[1],
        local_center[2] + local_half[2],
    ];
    let z_offsets = [radius, (height - radius).max(radius)];
    let r2 = radius * radius;

    for &z_off in &z_offsets {
        let wx = pos[0] - box_pos[0];
        let wy = pos[1] - box_pos[1];
        let wz = pos[2] + z_off - box_pos[2];
        // Rotate into OBB local frame via Rz(-yaw)
        let lx = cy * wx + sy * wy;
        let ly = -sy * wx + cy * wy;
        let lz = wz;

        let cx = lx.clamp(bmin[0], bmax[0]);
        let cy_p = ly.clamp(bmin[1], bmax[1]);
        let cz = lz.clamp(bmin[2], bmax[2]);
        let dx = lx - cx;
        let dy = ly - cy_p;
        let dz = lz - cz;
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 >= r2 {
            continue;
        }

        let (lnx, lny, lnz, pen) = if d2 > 1e-10 {
            let d = sqrtf_approx(d2);
            (dx / d, dy / d, dz / d, radius - d)
        } else {
            // Sphere center inside box: push out along nearest face
            let px_lo = (lx - bmin[0]).abs();
            let px_hi = (bmax[0] - lx).abs();
            let py_lo = (ly - bmin[1]).abs();
            let py_hi = (bmax[1] - ly).abs();
            let pz_hi = (bmax[2] - lz).abs();
            let mut best = px_lo;
            let mut n = (-1.0f32, 0.0f32, 0.0f32);
            if px_hi < best { best = px_hi; n = (1.0, 0.0, 0.0); }
            if py_lo < best { best = py_lo; n = (0.0, -1.0, 0.0); }
            if py_hi < best { best = py_hi; n = (0.0, 1.0, 0.0); }
            if pz_hi < best { best = pz_hi; n = (0.0, 0.0, 1.0); }
            (n.0, n.1, n.2, best + radius)
        };

        // Rotate normal back to world frame via Rz(+yaw)
        let wnx = cy * lnx - sy * lny;
        let wny = sy * lnx + cy * lny;
        let wnz = lnz;
        pos[0] += wnx * pen;
        pos[1] += wny * pen;
        pos[2] += wnz * pen;
        let vn = vel[0] * wnx + vel[1] * wny + vel[2] * wnz;
        if vn < 0.0 {
            vel[0] -= wnx * vn;
            vel[1] -= wny * vn;
            vel[2] -= wnz * vn;
        }
        if wnz >= 0.65 {
            *on_ground = true;
        }
    }
}


// ---------------------------------------------------------------------------
// 16x16 Spatial Grid & Pre-Classified Cache for Static Solid Props (`props.hpak`)
// Eliminates O(N_placements=948) linear scans + sin/cos basis recomputation on
// every projectile step, biped move, and AI LOS raycast on real PSP-3000 hardware!
// ---------------------------------------------------------------------------

pub const PROP_GRID_DIM: usize = 24;
pub const MAX_CACHED_SOLID_PROPS: usize = 768;
pub const MAX_PROP_GRID_REFS: usize = 6144;

const CACHED_PROP_TREE: u8 = 1 << 0;
const CACHED_PROP_OPAQUE: u8 = 1 << 1;
const CACHED_PROP_RAY_LOD1: u8 = 1 << 2;

#[derive(Clone, Copy)]
pub struct CachedSolidProp {
    pub pos: [f32; 3],
    pub basis: [[f32; 3]; 3],
    pub broad_r: f32,
    pub quick_r: f32,
    pub trunk_r: f32,
    pub cyl_r: f32,
    pub z_lo: f32,
    pub z_hi: f32,
    pub model_index: u16,
    pub flags: u8,
    pub _pad: u8,
}

impl CachedSolidProp {
    const EMPTY: Self = Self {
        pos: [0.0; 3],
        basis: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        broad_r: 0.0,
        quick_r: 0.0,
        trunk_r: 0.0,
        cyl_r: 0.0,
        z_lo: 0.0,
        z_hi: 0.0,
        model_index: 0,
        flags: 0,
        _pad: 0,
    };
}

/// Zero-alloc uniform 16x16 XY spatial grid over static solid props in a cooked `props.hpak`.
/// Fits cleanly in `.bss` (~68 KB); rebuild once on map/BSP load (`< 1 ms`).
pub struct PropCollisionGrid {
    pub valid: bool,
    pub bsp_mask: u16,
    pub prop_bytes_ptr: usize,
    pub prop_bytes_len: usize,
    pub prop_count: usize,
    pub ref_count: usize,
    pub grid_min: [f32; 2],
    pub grid_inv_cell: [f32; 2],
    pub cells: [(u16, u16); PROP_GRID_DIM * PROP_GRID_DIM],
    pub refs: [u16; MAX_PROP_GRID_REFS],
    pub props: [CachedSolidProp; MAX_CACHED_SOLID_PROPS],
}

impl PropCollisionGrid {
    pub const EMPTY: Self = Self {
        valid: false,
        bsp_mask: 0,
        prop_bytes_ptr: 0,
        prop_bytes_len: 0,
        prop_count: 0,
        ref_count: 0,
        grid_min: [0.0; 2],
        grid_inv_cell: [0.0; 2],
        cells: [(0, 0); PROP_GRID_DIM * PROP_GRID_DIM],
        refs: [0; MAX_PROP_GRID_REFS],
        props: [CachedSolidProp::EMPTY; MAX_CACHED_SOLID_PROPS],
    };

    #[inline]
    pub fn matches(&self, prop_bytes: &[u8], bsp_mask: u16) -> bool {
        self.valid
            && self.bsp_mask == bsp_mask
            && self.prop_bytes_len == prop_bytes.len()
            && self.prop_bytes_ptr == prop_bytes.as_ptr() as usize
    }

    pub fn clear(&mut self) {
        self.valid = false;
        self.bsp_mask = 0;
        self.prop_bytes_ptr = 0;
        self.prop_bytes_len = 0;
        self.prop_count = 0;
        self.ref_count = 0;
    }

    /// Rebuild the 16x16 spatial index once for `(prop_bytes, bsp_mask)`.
    pub fn rebuild(&mut self, prop_bytes: &[u8], bsp_mask: u16) {
        use pack_format::prop_pack::{
            parse_prop_header, prop_lod_parts, prop_models, prop_parts, prop_placements,
            PROP_BLEND_OPAQUE, PROP_MODEL_BILLBOARD_LAST,
        };
        self.clear();
        let Some(hdr) = parse_prop_header(prop_bytes) else {
            return;
        };
        let models = prop_models(prop_bytes, hdr);
        let placements = prop_placements(prop_bytes, hdr);

        // Pre-classify each unique model once (<= 128 models instead of repeating per placement)
        let mut model_flags = [0u8; 256];
        for (mi, m) in models.iter().enumerate().take(256) {
            let (has_opaque, is_tree) = classify_prop_model(prop_bytes, m);
            let mut fl = 0u8;
            if is_tree {
                fl |= CACHED_PROP_TREE;
            }
            if has_opaque {
                fl |= CACHED_PROP_OPAQUE;
                let has_bb = (m.flags & PROP_MODEL_BILLBOARD_LAST) != 0;
                if m.lod_count >= 2 && !(has_bb && m.lod_count == 2) {
                    let mut op_l0 = 0u32;
                    for pt in prop_parts(prop_bytes, m) {
                        if pt.blend == PROP_BLEND_OPAQUE {
                            op_l0 += pt.vert_count / 3;
                        }
                    }
                    if op_l0 > 48 {
                        let mut op_l1 = 0u32;
                        for pt in prop_lod_parts(prop_bytes, m, 1) {
                            if pt.blend == PROP_BLEND_OPAQUE {
                                op_l1 += pt.vert_count / 3;
                            }
                        }
                        if op_l1 >= 12 {
                            fl |= CACHED_PROP_RAY_LOD1;
                        }
                    }
                }
            }
            model_flags[mi] = fl;
        }

        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        let mut cnt = 0usize;

        for pl in placements {
            if pl.kind >= 2 || (pl.bsp_mask & bsp_mask) == 0 || pl.model_index == u16::MAX {
                continue;
            }
            let mi = pl.model_index as usize;
            let Some(m) = models.get(mi) else {
                continue;
            };
            if !is_static_solid_prop(pl, m) {
                continue;
            }
            let fl = if mi < 256 {
                model_flags[mi]
            } else {
                let (ho, tr) = classify_prop_model(prop_bytes, m);
                (if tr { CACHED_PROP_TREE } else { 0 }) | (if ho { CACHED_PROP_OPAQUE } else { 0 })
            };
            if (fl & (CACHED_PROP_TREE | CACHED_PROP_OPAQUE)) == 0 {
                continue;
            }
            if cnt >= MAX_CACHED_SOLID_PROPS {
                // Overflow: leave invalid so queries fall back cleanly to full linear scan.
                return;
            }
            let trunk_r = (m.scale[0].min(m.scale[1]) * 0.14).clamp(0.16, 0.28);
            let cyl_r = (m.scale[0].min(m.scale[1]) * 0.42).clamp(0.18, 1.35);
            let is_tree_fl = (fl & CACHED_PROP_TREE) != 0;
            let (broad_r, quick_r) = if is_tree_fl {
                // Trees only collide via their slim vertical trunk cylinder — keep bounds tight so
                // 103 b30 palms occupy 1 cell each instead of blanketing 9 cells of the beach!
                let tr = (trunk_r + 0.55).max(0.75);
                (tr, tr + 0.15)
            } else {
                let center_mag = m.center[0].abs() + m.center[1].abs() + m.center[2].abs();
                let br = m.radius + center_mag + 0.5;
                (br, (pl.radius + 0.6).max(br))
            };
            let z_lo = if is_tree_fl {
                pl.pos[2] - 0.5
            } else {
                pl.pos[2] + m.center[2] - m.scale[2] - 0.25
            };
            let z_hi = pl.pos[2] + m.center[2] + m.scale[2];

            self.props[cnt] = CachedSolidProp {
                pos: pl.pos,
                basis: if is_tree_fl { [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] } else { prop_rot_basis(pl.rot) },
                broad_r,
                quick_r,
                trunk_r,
                cyl_r,
                z_lo,
                z_hi,
                model_index: pl.model_index,
                flags: fl,
                _pad: 0,
            };
            cnt += 1;

            let bound_r = broad_r + if is_tree_fl { 0.45 } else { 1.25 };
            if pl.pos[0] - bound_r < min_x { min_x = pl.pos[0] - bound_r; }
            if pl.pos[0] + bound_r > max_x { max_x = pl.pos[0] + bound_r; }
            if pl.pos[1] - bound_r < min_y { min_y = pl.pos[1] - bound_r; }
            if pl.pos[1] + bound_r > max_y { max_y = pl.pos[1] + bound_r; }
        }

        self.prop_count = cnt;
        self.bsp_mask = bsp_mask;
        self.prop_bytes_ptr = prop_bytes.as_ptr() as usize;
        self.prop_bytes_len = prop_bytes.len();
        if cnt == 0 {
            self.valid = true;
            return;
        }

        let span_x = (max_x - min_x).max(1.0);
        let span_y = (max_y - min_y).max(1.0);
        self.grid_min = [min_x - 0.5, min_y - 0.5];
        self.grid_inv_cell = [
            (PROP_GRID_DIM as f32) / (span_x + 1.0),
            (PROP_GRID_DIM as f32) / (span_y + 1.0),
        ];

        let mut counts = [0u16; PROP_GRID_DIM * PROP_GRID_DIM];
        let dim_i = PROP_GRID_DIM as i32;
        let mut total_refs = 0usize;
        for i in 0..cnt {
            let cp = &self.props[i];
            let br = cp.broad_r + if (cp.flags & CACHED_PROP_TREE) != 0 { 0.45 } else { 1.25 };
            let gx0 = (((cp.pos[0] - br - self.grid_min[0]) * self.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
            let gx1 = (((cp.pos[0] + br - self.grid_min[0]) * self.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
            let gy0 = (((cp.pos[1] - br - self.grid_min[1]) * self.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
            let gy1 = (((cp.pos[1] + br - self.grid_min[1]) * self.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
            for gy in gy0..=gy1 {
                for gx in gx0..=gx1 {
                    let ci = (gy * dim_i + gx) as usize;
                    counts[ci] = counts[ci].saturating_add(1);
                    total_refs += 1;
                }
            }
        }
        if total_refs > MAX_PROP_GRID_REFS {
            return;
        }
        let mut off = 0u16;
        let mut cursors = [0u16; PROP_GRID_DIM * PROP_GRID_DIM];
        for ci in 0..(PROP_GRID_DIM * PROP_GRID_DIM) {
            self.cells[ci] = (off, counts[ci]);
            cursors[ci] = off;
            off = off.saturating_add(counts[ci]);
        }
        for i in 0..cnt {
            let cp = &self.props[i];
            let br = cp.broad_r + if (cp.flags & CACHED_PROP_TREE) != 0 { 0.45 } else { 1.25 };
            let gx0 = (((cp.pos[0] - br - self.grid_min[0]) * self.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
            let gx1 = (((cp.pos[0] + br - self.grid_min[0]) * self.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
            let gy0 = (((cp.pos[1] - br - self.grid_min[1]) * self.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
            let gy1 = (((cp.pos[1] + br - self.grid_min[1]) * self.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
            for gy in gy0..=gy1 {
                for gx in gx0..=gx1 {
                    let ci = (gy * dim_i + gx) as usize;
                    let w = cursors[ci] as usize;
                    self.refs[w] = i as u16;
                    cursors[ci] += 1;
                }
            }
        }
        self.ref_count = total_refs;
        self.valid = true;
    }
}

#[inline]
fn test_cached_prop_ray(
    cp: &CachedSolidProp,
    origin: [f32; 3],
    dir: [f32; 3],
    best_t: &mut f32,
    best_hit: &mut Option<RayHit>,
    prop_bytes: &[u8],
    models: &[pack_format::prop_pack::PackPropModel],
) {
    use pack_format::prop_pack::{prop_lod_parts, prop_parts, prop_verts, PROP_BLEND_OPAQUE};
    if (cp.flags & CACHED_PROP_TREE) != 0 {
        let a = dir[0] * dir[0] + dir[1] * dir[1];
        if a > 1e-8 {
            let fx = origin[0] - cp.pos[0];
            let fy = origin[1] - cp.pos[1];
            let b = 2.0 * (fx * dir[0] + fy * dir[1]);
            let c = fx * fx + fy * fy - cp.trunk_r * cp.trunk_r;
            let disc = b * b - 4.0 * a * c;
            if disc >= 0.0 {
                let t = (-b - sqrtf_approx(disc)) / (2.0 * a);
                if t > 1e-4 && t < *best_t {
                    let hz = origin[2] + dir[2] * t;
                    if hz >= cp.z_lo && hz <= cp.z_hi {
                        let hx = origin[0] + dir[0] * t;
                        let hy = origin[1] + dir[1] * t;
                        let nx = hx - cp.pos[0];
                        let ny = hy - cp.pos[1];
                        let nl = sqrtf_approx(nx * nx + ny * ny).max(1e-4);
                        *best_t = t;
                        *best_hit = Some(RayHit {
                            t,
                            point: [hx, hy, hz],
                            normal: [nx / nl, ny / nl, 0.0],
                            flags: 0,
                            tri_idx: u32::MAX,
                        });
                    }
                }
            }
        }
        return;
    }
    if (cp.flags & CACHED_PROP_OPAQUE) == 0 {
        return;
    }
    let broad_r = cp.broad_r;
    let oc = [cp.pos[0] - origin[0], cp.pos[1] - origin[1], cp.pos[2] - origin[2]];
    let proj = dot(oc, dir);
    if proj < -broad_r || proj > *best_t + broad_r {
        return;
    }
    let clamped_t = proj.clamp(0.0, *best_t);
    let px = origin[0] + dir[0] * clamped_t - cp.pos[0];
    let py = origin[1] + dir[1] * clamped_t - cp.pos[1];
    let pz = origin[2] + dir[2] * clamped_t - cp.pos[2];
    if px * px + py * py + pz * pz > broad_r * broad_r {
        return;
    }
    let Some(m) = models.get(cp.model_index as usize) else {
        return;
    };
    let lorig = rot_world_to_local(&cp.basis, sub(origin, cp.pos));
    let ldir = rot_world_to_local(&cp.basis, dir);
    let bmin = [m.center[0] - m.scale[0], m.center[1] - m.scale[1], m.center[2] - m.scale[2]];
    let bmax = [m.center[0] + m.scale[0], m.center[1] + m.scale[1], m.center[2] + m.scale[2]];
    let Some((t_enter, t_exit)) = ray_aabb_interval(lorig, ldir, bmin, bmax, *best_t) else {
        return;
    };
    let sx = m.scale[0];
    let sy = m.scale[1];
    let sz = m.scale[2];
    let inv_qx = if sx > 1e-5 { 32767.0 / sx } else { 0.0 };
    let inv_qy = if sy > 1e-5 { 32767.0 / sy } else { 0.0 };
    let inv_qz = if sz > 1e-5 { 32767.0 / sz } else { 0.0 };
    let sx_q = sx * INV_PROP_Q;
    let sy_q = sy * INV_PROP_Q;
    let sz_q = sz * INV_PROP_Q;

    let p0 = [lorig[0] + ldir[0] * t_enter, lorig[1] + ldir[1] * t_enter, lorig[2] + ldir[2] * t_enter];
    let p1 = [lorig[0] + ldir[0] * t_exit, lorig[1] + ldir[1] * t_exit, lorig[2] + ldir[2] * t_exit];
    let qx0 = (((p0[0].min(p1[0]) - m.center[0]) * inv_qx) as i32 - 2).clamp(-32768, 32767);
    let qx1 = (((p0[0].max(p1[0]) - m.center[0]) * inv_qx) as i32 + 2).clamp(-32768, 32767);
    let qy0 = (((p0[1].min(p1[1]) - m.center[1]) * inv_qy) as i32 - 2).clamp(-32768, 32767);
    let qy1 = (((p0[1].max(p1[1]) - m.center[1]) * inv_qy) as i32 + 2).clamp(-32768, 32767);
    let qz0 = (((p0[2].min(p1[2]) - m.center[2]) * inv_qz) as i32 - 2).clamp(-32768, 32767);
    let qz1 = (((p0[2].max(p1[2]) - m.center[2]) * inv_qz) as i32 + 2).clamp(-32768, 32767);

    let parts = if (cp.flags & CACHED_PROP_RAY_LOD1) != 0 {
        prop_lod_parts(prop_bytes, m, 1)
    } else {
        prop_parts(prop_bytes, m)
    };
    for part in parts {
        if part.blend != PROP_BLEND_OPAQUE {
            continue;
        }
        let verts = prop_verts(prop_bytes, part);
        let tri_count = verts.len() / 3;
        for ti in 0..tri_count {
            let a = &verts[ti * 3];
            let b = &verts[ti * 3 + 1];
            let c = &verts[ti * 3 + 2];
            let ax = a.x as i32; let bx = b.x as i32; let cx = c.x as i32;
            if (ax > qx1 && bx > qx1 && cx > qx1) || (ax < qx0 && bx < qx0 && cx < qx0) {
                continue;
            }
            let ay = a.y as i32; let by = b.y as i32; let cy = c.y as i32;
            if (ay > qy1 && by > qy1 && cy > qy1) || (ay < qy0 && by < qy0 && cy < qy0) {
                continue;
            }
            let az = a.z as i32; let bz = b.z as i32; let cz = c.z as i32;
            if (az > qz1 && bz > qz1 && cz > qz1) || (az < qz0 && bz < qz0 && cz < qz0) {
                continue;
            }
            let v0 = [m.center[0] + (a.x as f32) * sx_q, m.center[1] + (a.y as f32) * sy_q, m.center[2] + (a.z as f32) * sz_q];
            let v1 = [m.center[0] + (b.x as f32) * sx_q, m.center[1] + (b.y as f32) * sy_q, m.center[2] + (b.z as f32) * sz_q];
            let v2 = [m.center[0] + (c.x as f32) * sx_q, m.center[1] + (c.y as f32) * sy_q, m.center[2] + (c.z as f32) * sz_q];
            let e1 = sub(v1, v0);
            let e2 = sub(v2, v0);
            let pv = cross(ldir, e2);
            let det = dot(e1, pv);
            if det.abs() < 1e-6 {
                continue;
            }
            let inv_det = 1.0 / det;
            let tvec = sub(lorig, v0);
            let u = dot(tvec, pv) * inv_det;
            if u < 0.0 || u > 1.0 {
                continue;
            }
            let qv = cross(tvec, e1);
            let v = dot(ldir, qv) * inv_det;
            if v < 0.0 || u + v > 1.0 {
                continue;
            }
            let t = dot(e2, qv) * inv_det;
            if t > 1e-4 && t < *best_t {
                let raw_n = cross(e1, e2);
                let nlen = sqrtf_approx(dot(raw_n, raw_n));
                let mut ln = if nlen > 1e-6 { scale(raw_n, 1.0 / nlen) } else { [0.0, 0.0, 1.0] };
                if dot(ldir, ln) > 0.0 {
                    ln = [-ln[0], -ln[1], -ln[2]];
                }
                let wn = rot_local_to_world(&cp.basis, ln);
                *best_t = t;
                *best_hit = Some(RayHit {
                    t,
                    point: [origin[0] + dir[0] * t, origin[1] + dir[1] * t, origin[2] + dir[2] * t],
                    normal: wn,
                    flags: 0,
                    tri_idx: u32::MAX,
                });
            }
        }
    }
}

#[inline]
fn test_cached_prop_ray_blocked(
    cp: &CachedSolidProp,
    origin: [f32; 3],
    dir: [f32; 3],
    max_t: f32,
    prop_bytes: &[u8],
    models: &[pack_format::prop_pack::PackPropModel],
) -> bool {
    use pack_format::prop_pack::{prop_lod_parts, prop_parts, prop_verts, PROP_BLEND_OPAQUE};
    if (cp.flags & CACHED_PROP_TREE) != 0 {
        let a = dir[0] * dir[0] + dir[1] * dir[1];
        if a > 1e-8 {
            let fx = origin[0] - cp.pos[0];
            let fy = origin[1] - cp.pos[1];
            let b = 2.0 * (fx * dir[0] + fy * dir[1]);
            let c = fx * fx + fy * fy - cp.trunk_r * cp.trunk_r;
            let disc = b * b - 4.0 * a * c;
            if disc >= 0.0 {
                let t = (-b - sqrtf_approx(disc)) / (2.0 * a);
                if t > 1e-4 && t < max_t {
                    let hz = origin[2] + dir[2] * t;
                    if hz >= cp.z_lo && hz <= cp.z_hi {
                        return true;
                    }
                }
            }
        }
        return false;
    }
    if (cp.flags & CACHED_PROP_OPAQUE) == 0 {
        return false;
    }
    let broad_r = cp.broad_r;
    let oc = [cp.pos[0] - origin[0], cp.pos[1] - origin[1], cp.pos[2] - origin[2]];
    let proj = dot(oc, dir);
    if proj < -broad_r || proj > max_t + broad_r {
        return false;
    }
    let clamped_t = proj.clamp(0.0, max_t);
    let px = origin[0] + dir[0] * clamped_t - cp.pos[0];
    let py = origin[1] + dir[1] * clamped_t - cp.pos[1];
    let pz = origin[2] + dir[2] * clamped_t - cp.pos[2];
    if px * px + py * py + pz * pz > broad_r * broad_r {
        return false;
    }
    let Some(m) = models.get(cp.model_index as usize) else {
        return false;
    };
    let lorig = rot_world_to_local(&cp.basis, sub(origin, cp.pos));
    let ldir = rot_world_to_local(&cp.basis, dir);
    let bmin = [m.center[0] - m.scale[0], m.center[1] - m.scale[1], m.center[2] - m.scale[2]];
    let bmax = [m.center[0] + m.scale[0], m.center[1] + m.scale[1], m.center[2] + m.scale[2]];
    let Some((t_enter, t_exit)) = ray_aabb_interval(lorig, ldir, bmin, bmax, max_t) else {
        return false;
    };
    let sx = m.scale[0];
    let sy = m.scale[1];
    let sz = m.scale[2];
    let inv_qx = if sx > 1e-5 { 32767.0 / sx } else { 0.0 };
    let inv_qy = if sy > 1e-5 { 32767.0 / sy } else { 0.0 };
    let inv_qz = if sz > 1e-5 { 32767.0 / sz } else { 0.0 };
    let sx_q = sx * INV_PROP_Q;
    let sy_q = sy * INV_PROP_Q;
    let sz_q = sz * INV_PROP_Q;

    let p0 = [lorig[0] + ldir[0] * t_enter, lorig[1] + ldir[1] * t_enter, lorig[2] + ldir[2] * t_enter];
    let p1 = [lorig[0] + ldir[0] * t_exit, lorig[1] + ldir[1] * t_exit, lorig[2] + ldir[2] * t_exit];
    let qx0 = (((p0[0].min(p1[0]) - m.center[0]) * inv_qx) as i32 - 2).clamp(-32768, 32767);
    let qx1 = (((p0[0].max(p1[0]) - m.center[0]) * inv_qx) as i32 + 2).clamp(-32768, 32767);
    let qy0 = (((p0[1].min(p1[1]) - m.center[1]) * inv_qy) as i32 - 2).clamp(-32768, 32767);
    let qy1 = (((p0[1].max(p1[1]) - m.center[1]) * inv_qy) as i32 + 2).clamp(-32768, 32767);
    let qz0 = (((p0[2].min(p1[2]) - m.center[2]) * inv_qz) as i32 - 2).clamp(-32768, 32767);
    let qz1 = (((p0[2].max(p1[2]) - m.center[2]) * inv_qz) as i32 + 2).clamp(-32768, 32767);

    let parts = if (cp.flags & CACHED_PROP_RAY_LOD1) != 0 {
        prop_lod_parts(prop_bytes, m, 1)
    } else {
        prop_parts(prop_bytes, m)
    };
    for part in parts {
        if part.blend != PROP_BLEND_OPAQUE {
            continue;
        }
        let verts = prop_verts(prop_bytes, part);
        let tri_count = verts.len() / 3;
        for ti in 0..tri_count {
            let a = &verts[ti * 3];
            let b = &verts[ti * 3 + 1];
            let c = &verts[ti * 3 + 2];
            let ax = a.x as i32; let bx = b.x as i32; let cx = c.x as i32;
            if (ax > qx1 && bx > qx1 && cx > qx1) || (ax < qx0 && bx < qx0 && cx < qx0) {
                continue;
            }
            let ay = a.y as i32; let by = b.y as i32; let cy = c.y as i32;
            if (ay > qy1 && by > qy1 && cy > qy1) || (ay < qy0 && by < qy0 && cy < qy0) {
                continue;
            }
            let az = a.z as i32; let bz = b.z as i32; let cz = c.z as i32;
            if (az > qz1 && bz > qz1 && cz > qz1) || (az < qz0 && bz < qz0 && cz < qz0) {
                continue;
            }
            let v0 = [m.center[0] + (a.x as f32) * sx_q, m.center[1] + (a.y as f32) * sy_q, m.center[2] + (a.z as f32) * sz_q];
            let v1 = [m.center[0] + (b.x as f32) * sx_q, m.center[1] + (b.y as f32) * sy_q, m.center[2] + (b.z as f32) * sz_q];
            let v2 = [m.center[0] + (c.x as f32) * sx_q, m.center[1] + (c.y as f32) * sy_q, m.center[2] + (c.z as f32) * sz_q];
            let e1 = sub(v1, v0);
            let e2 = sub(v2, v0);
            let pv = cross(ldir, e2);
            let det = dot(e1, pv);
            if det.abs() < 1e-6 {
                continue;
            }
            let inv_det = 1.0 / det;
            let tvec = sub(lorig, v0);
            let u = dot(tvec, pv) * inv_det;
            if u < 0.0 || u > 1.0 {
                continue;
            }
            let qv = cross(tvec, e1);
            let v = dot(ldir, qv) * inv_det;
            if v < 0.0 || u + v > 1.0 {
                continue;
            }
            let t = dot(e2, qv) * inv_det;
            if t > 1e-4 && t < max_t {
                return true;
            }
        }
    }
    false
}

/// Grid-accelerated `raycast_props` (falls back transparently if `grid` is `None` or mismatched).
pub fn raycast_props_grid(
    origin: [f32; 3],
    dir: [f32; 3],
    best_t: &mut f32,
    best_hit: &mut Option<RayHit>,
    prop_bytes: &[u8],
    bsp_mask: u16,
    grid: Option<&PropCollisionGrid>,
) {
    let Some(g) = grid else {
        raycast_props(origin, dir, best_t, best_hit, prop_bytes, bsp_mask);
        return;
    };
    if !g.matches(prop_bytes, bsp_mask) {
        raycast_props(origin, dir, best_t, best_hit, prop_bytes, bsp_mask);
        return;
    }
    if g.prop_count == 0 {
        return;
    }
    use pack_format::prop_pack::{parse_prop_header, prop_models};
    let Some(hdr) = parse_prop_header(prop_bytes) else {
        return;
    };
    let models = prop_models(prop_bytes, hdr);
    let end_p = [
        origin[0] + dir[0] * (*best_t),
        origin[1] + dir[1] * (*best_t),
        origin[2] + dir[2] * (*best_t),
    ];
    let rx_lo = origin[0].min(end_p[0]);
    let rx_hi = origin[0].max(end_p[0]);
    let ry_lo = origin[1].min(end_p[1]);
    let ry_hi = origin[1].max(end_p[1]);
    let rz_lo = origin[2].min(end_p[2]);
    let rz_hi = origin[2].max(end_p[2]);
    let dim_i = PROP_GRID_DIM as i32;
    let gx0 = (((rx_lo - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
    let gx1 = (((rx_hi - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
    let gy0 = (((ry_lo - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
    let gy1 = (((ry_hi - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);

    let mut visited = [0u64; MAX_CACHED_SOLID_PROPS / 64];
    let span = (gx1 - gx0 + 1) * (gy1 - gy0 + 1);
    if span <= 16 {
        for gy in gy0..=gy1 {
            for gx in gx0..=gx1 {
                let (st, cnt) = g.cells[(gy * dim_i + gx) as usize];
                let s = st as usize;
                let e = (s + cnt as usize).min(g.ref_count);
                for &pidx_u16 in &g.refs[s..e] {
                    let pi = pidx_u16 as usize;
                    let w = pi >> 6;
                    let bit = 1u64 << (pi & 63);
                    if (visited[w] & bit) != 0 {
                        continue;
                    }
                    visited[w] |= bit;
                    let cp = &g.props[pi];
                    if cp.z_hi + 0.15 < rz_lo || cp.z_lo - 0.15 > rz_hi
                        || cp.pos[0] + cp.quick_r < rx_lo || cp.pos[0] - cp.quick_r > rx_hi
                        || cp.pos[1] + cp.quick_r < ry_lo || cp.pos[1] - cp.quick_r > ry_hi
                    {
                        continue;
                    }
                    test_cached_prop_ray(cp, origin, dir, best_t, best_hit, prop_bytes, models);
                }
            }
        }
        return;
    }

    // 2D DDA across 16x16 prop cells for long rays
    let mut cx = (((origin[0] - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
    let mut cy = (((origin[1] - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
    let end_x = (((end_p[0] - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
    let end_y = (((end_p[1] - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
    let cell_w = 1.0 / g.grid_inv_cell[0].max(1e-6);
    let cell_h = 1.0 / g.grid_inv_cell[1].max(1e-6);
    let step_x: i32 = if dir[0] > 1e-6 { 1 } else if dir[0] < -1e-6 { -1 } else { 0 };
    let step_y: i32 = if dir[1] > 1e-6 { 1 } else if dir[1] < -1e-6 { -1 } else { 0 };
    let t_delta_x = if step_x != 0 { (cell_w / dir[0]).abs() } else { 1e30 };
    let t_delta_y = if step_y != 0 { (cell_h / dir[1]).abs() } else { 1e30 };
    let mut t_max_x = if step_x > 0 {
        (g.grid_min[0] + ((cx + 1) as f32) * cell_w - origin[0]) / dir[0]
    } else if step_x < 0 {
        (g.grid_min[0] + (cx as f32) * cell_w - origin[0]) / dir[0]
    } else {
        1e30
    };
    let mut t_max_y = if step_y > 0 {
        (g.grid_min[1] + ((cy + 1) as f32) * cell_h - origin[1]) / dir[1]
    } else if step_y < 0 {
        (g.grid_min[1] + (cy as f32) * cell_h - origin[1]) / dir[1]
    } else {
        1e30
    };
    let max_steps = (PROP_GRID_DIM * 2 + 2) as usize;
    for _ in 0..max_steps {
        let (st, cnt) = g.cells[(cy * dim_i + cx) as usize];
        let s = st as usize;
        let e = (s + cnt as usize).min(g.ref_count);
        for &pidx_u16 in &g.refs[s..e] {
            let pi = pidx_u16 as usize;
            let w = pi >> 6;
            let bit = 1u64 << (pi & 63);
            if (visited[w] & bit) != 0 {
                continue;
            }
            visited[w] |= bit;
            let cp = &g.props[pi];
            if cp.z_hi + 0.15 < rz_lo || cp.z_lo - 0.15 > rz_hi {
                continue;
            }
            test_cached_prop_ray(cp, origin, dir, best_t, best_hit, prop_bytes, models);
        }
        if cx == end_x && cy == end_y {
            break;
        }
        let next_t = t_max_x.min(t_max_y);
        if next_t > *best_t {
            break;
        }
        if t_max_x < t_max_y {
            cx += step_x;
            t_max_x += t_delta_x;
        } else {
            cy += step_y;
            t_max_y += t_delta_y;
        }
        if cx < 0 || cx >= dim_i || cy < 0 || cy >= dim_i {
            break;
        }
    }
}

/// Grid-accelerated `raycast_props_blocked` (early-out cover/LOS check for AI & projectiles).
pub fn raycast_props_blocked_grid(
    origin: [f32; 3],
    dir: [f32; 3],
    max_t: f32,
    prop_bytes: &[u8],
    bsp_mask: u16,
    grid: Option<&PropCollisionGrid>,
) -> bool {
    let Some(g) = grid else {
        return raycast_props_blocked(origin, dir, max_t, prop_bytes, bsp_mask);
    };
    if !g.matches(prop_bytes, bsp_mask) {
        return raycast_props_blocked(origin, dir, max_t, prop_bytes, bsp_mask);
    }
    if g.prop_count == 0 {
        return false;
    }
    use pack_format::prop_pack::{parse_prop_header, prop_models};
    let Some(hdr) = parse_prop_header(prop_bytes) else {
        return false;
    };
    let models = prop_models(prop_bytes, hdr);
    let end_p = [
        origin[0] + dir[0] * max_t,
        origin[1] + dir[1] * max_t,
        origin[2] + dir[2] * max_t,
    ];
    let rx_lo = origin[0].min(end_p[0]);
    let rx_hi = origin[0].max(end_p[0]);
    let ry_lo = origin[1].min(end_p[1]);
    let ry_hi = origin[1].max(end_p[1]);
    let rz_lo = origin[2].min(end_p[2]);
    let rz_hi = origin[2].max(end_p[2]);
    let dim_i = PROP_GRID_DIM as i32;
    let gx0 = (((rx_lo - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
    let gx1 = (((rx_hi - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
    let gy0 = (((ry_lo - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
    let gy1 = (((ry_hi - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);

    let mut visited = [0u64; MAX_CACHED_SOLID_PROPS / 64];
    let span = (gx1 - gx0 + 1) * (gy1 - gy0 + 1);
    if span <= 16 {
        for gy in gy0..=gy1 {
            for gx in gx0..=gx1 {
                let (st, cnt) = g.cells[(gy * dim_i + gx) as usize];
                let s = st as usize;
                let e = (s + cnt as usize).min(g.ref_count);
                for &pidx_u16 in &g.refs[s..e] {
                    let pi = pidx_u16 as usize;
                    let w = pi >> 6;
                    let bit = 1u64 << (pi & 63);
                    if (visited[w] & bit) != 0 {
                        continue;
                    }
                    visited[w] |= bit;
                    let cp = &g.props[pi];
                    if cp.z_hi + 0.15 < rz_lo || cp.z_lo - 0.15 > rz_hi
                        || cp.pos[0] + cp.quick_r < rx_lo || cp.pos[0] - cp.quick_r > rx_hi
                        || cp.pos[1] + cp.quick_r < ry_lo || cp.pos[1] - cp.quick_r > ry_hi
                    {
                        continue;
                    }
                    if test_cached_prop_ray_blocked(cp, origin, dir, max_t, prop_bytes, models) {
                        return true;
                    }
                }
            }
        }
        return false;
    }

    let mut cx = (((origin[0] - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
    let mut cy = (((origin[1] - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
    let end_x = (((end_p[0] - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
    let end_y = (((end_p[1] - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
    let cell_w = 1.0 / g.grid_inv_cell[0].max(1e-6);
    let cell_h = 1.0 / g.grid_inv_cell[1].max(1e-6);
    let step_x: i32 = if dir[0] > 1e-6 { 1 } else if dir[0] < -1e-6 { -1 } else { 0 };
    let step_y: i32 = if dir[1] > 1e-6 { 1 } else if dir[1] < -1e-6 { -1 } else { 0 };
    let t_delta_x = if step_x != 0 { (cell_w / dir[0]).abs() } else { 1e30 };
    let t_delta_y = if step_y != 0 { (cell_h / dir[1]).abs() } else { 1e30 };
    let mut t_max_x = if step_x > 0 {
        (g.grid_min[0] + ((cx + 1) as f32) * cell_w - origin[0]) / dir[0]
    } else if step_x < 0 {
        (g.grid_min[0] + (cx as f32) * cell_w - origin[0]) / dir[0]
    } else {
        1e30
    };
    let mut t_max_y = if step_y > 0 {
        (g.grid_min[1] + ((cy + 1) as f32) * cell_h - origin[1]) / dir[1]
    } else if step_y < 0 {
        (g.grid_min[1] + (cy as f32) * cell_h - origin[1]) / dir[1]
    } else {
        1e30
    };
    let max_steps = (PROP_GRID_DIM * 2 + 2) as usize;
    for _ in 0..max_steps {
        let (st, cnt) = g.cells[(cy * dim_i + cx) as usize];
        let s = st as usize;
        let e = (s + cnt as usize).min(g.ref_count);
        for &pidx_u16 in &g.refs[s..e] {
            let pi = pidx_u16 as usize;
            let w = pi >> 6;
            let bit = 1u64 << (pi & 63);
            if (visited[w] & bit) != 0 {
                continue;
            }
            visited[w] |= bit;
            let cp = &g.props[pi];
            if cp.z_hi + 0.15 < rz_lo || cp.z_lo - 0.15 > rz_hi {
                continue;
            }
            if test_cached_prop_ray_blocked(cp, origin, dir, max_t, prop_bytes, models) {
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
        if cx < 0 || cx >= dim_i || cy < 0 || cy >= dim_i {
            break;
        }
    }
    false
}

/// Grid-accelerated `resolve_prop_collisions_fast` for AI bipeds.
pub fn resolve_prop_collisions_fast_grid(
    pos: &mut [f32; 3],
    vel: &mut [f32; 3],
    radius: f32,
    height: f32,
    prop_bytes: &[u8],
    bsp_mask: u16,
    grid: Option<&PropCollisionGrid>,
) {
    let Some(g) = grid else {
        resolve_prop_collisions_fast(pos, vel, radius, height, prop_bytes, bsp_mask);
        return;
    };
    if !g.matches(prop_bytes, bsp_mask) {
        resolve_prop_collisions_fast(pos, vel, radius, height, prop_bytes, bsp_mask);
        return;
    }
    if g.prop_count == 0 {
        return;
    }
    use pack_format::prop_pack::{parse_prop_header, prop_models};
    let Some(hdr) = parse_prop_header(prop_bytes) else {
        return;
    };
    let models = prop_models(prop_bytes, hdr);
    let r = radius.clamp(0.14, 0.22);
    let dim_i = PROP_GRID_DIM as i32;
    let gx = (((pos[0] - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
    let gy = (((pos[1] - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
    let (st, cnt) = g.cells[(gy * dim_i + gx) as usize];
    let s = st as usize;
    let e = (s + cnt as usize).min(g.ref_count);
    for &pidx_u16 in &g.refs[s..e] {
        let cp = &g.props[pidx_u16 as usize];
        if pos[2] + height < cp.z_lo || pos[2] > cp.z_hi {
            continue;
        }
        let Some(m) = models.get(cp.model_index as usize) else {
            continue;
        };
        let cx = cp.pos[0] + m.center[0];
        let cy = cp.pos[1] + m.center[1];
        let rx = pos[0] - cx;
        let ry = pos[1] - cy;
        let min_d = if (cp.flags & CACHED_PROP_TREE) != 0 { cp.trunk_r } else { cp.cyl_r } + r;
        let d2 = rx * rx + ry * ry;
        if d2 < min_d * min_d {
            let d = sqrtf_approx(d2);
            let (nx, ny) = if d > 1e-4 { (rx / d, ry / d) } else { (1.0, 0.0) };
            let push = min_d - d;
            pos[0] += nx * push;
            pos[1] += ny * push;
            let vn = vel[0] * nx + vel[1] * ny;
            if vn < 0.0 {
                vel[0] -= nx * vn;
                vel[1] -= ny * vn;
            }
        }
    }
}

/// Grid-accelerated `resolve_prop_collisions` for player & vehicles (exact LOD0 mesh triangles!).
pub fn resolve_prop_collisions_grid(
    pos: &mut [f32; 3],
    vel: &mut [f32; 3],
    radius: f32,
    height: f32,
    on_ground: &mut bool,
    prop_bytes: &[u8],
    bsp_mask: u16,
    grid: Option<&PropCollisionGrid>,
) {
    let Some(g) = grid else {
        resolve_prop_collisions(pos, vel, radius, height, on_ground, prop_bytes, bsp_mask);
        return;
    };
    if !g.matches(prop_bytes, bsp_mask) {
        resolve_prop_collisions(pos, vel, radius, height, on_ground, prop_bytes, bsp_mask);
        return;
    }
    if g.prop_count == 0 {
        return;
    }
    use pack_format::prop_pack::{parse_prop_header, prop_models, prop_parts, prop_verts, PROP_BLEND_OPAQUE};
    let Some(hdr) = parse_prop_header(prop_bytes) else {
        return;
    };
    let models = prop_models(prop_bytes, hdr);
    let eff_r = if radius < 0.40 { (radius * 0.80).clamp(0.14, 0.18) } else { radius };
    let r2 = eff_r * eff_r;
    let prop_h = height.min(0.58);
    let z_offsets = [eff_r, (prop_h - eff_r).max(eff_r)];

    let dim_i = PROP_GRID_DIM as i32;
    let gx0 = (((pos[0] - eff_r - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
    let gx1 = (((pos[0] + eff_r - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
    let gy0 = (((pos[1] - eff_r - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
    let gy1 = (((pos[1] + eff_r - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
    let mut visited = [0u64; MAX_CACHED_SOLID_PROPS / 64];

    for gy in gy0..=gy1 {
        for gx in gx0..=gx1 {
            let (st, cnt) = g.cells[(gy * dim_i + gx) as usize];
            let s = st as usize;
            let e = (s + cnt as usize).min(g.ref_count);
            for &pidx_u16 in &g.refs[s..e] {
                let pi = pidx_u16 as usize;
                let w = pi >> 6;
                let bit = 1u64 << (pi & 63);
                if (visited[w] & bit) != 0 {
                    continue;
                }
                visited[w] |= bit;
                let cp = &g.props[pi];
                let Some(m) = models.get(cp.model_index as usize) else {
                    continue;
                };
                let dx0 = pos[0] - cp.pos[0];
                let dy0 = pos[1] - cp.pos[1];
                let br = cp.broad_r + eff_r + 0.5;
                let dz0 = pos[2] - (cp.pos[2] + m.center[2]);
                if dx0 * dx0 + dy0 * dy0 > br * br || dz0.abs() > m.scale[2] + height + 1.0 {
                    continue;
                }
                if (cp.flags & CACHED_PROP_TREE) != 0 {
                    let z_lo = cp.pos[2] - 0.5;
                    if pos[2] + height < z_lo || pos[2] > cp.z_hi {
                        continue;
                    }
                    let min_d = cp.trunk_r + eff_r;
                    let d2 = dx0 * dx0 + dy0 * dy0;
                    if d2 < min_d * min_d {
                        let d = sqrtf_approx(d2);
                        let (nx, ny) = if d > 1e-4 { (dx0 / d, dy0 / d) } else { (1.0, 0.0) };
                        let push = min_d - d;
                        pos[0] += nx * push;
                        pos[1] += ny * push;
                        let vn = vel[0] * nx + vel[1] * ny;
                        if vn < 0.0 {
                            vel[0] -= nx * vn;
                            vel[1] -= ny * vn;
                        }
                    }
                    continue;
                }
                if (cp.flags & CACHED_PROP_OPAQUE) == 0 {
                    continue;
                }
                let sx = m.scale[0];
                let sy = m.scale[1];
                let sz = m.scale[2];
                let inv_qx = if sx > 1e-5 { 32767.0 / sx } else { 0.0 };
                let inv_qy = if sy > 1e-5 { 32767.0 / sy } else { 0.0 };
                let inv_qz = if sz > 1e-5 { 32767.0 / sz } else { 0.0 };
                let sx_q = sx * INV_PROP_Q;
                let sy_q = sy * INV_PROP_Q;
                let sz_q = sz * INV_PROP_Q;

                for &z_off in &z_offsets {
                    let rel = [pos[0] - cp.pos[0], pos[1] - cp.pos[1], pos[2] + z_off - cp.pos[2]];
                    let mut lcenter = rot_world_to_local(&cp.basis, rel);
                    if (lcenter[0] - m.center[0]).abs() > sx + eff_r + 0.05
                        || (lcenter[1] - m.center[1]).abs() > sy + eff_r + 0.05
                        || (lcenter[2] - m.center[2]).abs() > sz + eff_r + 0.05
                    {
                        continue;
                    }
                    let qx0 = (((lcenter[0] - eff_r - m.center[0]) * inv_qx) as i32 - 2).clamp(-32768, 32767);
                    let qx1 = (((lcenter[0] + eff_r - m.center[0]) * inv_qx) as i32 + 2).clamp(-32768, 32767);
                    let qy0 = (((lcenter[1] - eff_r - m.center[1]) * inv_qy) as i32 - 2).clamp(-32768, 32767);
                    let qy1 = (((lcenter[1] + eff_r - m.center[1]) * inv_qy) as i32 + 2).clamp(-32768, 32767);
                    let qz0 = (((lcenter[2] - eff_r - m.center[2]) * inv_qz) as i32 - 2).clamp(-32768, 32767);
                    let qz1 = (((lcenter[2] + eff_r - m.center[2]) * inv_qz) as i32 + 2).clamp(-32768, 32767);

                    for part in prop_parts(prop_bytes, m) {
                        if part.blend != PROP_BLEND_OPAQUE {
                            continue;
                        }
                        let verts = prop_verts(prop_bytes, part);
                        let tri_count = verts.len() / 3;
                        for ti in 0..tri_count {
                            let a = &verts[ti * 3];
                            let b = &verts[ti * 3 + 1];
                            let c = &verts[ti * 3 + 2];
                            let ax = a.x as i32; let bx = b.x as i32; let cx = c.x as i32;
                            if (ax > qx1 && bx > qx1 && cx > qx1) || (ax < qx0 && bx < qx0 && cx < qx0) {
                                continue;
                            }
                            let ay = a.y as i32; let by = b.y as i32; let cy = c.y as i32;
                            if (ay > qy1 && by > qy1 && cy > qy1) || (ay < qy0 && by < qy0 && cy < qy0) {
                                continue;
                            }
                            let az = a.z as i32; let bz = b.z as i32; let cz = c.z as i32;
                            if (az > qz1 && bz > qz1 && cz > qz1) || (az < qz0 && bz < qz0 && cz < qz0) {
                                continue;
                            }
                            let v0 = [m.center[0] + (a.x as f32) * sx_q, m.center[1] + (a.y as f32) * sy_q, m.center[2] + (a.z as f32) * sz_q];
                            let v1 = [m.center[0] + (b.x as f32) * sx_q, m.center[1] + (b.y as f32) * sy_q, m.center[2] + (b.z as f32) * sz_q];
                            let v2 = [m.center[0] + (c.x as f32) * sx_q, m.center[1] + (c.y as f32) * sy_q, m.center[2] + (c.z as f32) * sz_q];
                            let fnrm = cross(sub(v2, v0), sub(v1, v0));
                            if dot(sub(lcenter, v0), fnrm) < -0.01 {
                                continue;
                            }
                            let q = closest_point_on_triangle(lcenter, v0, v1, v2);
                            let diff = sub(lcenter, q);
                            let dist_sq = dot(diff, diff);
                            if dist_sq < r2 && dist_sq > 1e-10 {
                                let dist = sqrtf_approx(dist_sq);
                                let pen = eff_r - dist;
                                let ln = scale(diff, 1.0 / dist);
                                let wn = rot_local_to_world(&cp.basis, ln);
                                if pen <= 1e-5 {
                                    if wn[2] >= 0.65 {
                                        *on_ground = true;
                                    }
                                    continue;
                                }
                                if z_off <= eff_r + 1e-3 && wn[2] < 0.65 {
                                    let wq = rot_local_to_world(&cp.basis, q);
                                    let contact_z = cp.pos[2] + wq[2];
                                    let step_dz = contact_z - pos[2];
                                    if step_dz > 0.0 && step_dz <= 0.16 {
                                        pos[2] = contact_z;
                                        let lstep = rot_world_to_local(&cp.basis, [0.0, 0.0, step_dz]);
                                        lcenter[0] += lstep[0];
                                        lcenter[1] += lstep[1];
                                        lcenter[2] += lstep[2];
                                        if vel[2] < 0.0 { vel[2] = 0.0; }
                                        *on_ground = true;
                                        continue;
                                    }
                                }
                                lcenter[0] += ln[0] * pen;
                                lcenter[1] += ln[1] * pen;
                                lcenter[2] += ln[2] * pen;
                                pos[0] += wn[0] * pen;
                                pos[1] += wn[1] * pen;
                                pos[2] += wn[2] * pen;
                                let vn = dot(*vel, wn);
                                if vn < 0.0 {
                                    vel[0] -= wn[0] * vn;
                                    vel[1] -= wn[1] * vn;
                                    vel[2] -= wn[2] * vn;
                                }
                                if wn[2] >= 0.65 {
                                    *on_ground = true;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Raycast against a yaw-oriented bounding box (used for Vehicles & Closed Doors).
pub fn raycast_obb(
    origin: [f32; 3],
    dir: [f32; 3],
    max_t: f32,
    box_pos: [f32; 3],
    box_yaw: f32,
    local_center: [f32; 3],
    local_half: [f32; 3],
) -> Option<RayHit> {
    let (sy, cy) = crate::sim_sin_cos(box_yaw);
    let rel = sub(origin, box_pos);
    let lorig = [cy * rel[0] + sy * rel[1], -sy * rel[0] + cy * rel[1], rel[2]];
    let ldir = [cy * dir[0] + sy * dir[1], -sy * dir[0] + cy * dir[1], dir[2]];
    let bmin = [
        local_center[0] - local_half[0],
        local_center[1] - local_half[1],
        local_center[2] - local_half[2],
    ];
    let bmax = [
        local_center[0] + local_half[0],
        local_center[1] + local_half[1],
        local_center[2] + local_half[2],
    ];
    let mut tmin = 0.0f32;
    let mut tmax = max_t;
    let mut hit_axis = 0usize;
    let mut hit_sign = -1.0f32;

    for a in 0..3 {
        if ldir[a].abs() < 1e-7 {
            if lorig[a] < bmin[a] || lorig[a] > bmax[a] {
                return None;
            }
        } else {
            let inv = 1.0 / ldir[a];
            let mut t0 = (bmin[a] - lorig[a]) * inv;
            let mut t1 = (bmax[a] - lorig[a]) * inv;
            let mut sgn = -1.0f32;
            if t0 > t1 {
                core::mem::swap(&mut t0, &mut t1);
                sgn = 1.0;
            }
            if t0 > tmin {
                tmin = t0;
                hit_axis = a;
                hit_sign = sgn;
            }
            if t1 < tmax {
                tmax = t1;
            }
            if tmax < tmin {
                return None;
            }
        }
    }
    if tmin <= 1e-4 || tmin >= max_t {
        return None;
    }
    let mut ln = [0.0f32; 3];
    ln[hit_axis] = hit_sign;
    let wn = [cy * ln[0] - sy * ln[1], sy * ln[0] + cy * ln[1], ln[2]];
    Some(RayHit {
        t: tmin,
        point: [origin[0] + dir[0] * tmin, origin[1] + dir[1] * tmin, origin[2] + dir[2] * tmin],
        normal: wn,
        flags: 0,
        tri_idx: u32::MAX,
    })
}


/// Single-sphere world contact query (OpenCE `compute_ground_plane` mass-point sphere vs BSP + solid props).
/// Returns the deepest penetrating contact `(outward_normal, depth = radius - dist)` if any solid surface
/// intersects the sphere `(center, radius)`. Zero-alloc, `f32`-only, grid-accelerated.
pub fn sphere_contact_world(
    center: [f32; 3],
    radius: f32,
    world: CollisionWorld<'_>,
) -> Option<([f32; 3], f32)> {
    let r2 = radius * radius;
    let cx_min = center[0] - radius;
    let cx_max = center[0] + radius;
    let cy_min = center[1] - radius;
    let cy_max = center[1] + radius;
    let cz_min = center[2] - radius;
    let cz_max = center[2] + radius;

    let mut best_depth = 0.0f32;
    let mut best_normal = [0.0f32, 0.0, 1.0];

    let test_tri = |tri: &PackCollisionTri,
                    abs_ti: u32,
                    best_depth: &mut f32,
                    best_normal: &mut [f32; 3]| {
        if (tri.flags & COL_FLAG_BREAKABLE) != 0 && world.broken_glass.contains(&abs_ti) {
            return;
        }
        if (tri.v0[0] > cx_max && tri.v1[0] > cx_max && tri.v2[0] > cx_max)
            || (tri.v0[0] < cx_min && tri.v1[0] < cx_min && tri.v2[0] < cx_min)
            || (tri.v0[1] > cy_max && tri.v1[1] > cy_max && tri.v2[1] > cy_max)
            || (tri.v0[1] < cy_min && tri.v1[1] < cy_min && tri.v2[1] < cy_min)
            || (tri.v0[2] > cz_max && tri.v1[2] > cz_max && tri.v2[2] > cz_max)
            || (tri.v0[2] < cz_min && tri.v1[2] < cz_min && tri.v2[2] < cz_min)
        {
            return;
        }
        let plane_dist = dot(tri.normal, center) + tri.d;
        if plane_dist.abs() > radius {
            return;
        }
        let q = closest_point_on_triangle(center, tri.v0, tri.v1, tri.v2);
        let diff = sub(center, q);
        let dist_sq = dot(diff, diff);
        if dist_sq < r2 {
            if dist_sq > 1e-10 {
                let dist = sqrtf_approx(dist_sq);
                let depth = radius - dist;
                if depth > *best_depth {
                    *best_depth = depth;
                    *best_normal = scale(diff, 1.0 / dist);
                }
            } else {
                // Sphere center lies on the triangle surface: push out along front normal
                let depth = radius;
                if depth > *best_depth {
                    *best_depth = depth;
                    *best_normal = tri.normal;
                }
            }
        }
    };

    if let Some(hdr) = world.header {
        let dim = hdr.grid_dim as i32;
        if dim > 0 && world.cells.len() >= (dim * dim) as usize {
            let gx0 = (((cx_min - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
            let gx1 = (((cx_max - hdr.grid_min[0]) * hdr.grid_inv_cell[0]) as i32).clamp(0, dim - 1);
            let gy0 = (((cy_min - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
            let gy1 = (((cy_max - hdr.grid_min[1]) * hdr.grid_inv_cell[1]) as i32).clamp(0, dim - 1);
            for gy in gy0..=gy1 {
                for gx in gx0..=gx1 {
                    let cell = world.cells[(gy * dim + gx) as usize];
                    let start = cell.start as usize;
                    let end = (start + cell.count as usize).min(world.tris.len());
                    for (rel_ti, tri) in world.tris[start..end].iter().enumerate() {
                        test_tri(tri, (start + rel_ti) as u32, &mut best_depth, &mut best_normal);
                    }
                }
            }
        } else {
            for (ti, tri) in world.tris.iter().enumerate() {
                test_tri(tri, ti as u32, &mut best_depth, &mut best_normal);
            }
        }
    } else {
        for (ti, tri) in world.tris.iter().enumerate() {
            test_tri(tri, ti as u32, &mut best_depth, &mut best_normal);
        }
    }

    // Solid props (rocks, boulders, pine tree trunks, crates) via PropCollisionGrid
    if !world.prop_bytes.is_empty() {
        sphere_contact_props(
            center,
            radius,
            world.prop_bytes,
            world.bsp_mask,
            world.prop_grid,
            &mut best_depth,
            &mut best_normal,
        );
    }

    if best_depth > 1e-5 {
        Some((best_normal, best_depth))
    } else {
        None
    }
}

fn sphere_contact_props(
    center: [f32; 3],
    radius: f32,
    prop_bytes: &[u8],
    bsp_mask: u16,
    grid: Option<&PropCollisionGrid>,
    best_depth: &mut f32,
    best_normal: &mut [f32; 3],
) {
    use pack_format::prop_pack::{
        parse_prop_header, prop_models, prop_parts, prop_placements, prop_verts, PROP_BLEND_OPAQUE,
    };
    let Some(hdr) = parse_prop_header(prop_bytes) else {
        return;
    };
    let models = prop_models(prop_bytes, hdr);
    let r2 = radius * radius;

    let test_prop_mesh = |pl_pos: [f32; 3],
                          basis: &[[f32; 3]; 3],
                          m: &pack_format::prop_pack::PackPropModel,
                          best_depth: &mut f32,
                          best_normal: &mut [f32; 3]| {
        let sx = m.scale[0];
        let sy = m.scale[1];
        let sz = m.scale[2];
        let sx_q = sx * INV_PROP_Q;
        let sy_q = sy * INV_PROP_Q;
        let sz_q = sz * INV_PROP_Q;
        let inv_qx = if sx > 1e-5 { 32767.0 / sx } else { 0.0 };
        let inv_qy = if sy > 1e-5 { 32767.0 / sy } else { 0.0 };
        let inv_qz = if sz > 1e-5 { 32767.0 / sz } else { 0.0 };
        let lcenter = rot_world_to_local(basis, sub(center, pl_pos));
        if lcenter[0] + radius < m.center[0] - sx
            || lcenter[0] - radius > m.center[0] + sx
            || lcenter[1] + radius < m.center[1] - sy
            || lcenter[1] - radius > m.center[1] + sy
            || lcenter[2] + radius < m.center[2] - sz
            || lcenter[2] - radius > m.center[2] + sz
        {
            return;
        }
        let qx0 = (((lcenter[0] - radius - m.center[0]) * inv_qx) as i32 - 2).clamp(-32768, 32767);
        let qx1 = (((lcenter[0] + radius - m.center[0]) * inv_qx) as i32 + 2).clamp(-32768, 32767);
        let qy0 = (((lcenter[1] - radius - m.center[1]) * inv_qy) as i32 - 2).clamp(-32768, 32767);
        let qy1 = (((lcenter[1] + radius - m.center[1]) * inv_qy) as i32 + 2).clamp(-32768, 32767);
        let qz0 = (((lcenter[2] - radius - m.center[2]) * inv_qz) as i32 - 2).clamp(-32768, 32767);
        let qz1 = (((lcenter[2] + radius - m.center[2]) * inv_qz) as i32 + 2).clamp(-32768, 32767);

        for part in prop_parts(prop_bytes, m) {
            if part.blend != PROP_BLEND_OPAQUE {
                continue;
            }
            let verts = prop_verts(prop_bytes, part);
            let tri_count = verts.len() / 3;
            for ti in 0..tri_count {
                let a = &verts[ti * 3];
                let b = &verts[ti * 3 + 1];
                let c = &verts[ti * 3 + 2];
                let ax = a.x as i32; let bx = b.x as i32; let cx = c.x as i32;
                if (ax > qx1 && bx > qx1 && cx > qx1) || (ax < qx0 && bx < qx0 && cx < qx0) {
                    continue;
                }
                let ay = a.y as i32; let by = b.y as i32; let cy = c.y as i32;
                if (ay > qy1 && by > qy1 && cy > qy1) || (ay < qy0 && by < qy0 && cy < qy0) {
                    continue;
                }
                let az = a.z as i32; let bz = b.z as i32; let cz = c.z as i32;
                if (az > qz1 && bz > qz1 && cz > qz1) || (az < qz0 && bz < qz0 && cz < qz0) {
                    continue;
                }
                let v0 = [m.center[0] + (a.x as f32) * sx_q, m.center[1] + (a.y as f32) * sy_q, m.center[2] + (a.z as f32) * sz_q];
                let v1 = [m.center[0] + (b.x as f32) * sx_q, m.center[1] + (b.y as f32) * sy_q, m.center[2] + (b.z as f32) * sz_q];
                let v2 = [m.center[0] + (c.x as f32) * sx_q, m.center[1] + (c.y as f32) * sy_q, m.center[2] + (c.z as f32) * sz_q];
                let fnrm = cross(sub(v2, v0), sub(v1, v0));
                if dot(sub(lcenter, v0), fnrm) < -0.01 {
                    continue;
                }
                let q = closest_point_on_triangle(lcenter, v0, v1, v2);
                let diff = sub(lcenter, q);
                let dist_sq = dot(diff, diff);
                if dist_sq < r2 && dist_sq > 1e-10 {
                    let dist = sqrtf_approx(dist_sq);
                    let depth = radius - dist;
                    if depth > *best_depth {
                        let ln = scale(diff, 1.0 / dist);
                        *best_depth = depth;
                        *best_normal = rot_local_to_world(basis, ln);
                    }
                }
            }
        }
    };

    if let Some(g) = grid {
        if g.matches(prop_bytes, bsp_mask) {
            if g.prop_count == 0 {
                return;
            }
            let dim_i = PROP_GRID_DIM as i32;
            let gx0 = (((center[0] - radius - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
            let gx1 = (((center[0] + radius - g.grid_min[0]) * g.grid_inv_cell[0]) as i32).clamp(0, dim_i - 1);
            let gy0 = (((center[1] - radius - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
            let gy1 = (((center[1] + radius - g.grid_min[1]) * g.grid_inv_cell[1]) as i32).clamp(0, dim_i - 1);
            let mut visited = [0u64; MAX_CACHED_SOLID_PROPS / 64];
            for gy in gy0..=gy1 {
                for gx in gx0..=gx1 {
                    let (st, cnt) = g.cells[(gy * dim_i + gx) as usize];
                    let s = st as usize;
                    let e = (s + cnt as usize).min(g.ref_count);
                    for &pidx_u16 in &g.refs[s..e] {
                        let pi = pidx_u16 as usize;
                        let w = pi >> 6;
                        let bit = 1u64 << (pi & 63);
                        if (visited[w] & bit) != 0 {
                            continue;
                        }
                        visited[w] |= bit;
                        let cp = &g.props[pi];
                        let dx0 = center[0] - cp.pos[0];
                        let dy0 = center[1] - cp.pos[1];
                        let br = cp.broad_r + radius + 0.5;
                        if dx0.abs() > br || dy0.abs() > br || dx0 * dx0 + dy0 * dy0 > br * br {
                            continue;
                        }
                        if center[2] + radius < cp.z_lo - 0.5 || center[2] - radius > cp.z_hi + 0.5 {
                            continue;
                        }
                        if (cp.flags & CACHED_PROP_TREE) != 0 {
                            let min_d = cp.trunk_r + radius;
                            let d2 = dx0 * dx0 + dy0 * dy0;
                            if d2 < min_d * min_d {
                                let d = sqrtf_approx(d2);
                                let depth = min_d - d;
                                if depth > *best_depth {
                                    let (nx, ny) = if d > 1e-4 { (dx0 / d, dy0 / d) } else { (1.0, 0.0) };
                                    *best_depth = depth;
                                    *best_normal = [nx, ny, 0.0];
                                }
                            }
                            continue;
                        }
                        if (cp.flags & CACHED_PROP_OPAQUE) == 0 {
                            continue;
                        }
                        let Some(m) = models.get(cp.model_index as usize) else {
                            continue;
                        };
                        test_prop_mesh(cp.pos, &cp.basis, m, best_depth, best_normal);
                    }
                }
            }
            return;
        }
    }

    // Fallback when no PropCollisionGrid is cached
    let placements = prop_placements(prop_bytes, hdr);
    for pl in placements {
        if pl.kind >= 2 || (pl.bsp_mask & bsp_mask) == 0 || pl.model_index == u16::MAX {
            continue;
        }
        let quick_r = pl.radius + radius + 2.0;
        let dx0 = center[0] - pl.pos[0];
        if dx0.abs() > quick_r { continue; }
        let dy0 = center[1] - pl.pos[1];
        if dy0.abs() > quick_r { continue; }
        let Some(m) = models.get(pl.model_index as usize) else { continue; };
        if !is_static_solid_prop(pl, m) { continue; }
        let (has_opaque, is_tree) = classify_prop_model(prop_bytes, m);
        if is_tree {
            if center[2] + radius < pl.pos[2] - 0.5 || center[2] - radius > pl.pos[2] + m.center[2] + m.scale[2] {
                continue;
            }
            let trunk_r = (m.scale[0].min(m.scale[1]) * 0.14).clamp(0.16, 0.28);
            let min_d = trunk_r + radius;
            let d2 = dx0 * dx0 + dy0 * dy0;
            if d2 < min_d * min_d {
                let d = sqrtf_approx(d2);
                let depth = min_d - d;
                if depth > *best_depth {
                    let (nx, ny) = if d > 1e-4 { (dx0 / d, dy0 / d) } else { (1.0, 0.0) };
                    *best_depth = depth;
                    *best_normal = [nx, ny, 0.0];
                }
            }
            continue;
        }
        if !has_opaque { continue; }
        let basis = prop_rot_basis(pl.rot);
        test_prop_mesh(pl.pos, &basis, m, best_depth, best_normal);
    }
}
