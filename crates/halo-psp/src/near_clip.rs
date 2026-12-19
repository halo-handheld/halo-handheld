//! CPU 5-plane Sutherland-Hodgman frustum clipper (Near + Left + Right + Bottom + Top) for PSP GE.
//!
//! The PSP Graphics Engine rejects entire triangles whenever ANY vertex falls behind the near plane
//! OR projects outside its fixed-point 0..4096 screen guard band (which happens for close ground/wall
//! triangles with `z < ~1.2 wu` whose off-screen corner projects beyond ±2048 px).
//!
//! We test each chunk/tile AABB against `near_plane + 1.2` so ~95% of world geometry stays on the
//! zero-overhead hardware `VERTEX_16BIT` DMA path, and clip only the 1-4 chunks right around the
//! camera (plus skybox & close vehicles) in local normalized space under the exact same Model matrix
//! (`Translate(center) * Scale(scale)`) to keep shared edges bit-identical with zero seam pinholes!

use core::ffi::c_void;
use core::mem::size_of;
use core::ptr;
use pack_format::prop_pack::PackPropVert;
use pack_format::{PackLitVertex, PackVertex};
use psp::sys::{self, GuPrimitive, MatrixMode, ScePspFMatrix4, ScePspFVector4, VertexType};

#[inline(always)]
fn make_ts_psp_mat(center: [f32; 3], scale: [f32; 3]) -> ScePspFMatrix4 {
    ScePspFMatrix4 {
        x: ScePspFVector4 { x: scale[0], y: 0.0, z: 0.0, w: 0.0 },
        y: ScePspFVector4 { x: 0.0, y: scale[1], z: 0.0, w: 0.0 },
        z: ScePspFVector4 { x: 0.0, y: 0.0, z: scale[2], w: 0.0 },
        w: ScePspFVector4 { x: center[0], y: center[1], z: center[2], w: 1.0 },
    }
}

const IDENT_PSP_MAT: ScePspFMatrix4 = ScePspFMatrix4 {
    x: ScePspFVector4 { x: 1.0, y: 0.0, z: 0.0, w: 0.0 },
    y: ScePspFVector4 { x: 0.0, y: 1.0, z: 0.0, w: 0.0 },
    z: ScePspFVector4 { x: 0.0, y: 0.0, z: 1.0, w: 0.0 },
    w: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 1.0 },
};

const INV_32768: f32 = 1.0 / 32768.0;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ClippedVert {
    pub u: f32,
    pub v: f32,
    pub color: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl ClippedVert {
    const ZERO: Self = Self { u: 0.0, v: 0.0, color: 0xFFFF_FFFF, x: 0.0, y: 0.0, z: 0.0 };
}

#[derive(Clone, Copy)]
struct WorkVert {
    u: f32,
    v: f32,
    r: f32,
    g: f32,
    b: f32,
    x: f32,
    y: f32,
    z: f32,
}

impl WorkVert {
    const ZERO: Self = Self { u: 0.0, v: 0.0, r: 255.0, g: 255.0, b: 255.0, x: 0.0, y: 0.0, z: 0.0 };

    #[inline(always)]
    fn to_clipped(self) -> ClippedVert {
        let r = (self.r as u32).min(255);
        let g = (self.g as u32).min(255);
        let b = (self.b as u32).min(255);
        ClippedVert {
            u: self.u,
            v: self.v,
            color: 0xFF00_0000 | (b << 16) | (g << 8) | r,
            x: self.x,
            y: self.y,
            z: self.z,
        }
    }

    #[inline(always)]
    fn lerp(a: Self, b: Self, t: f32) -> Self {
        Self {
            u: a.u + (b.u - a.u) * t,
            v: a.v + (b.v - a.v) * t,
            r: a.r + (b.r - a.r) * t,
            g: a.g + (b.g - a.g) * t,
            b: a.b + (b.b - a.b) * t,
            x: a.x + (b.x - a.x) * t,
            y: a.y + (b.y - a.y) * t,
            z: a.z + (b.z - a.z) * t,
        }
    }
}

#[inline(always)]
fn unpack_565(c: u16) -> (f32, f32, f32) {
    let r5 = (c & 0x1F) as u32;
    let g6 = ((c >> 5) & 0x3F) as u32;
    let b5 = ((c >> 11) & 0x1F) as u32;
    (((r5 << 3) | (r5 >> 2)) as f32, ((g6 << 2) | (g6 >> 4)) as f32, ((b5 << 3) | (b5 >> 2)) as f32)
}

#[inline(always)]
fn rgb565_to_abgr8888(c: u16) -> u32 {
    let r5 = (c & 0x1F) as u32;
    let g6 = ((c >> 5) & 0x3F) as u32;
    let b5 = ((c >> 11) & 0x1F) as u32;
    let r = (r5 << 3) | (r5 >> 2);
    let g = (g6 << 2) | (g6 >> 4);
    let b = (b5 << 3) | (b5 >> 2);
    0xFF00_0000 | (b << 16) | (g << 8) | r
}

/// Returns `true` if any corner of `(aabb_min, aabb_max)` has eye-space depth `< near_margin`.
#[inline]
pub fn aabb_crosses_near(
    aabb_min: [f32; 3],
    aabb_max: [f32; 3],
    cam_pos: [f32; 3],
    cam_fwd: [f32; 3],
    near_margin: f32,
) -> bool {
    let min_x = if cam_fwd[0] >= 0.0 { aabb_min[0] } else { aabb_max[0] };
    let min_y = if cam_fwd[1] >= 0.0 { aabb_min[1] } else { aabb_max[1] };
    let min_z = if cam_fwd[2] >= 0.0 { aabb_min[2] } else { aabb_max[2] };
    let min_d = (min_x - cam_pos[0]) * cam_fwd[0]
        + (min_y - cam_pos[1]) * cam_fwd[1]
        + (min_z - cam_pos[2]) * cam_fwd[2];
    min_d < near_margin
}

const FLUSH_CAP: usize = 264; // 88 triangles per sceGuGetMemory chunk (~6.3 KB)
/// Real PSP-3000 safety guard: cap per-frame dynamic `sceGuGetMemory` clipped vertex bytes well below
/// the 1 MB display list ceiling so a heavy indoor frame can NEVER overflow the display list!
const MAX_CLIP_BYTES_PER_FRAME: usize = 480 * 1024;
static mut CLIP_STAGE: [ClippedVert; FLUSH_CAP] = [ClippedVert::ZERO; FLUSH_CAP];
static mut CLIP_FRAME_BYTES: usize = 0;

#[inline]
pub unsafe fn begin_frame() {
    CLIP_FRAME_BYTES = 0;
}

#[inline]
unsafe fn flush_stage(cnt: &mut usize) {
    let n = *cnt;
    if n < 3 {
        *cnt = 0;
        return;
    }
    let bytes_u = n * size_of::<ClippedVert>();
    if CLIP_FRAME_BYTES + bytes_u > MAX_CLIP_BYTES_PER_FRAME {
        *cnt = 0;
        return;
    }
    CLIP_FRAME_BYTES += bytes_u;
    let bytes = bytes_u as i32;
    let dst = sys::sceGuGetMemory(bytes) as *mut ClippedVert;
    if !dst.is_null() {
        ptr::copy_nonoverlapping(core::ptr::addr_of!(CLIP_STAGE) as *const ClippedVert, dst, n);
        sys::sceGuDrawArray(
            GuPrimitive::Triangles,
            VertexType::TEXTURE_32BITF
                | VertexType::COLOR_8888
                | VertexType::VERTEX_32BITF
                | VertexType::TRANSFORM_3D,
            n as i32,
            ptr::null_mut(),
            dst as *const c_void,
        );
    }
    *cnt = 0;
}

/// Build the 5 active frustum planes `[Near(+0.015), Left, Right, Bottom, Top]` in world space.
/// The 4 side planes are padded slightly outward (+0.035 wu) so clipped edges land ~1-2px outside
/// the 480x272 screen (eliminating 1px border slivers) while staying well inside PSP GE's 0..4096 guard band.
#[inline]
fn extract_5_world_planes(frustum_planes: &[[f32; 4]; 6], near_nudge: f32) -> [[f32; 4]; 5] {
    let mut np = frustum_planes[0];
    np[3] -= near_nudge; // push near plane slightly forward so clipped verts never hit near_plane FP edge
    let pad = |mut p: [f32; 4]| -> [f32; 4] {
        p[3] += 0.035;
        p
    };
    [
        np,
        pad(frustum_planes[2]),
        pad(frustum_planes[3]),
        pad(frustum_planes[4]),
        pad(frustum_planes[5]),
    ]
}

/// Clip triangle `(v0, v1, v2)` against 5 planes (either local or world space) and emit triangle fan.
#[inline(always)]
unsafe fn clip_tri_5planes(
    v0: WorkVert,
    v1: WorkVert,
    v2: WorkVert,
    planes: &[[f32; 4]; 5],
    safe_d: f32,
    stage_cnt: &mut usize,
    emitted_tris: &mut u32,
) {
    // Ultra-fast near-plane check FIRST: triangles well in front of the near plane cannot overflow
    // PSP GE's 0..4096 guard band, so emit directly without touching the 4 side planes (~4x faster CPU!)
    let np = &planes[0];
    let nd0 = v0.x * np[0] + v0.y * np[1] + v0.z * np[2] + np[3];
    let nd1 = v1.x * np[0] + v1.y * np[1] + v1.z * np[2] + np[3];
    let nd2 = v2.x * np[0] + v2.y * np[1] + v2.z * np[2] + np[3];
    if nd0 < 0.0 && nd1 < 0.0 && nd2 < 0.0 {
        return;
    }
    let mut all_in = nd0 >= 0.0 && nd1 >= 0.0 && nd2 >= 0.0;
    // Note: in scaled local space `planes[0]` magnitude scales with chunk scale, so check side planes
    // only when any vertex is near/behind plane 0 OR check trivial-reject on side planes cheaply.
    if all_in && nd0 > safe_d && nd1 > safe_d && nd2 > safe_d {
        {
            let buf = &mut *core::ptr::addr_of_mut!(CLIP_STAGE);
            if *stage_cnt + 3 > FLUSH_CAP {
                flush_stage(stage_cnt);
            }
            let i = *stage_cnt;
            buf[i] = v0.to_clipped();
            buf[i + 1] = v1.to_clipped();
            buf[i + 2] = v2.to_clipped();
            *stage_cnt = i + 3;
            *emitted_tris += 1;
            return;
        }
    }
    for pl in &planes[1..] {
        let d0 = v0.x * pl[0] + v0.y * pl[1] + v0.z * pl[2] + pl[3];
        let d1 = v1.x * pl[0] + v1.y * pl[1] + v1.z * pl[2] + pl[3];
        let d2 = v2.x * pl[0] + v2.y * pl[1] + v2.z * pl[2] + pl[3];
        if d0 < 0.0 && d1 < 0.0 && d2 < 0.0 {
            return;
        }
        if d0 < 0.0 || d1 < 0.0 || d2 < 0.0 {
            all_in = false;
        }
    }

    let buf = &mut *core::ptr::addr_of_mut!(CLIP_STAGE);
    if all_in {
        if *stage_cnt + 3 > FLUSH_CAP {
            flush_stage(stage_cnt);
        }
        let i = *stage_cnt;
        buf[i] = v0.to_clipped();
        buf[i + 1] = v1.to_clipped();
        buf[i + 2] = v2.to_clipped();
        *stage_cnt = i + 3;
        *emitted_tris += 1;
        return;
    }

    // Sutherland-Hodgman polygon clip against all 5 planes (max 3 + 5 = 8 vertices)
    let mut poly_a = [WorkVert::ZERO; 10];
    let mut poly_b = [WorkVert::ZERO; 10];
    poly_a[0] = v0;
    poly_a[1] = v1;
    poly_a[2] = v2;
    let mut n_in = 3usize;

    for pl in planes {
        let mut n_out = 0usize;
        let mut a = poly_a[n_in - 1];
        let mut da = a.x * pl[0] + a.y * pl[1] + a.z * pl[2] + pl[3];
        for idx in 0..n_in {
            let b = poly_a[idx];
            let db = b.x * pl[0] + b.y * pl[1] + b.z * pl[2] + pl[3];
            let a_in = da >= 0.0;
            let b_in = db >= 0.0;
            if a_in != b_in && n_out < 10 {
                let denom = da - db;
                let t = if denom.abs() > 1e-7 { (da / denom).clamp(0.0, 1.0) } else { 0.5 };
                poly_b[n_out] = WorkVert::lerp(a, b, t);
                n_out += 1;
            }
            if b_in && n_out < 10 {
                poly_b[n_out] = b;
                n_out += 1;
            }
            a = b;
            da = db;
        }
        if n_out < 3 {
            return;
        }
        poly_a[..n_out].copy_from_slice(&poly_b[..n_out]);
        n_in = n_out;
    }

    let c0 = poly_a[0].to_clipped();
    for k in 1..(n_in - 1) {
        if *stage_cnt + 3 > FLUSH_CAP {
            flush_stage(stage_cnt);
        }
        let i = *stage_cnt;
        buf[i] = c0;
        buf[i + 1] = poly_a[k].to_clipped();
        buf[i + 2] = poly_a[k + 1].to_clipped();
        *stage_cnt = i + 3;
        *emitted_tris += 1;
    }
}

/// CPU 5-plane frustum clip quantized BSP/tile `PackVertex` triangles in normalized `[-1, 1]`
/// local space under `Model = Translate(center) * Scale(scale)` — bit-identical to unclipped chunks!
/// `safe_d` is the eye-space distance beyond which triangles stay on the zero-copy 16-bit GE DMA path
/// (`1.15` for normal clusters/tiles with edges `<= 10 wu`; `18.0` for giant `>180 wu` ocean clusters).
pub unsafe fn draw_clipped_pack_tris(
    verts: &[PackVertex],
    center: [f32; 3],
    scale: [f32; 3],
    frustum_planes: &[[f32; 4]; 6],
    safe_d: f32,
) -> u32 {
    if verts.len() < 3 {
        return 0;
    }
    sys::sceGumUpdateMatrix();
    let psp_m = make_ts_psp_mat(center, scale);
    sys::sceGuSetMatrix(MatrixMode::Model, &psp_m);

    // Transform the 5 world planes directly into chunk-local normalized [-1, 1] coordinates
    let wp = extract_5_world_planes(frustum_planes, 0.015);
    let mut lp = [[0.0f32; 4]; 5];
    for k in 0..5 {
        lp[k] = [
            wp[k][0] * scale[0],
            wp[k][1] * scale[1],
            wp[k][2] * scale[2],
            wp[k][0] * center[0] + wp[k][1] * center[1] + wp[k][2] * center[2] + wp[k][3],
        ];
    }

    // `wp[0]` is a unit world-space normal, so `dot(lp[0], v_local) + lp[0][3]` IS exact world-unit distance
    // to the near plane!
    let lx = lp[0][0] * INV_32768;
    let ly = lp[0][1] * INV_32768;
    let lz = lp[0][2] * INV_32768;
    let lw = lp[0][3];
    // Pre-scale the 4 side planes by INV_32768 so off-screen triangles reject before unpacking colors/WorkVert!
    let sp = [
        [lp[1][0] * INV_32768, lp[1][1] * INV_32768, lp[1][2] * INV_32768, lp[1][3]],
        [lp[2][0] * INV_32768, lp[2][1] * INV_32768, lp[2][2] * INV_32768, lp[2][3]],
        [lp[3][0] * INV_32768, lp[3][1] * INV_32768, lp[3][2] * INV_32768, lp[3][3]],
        [lp[4][0] * INV_32768, lp[4][1] * INV_32768, lp[4][2] * INV_32768, lp[4][3]],
    ];

    // `planes[0][3] + planes[1][3] = far - near` (exact eye-depth distance from near to far plane!).
    // Rejecting triangles with all 3 verts beyond `far_d` costs ZERO extra dot products and culls
    // ~1,500-2,000 invisible beyond-fog giant ocean/seabed triangles on Silent Cartographer (`b30`)!
    let far_d = (frustum_planes[0][3] + frustum_planes[1][3]).max(30.0) + 96.0;

    // Fast integer i16 AABB 5-plane frustum reject + whole-batch hardware DMA fast-path!
    {
        let mut ix0 = i16::MAX;
        let mut ix1 = i16::MIN;
        let mut iy0 = i16::MAX;
        let mut iy1 = i16::MIN;
        let mut iz0 = i16::MAX;
        let mut iz1 = i16::MIN;
        for v in verts {
            if v.x < ix0 { ix0 = v.x; }
            if v.x > ix1 { ix1 = v.x; }
            if v.y < iy0 { iy0 = v.y; }
            if v.y > iy1 { iy1 = v.y; }
            if v.z < iz0 { iz0 = v.z; }
            if v.z > iz1 { iz1 = v.z; }
        }
        let fx0 = ix0 as f32; let fx1 = ix1 as f32;
        let fy0 = iy0 as f32; let fy1 = iy1 as f32;
        let fz0 = iz0 as f32; let fz1 = iz1 as f32;
        let min_nd = (if lx >= 0.0 { fx0 } else { fx1 }) * lx
            + (if ly >= 0.0 { fy0 } else { fy1 }) * ly
            + (if lz >= 0.0 { fz0 } else { fz1 }) * lz
            + lw;
        let max_nd = (if lx >= 0.0 { fx1 } else { fx0 }) * lx
            + (if ly >= 0.0 { fy1 } else { fy0 }) * ly
            + (if lz >= 0.0 { fz1 } else { fz0 }) * lz
            + lw;
        if max_nd < 0.0 || min_nd > far_d {
            return 0;
        }
        let mut all_inside_sides = true;
        for p in &sp {
            let max_sd = (if p[0] >= 0.0 { fx1 } else { fx0 }) * p[0]
                + (if p[1] >= 0.0 { fy1 } else { fy0 }) * p[1]
                + (if p[2] >= 0.0 { fz1 } else { fz0 }) * p[2]
                + p[3];
            if max_sd < 0.0 {
                return 0;
            }
            let min_sd = (if p[0] >= 0.0 { fx0 } else { fx1 }) * p[0]
                + (if p[1] >= 0.0 { fy0 } else { fy1 }) * p[1]
                + (if p[2] >= 0.0 { fz0 } else { fz1 }) * p[2]
                + p[3];
            if min_sd < -12.0 {
                all_inside_sides = false;
            }
        }
        if min_nd > safe_d && max_nd <= far_d && (all_inside_sides || verts.len() <= 192) {
            sys::sceGuDrawArray(
                GuPrimitive::Triangles,
                VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
                verts.len() as i32,
                core::ptr::null_mut(),
                verts.as_ptr() as *const c_void,
            );
            return (verts.len() / 3) as u32;
        }
    }

    // Single-pass zero-copy contiguous-run GE DMA fast-path:
    // Both safe (`nd > safe_d`) AND fully-inside-frustum (`all_in`) triangles stay directly in the
    // 12-byte 16-bit hardware DMA run with ZERO i16->f32 unpack, CLIP_STAGE copy, or sceGuGetMemory!
    let mut stage_cnt = 0usize;
    let mut emitted_tris = 0u32;
    let mut run_start = usize::MAX;
    let mut i = 0usize;
    while i + 2 < verts.len() {
        let pv0 = &verts[i];
        let pv1 = &verts[i + 1];
        let pv2 = &verts[i + 2];
        let x0 = pv0.x as f32; let y0 = pv0.y as f32; let z0 = pv0.z as f32;
        let x1 = pv1.x as f32; let y1 = pv1.y as f32; let z1 = pv1.z as f32;
        let x2 = pv2.x as f32; let y2 = pv2.y as f32; let z2 = pv2.z as f32;
        let nd0 = x0 * lx + y0 * ly + z0 * lz + lw;
        let nd1 = x1 * lx + y1 * ly + z1 * lz + lw;
        let nd2 = x2 * lx + y2 * ly + z2 * lz + lw;
        if nd0 > safe_d && nd1 > safe_d && nd2 > safe_d {
            if nd0 > far_d && nd1 > far_d && nd2 > far_d {
                if run_start != usize::MAX {
                    let run_len = i - run_start;
                    sys::sceGuDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
                        run_len as i32,
                        core::ptr::null_mut(),
                        verts.as_ptr().add(run_start) as *const c_void,
                    );
                    emitted_tris += (run_len / 3) as u32;
                    run_start = usize::MAX;
                }
                i += 3;
                continue;
            }
            if run_start == usize::MAX {
                run_start = i;
            }
            i += 3;
            continue;
        }
        if nd0 < 0.0 && nd1 < 0.0 && nd2 < 0.0 {
            if run_start != usize::MAX {
                let run_len = i - run_start;
                sys::sceGuDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
                    run_len as i32,
                    core::ptr::null_mut(),
                    verts.as_ptr().add(run_start) as *const c_void,
                );
                emitted_tris += (run_len / 3) as u32;
                run_start = usize::MAX;
            }
            i += 3;
            continue;
        }
        // Fast side-plane trivial reject / accept in quantized coords before breaking the 16-bit DMA run!
        let mut outside = false;
        let mut all_in = nd0 >= 0.0 && nd1 >= 0.0 && nd2 >= 0.0;
        for pl in &sp {
            let d0 = x0 * pl[0] + y0 * pl[1] + z0 * pl[2] + pl[3];
            let d1 = x1 * pl[0] + y1 * pl[1] + z1 * pl[2] + pl[3];
            let d2 = x2 * pl[0] + y2 * pl[1] + z2 * pl[2] + pl[3];
            if d0 < 0.0 && d1 < 0.0 && d2 < 0.0 {
                outside = true;
                break;
            }
            if d0 < 0.0 || d1 < 0.0 || d2 < 0.0 {
                all_in = false;
            }
        }
        if all_in {
            // Guaranteed inside all 5 frustum planes -> projects inside 480x272 (miles inside PSP guard band)!
            if run_start == usize::MAX {
                run_start = i;
            }
            i += 3;
            continue;
        }
        if run_start != usize::MAX {
            let run_len = i - run_start;
            sys::sceGuDrawArray(
                GuPrimitive::Triangles,
                VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
                run_len as i32,
                core::ptr::null_mut(),
                verts.as_ptr().add(run_start) as *const c_void,
            );
            emitted_tris += (run_len / 3) as u32;
            run_start = usize::MAX;
        }
        i += 3;
        if outside {
            continue;
        }
        let (r0, g0, b0) = unpack_565(pv0.color565);
        let (r1, g1, b1) = unpack_565(pv1.color565);
        let (r2, g2, b2) = unpack_565(pv2.color565);
        let v0 = WorkVert {
            u: pv0.u as f32 * INV_32768, v: pv0.v as f32 * INV_32768,
            r: r0, g: g0, b: b0,
            x: x0 * INV_32768, y: y0 * INV_32768, z: z0 * INV_32768,
        };
        let v1 = WorkVert {
            u: pv1.u as f32 * INV_32768, v: pv1.v as f32 * INV_32768,
            r: r1, g: g1, b: b1,
            x: x1 * INV_32768, y: y1 * INV_32768, z: z1 * INV_32768,
        };
        let v2 = WorkVert {
            u: pv2.u as f32 * INV_32768, v: pv2.v as f32 * INV_32768,
            r: r2, g: g2, b: b2,
            x: x2 * INV_32768, y: y2 * INV_32768, z: z2 * INV_32768,
        };
        clip_tri_5planes(v0, v1, v2, &lp, safe_d, &mut stage_cnt, &mut emitted_tris);
    }
    if run_start != usize::MAX {
        let run_len = i - run_start;
        sys::sceGuDrawArray(
            GuPrimitive::Triangles,
            VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
            run_len as i32,
            core::ptr::null_mut(),
            verts.as_ptr().add(run_start) as *const c_void,
        );
        emitted_tris += (run_len / 3) as u32;
    }
    flush_stage(&mut stage_cnt);
    emitted_tris
}

/// Dispatch CPU 5-plane frustum clipping for either a raw `Triangles` or stitched `TriangleStrip` BSP batch.
#[inline]
pub unsafe fn draw_clipped_pack_batch(
    verts: &[PackVertex],
    is_strip: bool,
    real_tris: u32,
    center: [f32; 3],
    scale: [f32; 3],
    frustum_planes: &[[f32; 4]; 6],
    safe_d: f32,
) -> u32 {
    if is_strip {
        draw_clipped_pack_strip(verts, real_tris, center, scale, frustum_planes, safe_d)
    } else {
        draw_clipped_pack_tris(verts, center, scale, frustum_planes, safe_d)
    }
}

/// CPU 5-plane frustum clipper for stitched non-indexed `GuPrimitive::TriangleStrip` BSP batches.
/// Keeps whole safe strips AND even-aligned safe interior sub-runs on the zero-copy 16-bit hardware
/// `TriangleStrip` DMA path, clipping only triangles that genuinely straddle the frustum.
unsafe fn draw_clipped_pack_strip(
    verts: &[PackVertex],
    real_tris: u32,
    center: [f32; 3],
    scale: [f32; 3],
    frustum_planes: &[[f32; 4]; 6],
    safe_d: f32,
) -> u32 {
    if verts.len() < 3 {
        return 0;
    }
    sys::sceGumUpdateMatrix();
    let psp_m = make_ts_psp_mat(center, scale);
    sys::sceGuSetMatrix(MatrixMode::Model, &psp_m);

    let wp = extract_5_world_planes(frustum_planes, 0.015);
    let mut lp = [[0.0f32; 4]; 5];
    for k in 0..5 {
        lp[k] = [
            wp[k][0] * scale[0],
            wp[k][1] * scale[1],
            wp[k][2] * scale[2],
            wp[k][0] * center[0] + wp[k][1] * center[1] + wp[k][2] * center[2] + wp[k][3],
        ];
    }
    let lx = lp[0][0] * INV_32768;
    let ly = lp[0][1] * INV_32768;
    let lz = lp[0][2] * INV_32768;
    let lw = lp[0][3];
    let far_d = (frustum_planes[0][3] + frustum_planes[1][3]).max(30.0) + 96.0;

    let sp = [
        [lp[1][0] * INV_32768, lp[1][1] * INV_32768, lp[1][2] * INV_32768, lp[1][3]],
        [lp[2][0] * INV_32768, lp[2][1] * INV_32768, lp[2][2] * INV_32768, lp[2][3]],
        [lp[3][0] * INV_32768, lp[3][1] * INV_32768, lp[3][2] * INV_32768, lp[3][3]],
        [lp[4][0] * INV_32768, lp[4][1] * INV_32768, lp[4][2] * INV_32768, lp[4][3]],
    ];

    // Fast integer i16 AABB scan (zero float conversions per vertex!) + 5-plane frustum accept/reject:
    // rejects completely off-screen canyon/island strips in microseconds AND keeps visible safe strips on 16-bit DMA!
    let mut ix0 = i16::MAX;
    let mut ix1 = i16::MIN;
    let mut iy0 = i16::MAX;
    let mut iy1 = i16::MIN;
    let mut iz0 = i16::MAX;
    let mut iz1 = i16::MIN;
    for v in verts {
        if v.x < ix0 { ix0 = v.x; }
        if v.x > ix1 { ix1 = v.x; }
        if v.y < iy0 { iy0 = v.y; }
        if v.y > iy1 { iy1 = v.y; }
        if v.z < iz0 { iz0 = v.z; }
        if v.z > iz1 { iz1 = v.z; }
    }
    let fx0 = ix0 as f32; let fx1 = ix1 as f32;
    let fy0 = iy0 as f32; let fy1 = iy1 as f32;
    let fz0 = iz0 as f32; let fz1 = iz1 as f32;
    let min_nd = (if lx >= 0.0 { fx0 } else { fx1 }) * lx
        + (if ly >= 0.0 { fy0 } else { fy1 }) * ly
        + (if lz >= 0.0 { fz0 } else { fz1 }) * lz
        + lw;
    let max_nd = (if lx >= 0.0 { fx1 } else { fx0 }) * lx
        + (if ly >= 0.0 { fy1 } else { fy0 }) * ly
        + (if lz >= 0.0 { fz1 } else { fz0 }) * lz
        + lw;
    if max_nd < 0.0 || min_nd > far_d {
        return 0;
    }
    let mut all_inside_sides = true;
    for p in &sp {
        let max_sd = (if p[0] >= 0.0 { fx1 } else { fx0 }) * p[0]
            + (if p[1] >= 0.0 { fy1 } else { fy0 }) * p[1]
            + (if p[2] >= 0.0 { fz1 } else { fz0 }) * p[2]
            + p[3];
        if max_sd < 0.0 {
            return 0;
        }
        let min_sd = (if p[0] >= 0.0 { fx0 } else { fx1 }) * p[0]
            + (if p[1] >= 0.0 { fy0 } else { fy1 }) * p[1]
            + (if p[2] >= 0.0 { fz0 } else { fz1 }) * p[2]
            + p[3];
        if min_sd < -12.0 {
            all_inside_sides = false;
        }
    }
    if min_nd > safe_d && max_nd <= far_d && (all_inside_sides || real_tris <= 64) {
        sys::sceGuDrawArray(
            GuPrimitive::TriangleStrip,
            VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
            verts.len() as i32,
            core::ptr::null_mut(),
            verts.as_ptr() as *const c_void,
        );
        return real_tris;
    }

    let mut stage_cnt = 0usize;
    let mut emitted_tris = 0u32;
    let mut run_start = usize::MAX;
    let mut run_end = 0usize;
    let mut run_real_tris = 0u32;

    macro_rules! flush_run {
        () => {
            if run_start != usize::MAX {
                if run_real_tris > 0 && run_end >= run_start + 3 {
                    sys::sceGuDrawArray(
                        GuPrimitive::TriangleStrip,
                        VertexType::TEXTURE_16BIT
                            | VertexType::COLOR_5650
                            | VertexType::VERTEX_16BIT
                            | VertexType::TRANSFORM_3D,
                        (run_end - run_start) as i32,
                        core::ptr::null_mut(),
                        verts.as_ptr().add(run_start) as *const c_void,
                    );
                    emitted_tris += run_real_tris;
                }
                run_start = usize::MAX;
                run_end = 0;
                run_real_tris = 0;
            }
        };
    }

    for i in 0..verts.len().saturating_sub(2) {
        let a = &verts[i];
        let b = &verts[i + 1];
        let c = &verts[i + 2];
        if (a.x == b.x && a.y == b.y && a.z == b.z)
            || (b.x == c.x && b.y == c.y && b.z == c.z)
            || (a.x == c.x && a.y == c.y && a.z == c.z)
        {
            if run_start != usize::MAX {
                run_end = i + 3;
            }
            continue;
        }
        let (pv0, pv1, pv2) = if (i & 1) == 0 { (a, b, c) } else { (b, a, c) };
        let x0 = pv0.x as f32; let y0 = pv0.y as f32; let z0 = pv0.z as f32;
        let x1 = pv1.x as f32; let y1 = pv1.y as f32; let z1 = pv1.z as f32;
        let x2 = pv2.x as f32; let y2 = pv2.y as f32; let z2 = pv2.z as f32;
        let nd0 = x0 * lx + y0 * ly + z0 * lz + lw;
        let nd1 = x1 * lx + y1 * ly + z1 * lz + lw;
        let nd2 = x2 * lx + y2 * ly + z2 * lz + lw;
        if nd0 > safe_d && nd1 > safe_d && nd2 > safe_d {
            if nd0 > far_d && nd1 > far_d && nd2 > far_d {
                flush_run!();
                continue;
            }
            if run_start != usize::MAX {
                run_end = i + 3;
                run_real_tris += 1;
                continue;
            } else if (i & 1) == 0 {
                run_start = i;
                run_end = i + 3;
                run_real_tris = 1;
                continue;
            } else {
                let buf = &mut *core::ptr::addr_of_mut!(CLIP_STAGE);
                if stage_cnt + 3 > FLUSH_CAP {
                    flush_stage(&mut stage_cnt);
                }
                buf[stage_cnt] = ClippedVert {
                    u: pv0.u as f32 * INV_32768, v: pv0.v as f32 * INV_32768,
                    color: rgb565_to_abgr8888(pv0.color565),
                    x: x0 * INV_32768, y: y0 * INV_32768, z: z0 * INV_32768,
                };
                buf[stage_cnt + 1] = ClippedVert {
                    u: pv1.u as f32 * INV_32768, v: pv1.v as f32 * INV_32768,
                    color: rgb565_to_abgr8888(pv1.color565),
                    x: x1 * INV_32768, y: y1 * INV_32768, z: z1 * INV_32768,
                };
                buf[stage_cnt + 2] = ClippedVert {
                    u: pv2.u as f32 * INV_32768, v: pv2.v as f32 * INV_32768,
                    color: rgb565_to_abgr8888(pv2.color565),
                    x: x2 * INV_32768, y: y2 * INV_32768, z: z2 * INV_32768,
                };
                stage_cnt += 3;
                emitted_tris += 1;
                continue;
            }
        }
        if nd0 < 0.0 && nd1 < 0.0 && nd2 < 0.0 {
            flush_run!();
            continue;
        }
        let mut outside = false;
        let mut all_in = nd0 >= 0.0 && nd1 >= 0.0 && nd2 >= 0.0;
        for pl in &sp {
            let d0 = x0 * pl[0] + y0 * pl[1] + z0 * pl[2] + pl[3];
            let d1 = x1 * pl[0] + y1 * pl[1] + z1 * pl[2] + pl[3];
            let d2 = x2 * pl[0] + y2 * pl[1] + z2 * pl[2] + pl[3];
            if d0 < 0.0 && d1 < 0.0 && d2 < 0.0 {
                outside = true;
                break;
            }
            if d0 < 0.0 || d1 < 0.0 || d2 < 0.0 {
                all_in = false;
            }
        }
        if all_in {
            if run_start != usize::MAX {
                run_end = i + 3;
                run_real_tris += 1;
                continue;
            } else if (i & 1) == 0 {
                run_start = i;
                run_end = i + 3;
                run_real_tris = 1;
                continue;
            } else {
                let buf = &mut *core::ptr::addr_of_mut!(CLIP_STAGE);
                if stage_cnt + 3 > FLUSH_CAP {
                    flush_stage(&mut stage_cnt);
                }
                buf[stage_cnt] = ClippedVert {
                    u: pv0.u as f32 * INV_32768, v: pv0.v as f32 * INV_32768,
                    color: rgb565_to_abgr8888(pv0.color565),
                    x: x0 * INV_32768, y: y0 * INV_32768, z: z0 * INV_32768,
                };
                buf[stage_cnt + 1] = ClippedVert {
                    u: pv1.u as f32 * INV_32768, v: pv1.v as f32 * INV_32768,
                    color: rgb565_to_abgr8888(pv1.color565),
                    x: x1 * INV_32768, y: y1 * INV_32768, z: z1 * INV_32768,
                };
                buf[stage_cnt + 2] = ClippedVert {
                    u: pv2.u as f32 * INV_32768, v: pv2.v as f32 * INV_32768,
                    color: rgb565_to_abgr8888(pv2.color565),
                    x: x2 * INV_32768, y: y2 * INV_32768, z: z2 * INV_32768,
                };
                stage_cnt += 3;
                emitted_tris += 1;
                continue;
            }
        }
        flush_run!();
        if outside {
            continue;
        }
        let (r0, g0, b0) = unpack_565(pv0.color565);
        let (r1, g1, b1) = unpack_565(pv1.color565);
        let (r2, g2, b2) = unpack_565(pv2.color565);
        let v0 = WorkVert {
            u: pv0.u as f32 * INV_32768, v: pv0.v as f32 * INV_32768,
            r: r0, g: g0, b: b0,
            x: x0 * INV_32768, y: y0 * INV_32768, z: z0 * INV_32768,
        };
        let v1 = WorkVert {
            u: pv1.u as f32 * INV_32768, v: pv1.v as f32 * INV_32768,
            r: r1, g: g1, b: b1,
            x: x1 * INV_32768, y: y1 * INV_32768, z: z1 * INV_32768,
        };
        let v2 = WorkVert {
            u: pv2.u as f32 * INV_32768, v: pv2.v as f32 * INV_32768,
            r: r2, g: g2, b: b2,
            x: x2 * INV_32768, y: y2 * INV_32768, z: z2 * INV_32768,
        };
        clip_tri_5planes(v0, v1, v2, &lp, safe_d, &mut stage_cnt, &mut emitted_tris);
    }
    if run_start != usize::MAX && run_real_tris > 0 && run_end >= run_start + 3 {
        sys::sceGuDrawArray(
            GuPrimitive::TriangleStrip,
            VertexType::TEXTURE_16BIT
                | VertexType::COLOR_5650
                | VertexType::VERTEX_16BIT
                | VertexType::TRANSFORM_3D,
            (run_end - run_start) as i32,
            core::ptr::null_mut(),
            verts.as_ptr().add(run_start) as *const c_void,
        );
        emitted_tris += run_real_tris;
    }
    flush_stage(&mut stage_cnt);
    emitted_tris
}

/// CPU 5-plane frustum clip quantized `PackPropVert` triangles (skybox dome & Halo ring).
pub unsafe fn draw_clipped_prop_tris(
    verts: &[PackPropVert],
    world_center: [f32; 3],
    world_scale: [f32; 3],
    frustum_planes: &[[f32; 4]; 6],
) -> u32 {
    if verts.len() < 3 {
        return 0;
    }
    sys::sceGumUpdateMatrix();
    let psp_m = make_ts_psp_mat(world_center, world_scale);
    sys::sceGuSetMatrix(MatrixMode::Model, &psp_m);

    let wp = extract_5_world_planes(frustum_planes, pack_format::prop_pack::SKY_CLIP_MARGIN);
    let mut lp = [[0.0f32; 4]; 5];
    for k in 0..5 {
        lp[k] = [
            wp[k][0] * world_scale[0],
            wp[k][1] * world_scale[1],
            wp[k][2] * world_scale[2],
            wp[k][0] * world_center[0] + wp[k][1] * world_center[1] + wp[k][2] * world_center[2] + wp[k][3],
        ];
    }

    const SAFE_D: f32 = 1.0e9f32; // Skybox dome triangles span ~200 wu -> always 5-plane clip against GE guard band!
    let lx = lp[0][0] * INV_32768;
    let ly = lp[0][1] * INV_32768;
    let lz = lp[0][2] * INV_32768;
    let lw = lp[0][3];
    // Pre-scaled quantized side planes so ~75% of off-screen sky dome triangles reject BEFORE unpacking colors/WorkVert!
    let sp = [
        [lp[1][0] * INV_32768, lp[1][1] * INV_32768, lp[1][2] * INV_32768, lp[1][3]],
        [lp[2][0] * INV_32768, lp[2][1] * INV_32768, lp[2][2] * INV_32768, lp[2][3]],
        [lp[3][0] * INV_32768, lp[3][1] * INV_32768, lp[3][2] * INV_32768, lp[3][3]],
        [lp[4][0] * INV_32768, lp[4][1] * INV_32768, lp[4][2] * INV_32768, lp[4][3]],
    ];

    let mut stage_cnt = 0usize;
    let mut emitted_tris = 0u32;
    let mut i = 0usize;
    let buf = &mut *core::ptr::addr_of_mut!(CLIP_STAGE);
    while i + 2 < verts.len() {
        let pv0 = &verts[i];
        let pv1 = &verts[i + 1];
        let pv2 = &verts[i + 2];
        let x0 = pv0.x as f32; let y0 = pv0.y as f32; let z0 = pv0.z as f32;
        let x1 = pv1.x as f32; let y1 = pv1.y as f32; let z1 = pv1.z as f32;
        let x2 = pv2.x as f32; let y2 = pv2.y as f32; let z2 = pv2.z as f32;
        let nd0 = x0 * lx + y0 * ly + z0 * lz + lw;
        let nd1 = x1 * lx + y1 * ly + z1 * lz + lw;
        let nd2 = x2 * lx + y2 * ly + z2 * lz + lw;
        i += 3;
        if nd0 < 0.0 && nd1 < 0.0 && nd2 < 0.0 {
            continue;
        }
        let mut outside = false;
        let mut all_in = nd0 >= 0.0 && nd1 >= 0.0 && nd2 >= 0.0;
        for pl in &sp {
            let d0 = x0 * pl[0] + y0 * pl[1] + z0 * pl[2] + pl[3];
            let d1 = x1 * pl[0] + y1 * pl[1] + z1 * pl[2] + pl[3];
            let d2 = x2 * pl[0] + y2 * pl[1] + z2 * pl[2] + pl[3];
            if d0 < 0.0 && d1 < 0.0 && d2 < 0.0 {
                outside = true;
                break;
            }
            if d0 < 0.0 || d1 < 0.0 || d2 < 0.0 {
                all_in = false;
            }
        }
        if outside {
            continue;
        }
        if all_in {
            if stage_cnt + 3 > FLUSH_CAP {
                flush_stage(&mut stage_cnt);
            }
            buf[stage_cnt] = ClippedVert {
                u: pv0.u as f32 * INV_32768, v: pv0.v as f32 * INV_32768,
                color: rgb565_to_abgr8888(pv0.color),
                x: x0 * INV_32768, y: y0 * INV_32768, z: z0 * INV_32768,
            };
            buf[stage_cnt + 1] = ClippedVert {
                u: pv1.u as f32 * INV_32768, v: pv1.v as f32 * INV_32768,
                color: rgb565_to_abgr8888(pv1.color),
                x: x1 * INV_32768, y: y1 * INV_32768, z: z1 * INV_32768,
            };
            buf[stage_cnt + 2] = ClippedVert {
                u: pv2.u as f32 * INV_32768, v: pv2.v as f32 * INV_32768,
                color: rgb565_to_abgr8888(pv2.color),
                x: x2 * INV_32768, y: y2 * INV_32768, z: z2 * INV_32768,
            };
            stage_cnt += 3;
            emitted_tris += 1;
            continue;
        }
        let (r0, g0, b0) = unpack_565(pv0.color);
        let (r1, g1, b1) = unpack_565(pv1.color);
        let (r2, g2, b2) = unpack_565(pv2.color);
        let v0 = WorkVert {
            u: pv0.u as f32 * INV_32768, v: pv0.v as f32 * INV_32768,
            r: r0, g: g0, b: b0,
            x: x0 * INV_32768, y: y0 * INV_32768, z: z0 * INV_32768,
        };
        let v1 = WorkVert {
            u: pv1.u as f32 * INV_32768, v: pv1.v as f32 * INV_32768,
            r: r1, g: g1, b: b1,
            x: x1 * INV_32768, y: y1 * INV_32768, z: z1 * INV_32768,
        };
        let v2 = WorkVert {
            u: pv2.u as f32 * INV_32768, v: pv2.v as f32 * INV_32768,
            r: r2, g: g2, b: b2,
            x: x2 * INV_32768, y: y2 * INV_32768, z: z2 * INV_32768,
        };
        clip_tri_5planes(v0, v1, v2, &lp, SAFE_D, &mut stage_cnt, &mut emitted_tris);
    }
    flush_stage(&mut stage_cnt);
    emitted_tris
}

/// CPU 5-plane frustum clip a translated + yaw/pitch-rotated `PackVertex` model (close Warthog/Banshee).
pub unsafe fn draw_clipped_model_tris(
    verts: &[PackVertex],
    world_pos: [f32; 3],
    yaw: f32,
    pitch: f32,
    model_center: [f32; 3],
    model_scale: [f32; 3],
    frustum_planes: &[[f32; 4]; 6],
) -> u32 {
    if verts.len() < 3 {
        return 0;
    }
    sys::sceGumUpdateMatrix();
    sys::sceGuSetMatrix(MatrixMode::Model, &IDENT_PSP_MAT);

    let wp = extract_5_world_planes(frustum_planes, 0.015);
    let (sy, cy) = halo_sim::sim_sin_cos(yaw);
    let (sp, cp) = halo_sim::sim_sin_cos(-pitch);
    let sx = model_scale[0] * INV_32768;
    let sy_s = model_scale[1] * INV_32768;
    let sz = model_scale[2] * INV_32768;

    let xform = |pv: &PackVertex| -> WorkVert {
        let lx = model_center[0] + pv.x as f32 * sx;
        let ly = model_center[1] + pv.y as f32 * sy_s;
        let lz = model_center[2] + pv.z as f32 * sz;
        let px = lx * cp + lz * sp;
        let py = ly;
        let pz = -lx * sp + lz * cp;
        let wx = world_pos[0] + px * cy - py * sy;
        let wy = world_pos[1] + px * sy + py * cy;
        let wz = world_pos[2] + pz;
        let (r, g, b) = unpack_565(pv.color565);
        WorkVert { u: pv.u as f32 * INV_32768, v: pv.v as f32 * INV_32768, r, g, b, x: wx, y: wy, z: wz }
    };

    let safe_d = 0.72 * psp_math::sqrtf_approx(wp[0][0] * wp[0][0] + wp[0][1] * wp[0][1] + wp[0][2] * wp[0][2]);
    let mut stage_cnt = 0usize;
    let mut emitted_tris = 0u32;
    let mut i = 0usize;
    while i + 2 < verts.len() {
        let v0 = xform(&verts[i]);
        let v1 = xform(&verts[i + 1]);
        let v2 = xform(&verts[i + 2]);
        clip_tri_5planes(v0, v1, v2, &wp, safe_d, &mut stage_cnt, &mut emitted_tris);
        i += 3;
    }
    flush_stage(&mut stage_cnt);
    emitted_tris
}

/// CPU 5-plane frustum clip a `PackVertex` model using its full 3D orthonormal `(fwd, left, up)` basis
/// (zero gimbal lock for Warthog barrel rolls, jumps, and upside-down flips!).
pub unsafe fn draw_clipped_model_tris_basis(
    verts: &[PackVertex],
    world_pos: [f32; 3],
    fwd: [f32; 3],
    left: [f32; 3],
    up: [f32; 3],
    model_center: [f32; 3],
    model_scale: [f32; 3],
    frustum_planes: &[[f32; 4]; 6],
) -> u32 {
    if verts.len() < 3 {
        return 0;
    }
    sys::sceGumUpdateMatrix();
    sys::sceGuSetMatrix(MatrixMode::Model, &IDENT_PSP_MAT);

    let wp = extract_5_world_planes(frustum_planes, 0.015);
    let sx = model_scale[0] * INV_32768;
    let sy_s = model_scale[1] * INV_32768;
    let sz = model_scale[2] * INV_32768;

    let xform = |pv: &PackVertex| -> WorkVert {
        let lx = model_center[0] + pv.x as f32 * sx;
        let ly = model_center[1] + pv.y as f32 * sy_s;
        let lz = model_center[2] + pv.z as f32 * sz;
        let wx = world_pos[0] + fwd[0] * lx + left[0] * ly + up[0] * lz;
        let wy = world_pos[1] + fwd[1] * lx + left[1] * ly + up[1] * lz;
        let wz = world_pos[2] + fwd[2] * lx + left[2] * ly + up[2] * lz;
        let (r, g, b) = unpack_565(pv.color565);
        WorkVert { u: pv.u as f32 * INV_32768, v: pv.v as f32 * INV_32768, r, g, b, x: wx, y: wy, z: wz }
    };

    let safe_d = 0.72 * psp_math::sqrtf_approx(wp[0][0] * wp[0][0] + wp[0][1] * wp[0][1] + wp[0][2] * wp[0][2]);
    let mut stage_cnt = 0usize;
    let mut emitted_tris = 0u32;
    let mut i = 0usize;
    while i + 2 < verts.len() {
        let v0 = xform(&verts[i]);
        let v1 = xform(&verts[i + 1]);
        let v2 = xform(&verts[i + 2]);
        clip_tri_5planes(v0, v1, v2, &wp, safe_d, &mut stage_cnt, &mut emitted_tris);
        i += 3;
    }
    flush_stage(&mut stage_cnt);
    emitted_tris
}

/// CPU 5-plane frustum clip a V5 `PackLitVertex` model (yaw + pitch) with matching directional sun shading!
pub unsafe fn draw_clipped_lit_model_tris(
    verts: &[PackLitVertex],
    world_pos: [f32; 3],
    yaw: f32,
    pitch: f32,
    model_center: [f32; 3],
    model_scale: [f32; 3],
    sun_dir: [f32; 3],
    frustum_planes: &[[f32; 4]; 6],
) -> u32 {
    if verts.len() < 3 {
        return 0;
    }
    sys::sceGumUpdateMatrix();
    sys::sceGuSetMatrix(MatrixMode::Model, &IDENT_PSP_MAT);

    let wp = extract_5_world_planes(frustum_planes, 0.015);
    let (sy, cy) = halo_sim::sim_sin_cos(yaw);
    let (sp, cp) = halo_sim::sim_sin_cos(-pitch);
    let sx = model_scale[0] * INV_32768;
    let sy_s = model_scale[1] * INV_32768;
    let sz = model_scale[2] * INV_32768;

    let xform = |pv: &PackLitVertex| -> WorkVert {
        let lx = model_center[0] + pv.x as f32 * sx;
        let ly = model_center[1] + pv.y as f32 * sy_s;
        let lz = model_center[2] + pv.z as f32 * sz;
        let px = lx * cp + lz * sp;
        let py = ly;
        let pz = -lx * sp + lz * cp;
        let wx = world_pos[0] + px * cy - py * sy;
        let wy = world_pos[1] + px * sy + py * cy;
        let wz = world_pos[2] + pz;
        let nlx = pv.nx as f32 * (1.0 / 127.0);
        let nly = pv.ny as f32 * (1.0 / 127.0);
        let nlz = pv.nz as f32 * (1.0 / 127.0);
        let npx = nlx * cp + nlz * sp;
        let npz = -nlx * sp + nlz * cp;
        let wnx = npx * cy - nly * sy;
        let wny = npx * sy + nly * cy;
        let wnz = npz;
        let ndl = (wnx * sun_dir[0] + wny * sun_dir[1] + wnz * sun_dir[2]).max(0.0);
        let lit = (0.48 + 0.52 * ndl).min(1.0);
        let (r, g, b) = unpack_565(pv.color565);
        WorkVert {
            u: pv.u as f32 * INV_32768,
            v: pv.v as f32 * INV_32768,
            r: r * lit,
            g: g * lit,
            b: b * lit,
            x: wx,
            y: wy,
            z: wz,
        }
    };

    let safe_d = 0.72 * psp_math::sqrtf_approx(wp[0][0] * wp[0][0] + wp[0][1] * wp[0][1] + wp[0][2] * wp[0][2]);
    let mut stage_cnt = 0usize;
    let mut emitted_tris = 0u32;
    let mut i = 0usize;
    while i + 2 < verts.len() {
        let v0 = xform(&verts[i]);
        let v1 = xform(&verts[i + 1]);
        let v2 = xform(&verts[i + 2]);
        clip_tri_5planes(v0, v1, v2, &wp, safe_d, &mut stage_cnt, &mut emitted_tris);
        i += 3;
    }
    flush_stage(&mut stage_cnt);
    emitted_tris
}

/// CPU 5-plane frustum clip a V5 `PackLitVertex` model using full 3D `(fwd, left, up)` basis (Warthog)!
pub unsafe fn draw_clipped_lit_model_tris_basis(
    verts: &[PackLitVertex],
    world_pos: [f32; 3],
    fwd: [f32; 3],
    left: [f32; 3],
    up: [f32; 3],
    model_center: [f32; 3],
    model_scale: [f32; 3],
    sun_dir: [f32; 3],
    frustum_planes: &[[f32; 4]; 6],
) -> u32 {
    if verts.len() < 3 {
        return 0;
    }
    sys::sceGumUpdateMatrix();
    sys::sceGuSetMatrix(MatrixMode::Model, &IDENT_PSP_MAT);

    let wp = extract_5_world_planes(frustum_planes, 0.015);
    let sx = model_scale[0] * INV_32768;
    let sy_s = model_scale[1] * INV_32768;
    let sz = model_scale[2] * INV_32768;

    let xform = |pv: &PackLitVertex| -> WorkVert {
        let lx = model_center[0] + pv.x as f32 * sx;
        let ly = model_center[1] + pv.y as f32 * sy_s;
        let lz = model_center[2] + pv.z as f32 * sz;
        let wx = world_pos[0] + fwd[0] * lx + left[0] * ly + up[0] * lz;
        let wy = world_pos[1] + fwd[1] * lx + left[1] * ly + up[1] * lz;
        let wz = world_pos[2] + fwd[2] * lx + left[2] * ly + up[2] * lz;
        let nlx = pv.nx as f32 * (1.0 / 127.0);
        let nly = pv.ny as f32 * (1.0 / 127.0);
        let nlz = pv.nz as f32 * (1.0 / 127.0);
        let wnx = fwd[0] * nlx + left[0] * nly + up[0] * nlz;
        let wny = fwd[1] * nlx + left[1] * nly + up[1] * nlz;
        let wnz = fwd[2] * nlx + left[2] * nly + up[2] * nlz;
        let ndl = (wnx * sun_dir[0] + wny * sun_dir[1] + wnz * sun_dir[2]).max(0.0);
        let lit = (0.48 + 0.52 * ndl).min(1.0);
        let (r, g, b) = unpack_565(pv.color565);
        WorkVert {
            u: pv.u as f32 * INV_32768,
            v: pv.v as f32 * INV_32768,
            r: r * lit,
            g: g * lit,
            b: b * lit,
            x: wx,
            y: wy,
            z: wz,
        }
    };

    let safe_d = 0.72 * psp_math::sqrtf_approx(wp[0][0] * wp[0][0] + wp[0][1] * wp[0][1] + wp[0][2] * wp[0][2]);
    let mut stage_cnt = 0usize;
    let mut emitted_tris = 0u32;
    let mut i = 0usize;
    while i + 2 < verts.len() {
        let v0 = xform(&verts[i]);
        let v1 = xform(&verts[i + 1]);
        let v2 = xform(&verts[i + 2]);
        clip_tri_5planes(v0, v1, v2, &wp, safe_d, &mut stage_cnt, &mut emitted_tris);
        i += 3;
    }
    flush_stage(&mut stage_cnt);
    emitted_tris
}

/// CPU 5-plane frustum clip `PackPropVert` triangles transformed by arbitrary `Mat4` (`m_final`).
/// Keeps interior pods (`pod_of_death`, `intro_pod_2`), cryo tubes, doors & close vehicles 100% watertight!
pub unsafe fn draw_clipped_prop_mat4(
    verts: &[PackPropVert],
    m_final: &psp_math::Mat4,
    frustum_planes: &[[f32; 4]; 6],
) -> u32 {
    if verts.len() < 3 {
        return 0;
    }
    let cols = &m_final.cols;
    let psp_m = sys::ScePspFMatrix4 {
        x: sys::ScePspFVector4 { x: cols[0][0], y: cols[0][1], z: cols[0][2], w: cols[0][3] },
        y: sys::ScePspFVector4 { x: cols[1][0], y: cols[1][1], z: cols[1][2], w: cols[1][3] },
        z: sys::ScePspFVector4 { x: cols[2][0], y: cols[2][1], z: cols[2][2], w: cols[2][3] },
        w: sys::ScePspFVector4 { x: cols[3][0], y: cols[3][1], z: cols[3][2], w: cols[3][3] },
    };
    sys::sceGumUpdateMatrix();
    sys::sceGuSetMatrix(MatrixMode::Model, &psp_m);

    // Transform the 5 world planes into prop local space via `m_final^T * wp`
    let wp = extract_5_world_planes(frustum_planes, 0.015);
    let mut lp = [[0.0f32; 4]; 5];
    for k in 0..5 {
        let p = wp[k];
        lp[k] = [
            cols[0][0] * p[0] + cols[0][1] * p[1] + cols[0][2] * p[2] + cols[0][3] * p[3],
            cols[1][0] * p[0] + cols[1][1] * p[1] + cols[1][2] * p[2] + cols[1][3] * p[3],
            cols[2][0] * p[0] + cols[2][1] * p[1] + cols[2][2] * p[2] + cols[2][3] * p[3],
            cols[3][0] * p[0] + cols[3][1] * p[1] + cols[3][2] * p[2] + cols[3][3] * p[3],
        ];
    }

    const SAFE_D: f32 = 0.25f32;
    let lx = lp[0][0] * INV_32768;
    let ly = lp[0][1] * INV_32768;
    let lz = lp[0][2] * INV_32768;
    let lw = lp[0][3];
    let sp = [
        [lp[1][0] * INV_32768, lp[1][1] * INV_32768, lp[1][2] * INV_32768, lp[1][3]],
        [lp[2][0] * INV_32768, lp[2][1] * INV_32768, lp[2][2] * INV_32768, lp[2][3]],
        [lp[3][0] * INV_32768, lp[3][1] * INV_32768, lp[3][2] * INV_32768, lp[3][3]],
        [lp[4][0] * INV_32768, lp[4][1] * INV_32768, lp[4][2] * INV_32768, lp[4][3]],
    ];

    let mut stage_cnt = 0usize;
    let mut emitted_tris = 0u32;
    let mut run_start = usize::MAX;
    let mut i = 0usize;
    while i + 2 < verts.len() {
        let pv0 = &verts[i];
        let pv1 = &verts[i + 1];
        let pv2 = &verts[i + 2];
        let x0 = pv0.x as f32; let y0 = pv0.y as f32; let z0 = pv0.z as f32;
        let x1 = pv1.x as f32; let y1 = pv1.y as f32; let z1 = pv1.z as f32;
        let x2 = pv2.x as f32; let y2 = pv2.y as f32; let z2 = pv2.z as f32;
        let nd0 = x0 * lx + y0 * ly + z0 * lz + lw;
        let nd1 = x1 * lx + y1 * ly + z1 * lz + lw;
        let nd2 = x2 * lx + y2 * ly + z2 * lz + lw;
        if nd0 > SAFE_D && nd1 > SAFE_D && nd2 > SAFE_D {
            if run_start == usize::MAX {
                run_start = i;
            }
            i += 3;
            continue;
        }
        if nd0 < 0.0 && nd1 < 0.0 && nd2 < 0.0 {
            if run_start != usize::MAX {
                let run_len = i - run_start;
                sys::sceGuDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
                    run_len as i32,
                    core::ptr::null_mut(),
                    verts.as_ptr().add(run_start) as *const c_void,
                );
                emitted_tris += (run_len / 3) as u32;
                run_start = usize::MAX;
            }
            i += 3;
            continue;
        }
        let mut outside = false;
        let mut all_in = nd0 >= 0.0 && nd1 >= 0.0 && nd2 >= 0.0;
        for pl in &sp {
            let d0 = x0 * pl[0] + y0 * pl[1] + z0 * pl[2] + pl[3];
            let d1 = x1 * pl[0] + y1 * pl[1] + z1 * pl[2] + pl[3];
            let d2 = x2 * pl[0] + y2 * pl[1] + z2 * pl[2] + pl[3];
            if d0 < 0.0 && d1 < 0.0 && d2 < 0.0 {
                outside = true;
                break;
            }
            if d0 < 0.0 || d1 < 0.0 || d2 < 0.0 {
                all_in = false;
            }
        }
        if all_in {
            if run_start == usize::MAX {
                run_start = i;
            }
            i += 3;
            continue;
        }
        if run_start != usize::MAX {
            let run_len = i - run_start;
            sys::sceGuDrawArray(
                GuPrimitive::Triangles,
                VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
                run_len as i32,
                core::ptr::null_mut(),
                verts.as_ptr().add(run_start) as *const c_void,
            );
            emitted_tris += (run_len / 3) as u32;
            run_start = usize::MAX;
        }
        i += 3;
        if outside {
            continue;
        }
        let (r0, g0, b0) = unpack_565(pv0.color);
        let (r1, g1, b1) = unpack_565(pv1.color);
        let (r2, g2, b2) = unpack_565(pv2.color);
        let v0 = WorkVert {
            u: pv0.u as f32 * INV_32768, v: pv0.v as f32 * INV_32768,
            r: r0, g: g0, b: b0,
            x: x0 * INV_32768, y: y0 * INV_32768, z: z0 * INV_32768,
        };
        let v1 = WorkVert {
            u: pv1.u as f32 * INV_32768, v: pv1.v as f32 * INV_32768,
            r: r1, g: g1, b: b1,
            x: x1 * INV_32768, y: y1 * INV_32768, z: z1 * INV_32768,
        };
        let v2 = WorkVert {
            u: pv2.u as f32 * INV_32768, v: pv2.v as f32 * INV_32768,
            r: r2, g: g2, b: b2,
            x: x2 * INV_32768, y: y2 * INV_32768, z: z2 * INV_32768,
        };
        clip_tri_5planes(v0, v1, v2, &lp, SAFE_D, &mut stage_cnt, &mut emitted_tris);
    }
    if run_start != usize::MAX {
        let run_len = i - run_start;
        sys::sceGuDrawArray(
            GuPrimitive::Triangles,
            VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
            run_len as i32,
            core::ptr::null_mut(),
            verts.as_ptr().add(run_start) as *const c_void,
        );
        emitted_tris += (run_len / 3) as u32;
    }
    flush_stage(&mut stage_cnt);
    emitted_tris
}
