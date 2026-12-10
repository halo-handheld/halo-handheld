//! CPU Sutherland-Hodgman near-plane triangle clipper for PSP GE.
//!
//! The PSP Graphics Engine rejects entire triangles whenever any vertex falls behind
//! the camera near plane (`z_eye < near_plane`), causing flashing holes in close floors,
//! walls, and sky domes. We avoid clipping overhead on ~95% of world geometry by testing
//! each chunk/tile AABB against `near_plane + margin`, and only CPU-clipping the few
//! chunks that actually cross the near plane (plus the ~200-tri sky model).

use core::ffi::c_void;
use core::mem::size_of;
use core::ptr;
use pack_format::prop_pack::PackPropVert;
use pack_format::PackVertex;
use psp::sys::{self, GuPrimitive, MatrixMode, VertexType};

const INV_32768: f32 = 1.0 / 32768.0;

/// PSP GE `GU_TEXTURE_32BITF | GU_COLOR_8888 | GU_VERTEX_32BITF | GU_TRANSFORM_3D` (24 bytes).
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
    let r = (((c & 0x1F) as u32) * 255 / 31) as f32;
    let g = ((((c >> 5) & 0x3F) as u32) * 255 / 63) as f32;
    let b = ((((c >> 11) & 0x1F) as u32) * 255 / 31) as f32;
    (r, g, b)
}

/// Returns `true` if any corner of `(aabb_min, aabb_max)` has eye-space depth `< near_margin`.
/// When `false`, 100% of the chunk's vertices are strictly in front of the near plane and can
/// be drawn directly with zero CPU clipping via hardware `VERTEX_16BIT` DMA.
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

const FLUSH_CAP: usize = 258; // 86 triangles per sceGuGetMemory chunk (~6.2 KB)
static mut CLIP_STAGE: [ClippedVert; FLUSH_CAP] = [ClippedVert::ZERO; FLUSH_CAP];

#[inline]
unsafe fn flush_stage(cnt: &mut usize) {
    let n = *cnt;
    if n < 3 {
        *cnt = 0;
        return;
    }
    let bytes = (n * size_of::<ClippedVert>()) as i32;
    let dst = sys::sceGuGetMemory(bytes) as *mut ClippedVert;
    if !dst.is_null() {
        ptr::copy_nonoverlapping(core::ptr::addr_of!(CLIP_STAGE) as *const ClippedVert, dst, n);
        sys::sceGumDrawArray(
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

#[inline(always)]
unsafe fn clip_and_emit_tri(
    v0: WorkVert,
    v1: WorkVert,
    v2: WorkVert,
    cam_pos: [f32; 3],
    cam_fwd: [f32; 3],
    clip_z: f32,
    stage_cnt: &mut usize,
    emitted_tris: &mut u32,
) {
    let d0 = (v0.x - cam_pos[0]) * cam_fwd[0]
        + (v0.y - cam_pos[1]) * cam_fwd[1]
        + (v0.z - cam_pos[2]) * cam_fwd[2]
        - clip_z;
    let d1 = (v1.x - cam_pos[0]) * cam_fwd[0]
        + (v1.y - cam_pos[1]) * cam_fwd[1]
        + (v1.z - cam_pos[2]) * cam_fwd[2]
        - clip_z;
    let d2 = (v2.x - cam_pos[0]) * cam_fwd[0]
        + (v2.y - cam_pos[1]) * cam_fwd[1]
        + (v2.z - cam_pos[2]) * cam_fwd[2]
        - clip_z;

    if d0 < 0.0 && d1 < 0.0 && d2 < 0.0 {
        return;
    }

    let buf = &mut *core::ptr::addr_of_mut!(CLIP_STAGE);
    if d0 >= 0.0 && d1 >= 0.0 && d2 >= 0.0 {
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

    // Sutherland-Hodgman 1-plane clip (preserves exact original winding order for all cases)
    let vin = [v0, v1, v2];
    let din = [d0, d1, d2];
    let mut out = [v0; 4];
    let mut out_n = 0usize;

    for e in 0..3 {
        let a = vin[e];
        let b = vin[(e + 1) % 3];
        let da = din[e];
        let db = din[(e + 1) % 3];
        let a_in = da >= 0.0;
        let b_in = db >= 0.0;
        if a_in {
            out[out_n] = a;
            out_n += 1;
        }
        if a_in != b_in {
            let denom = da - db;
            let t = if denom.abs() > 1e-7 { (da / denom).clamp(0.0, 1.0) } else { 0.5 };
            out[out_n] = WorkVert::lerp(a, b, t);
            out_n += 1;
        }
    }

    if out_n == 3 {
        if *stage_cnt + 3 > FLUSH_CAP {
            flush_stage(stage_cnt);
        }
        let i = *stage_cnt;
        buf[i] = out[0].to_clipped();
        buf[i + 1] = out[1].to_clipped();
        buf[i + 2] = out[2].to_clipped();
        *stage_cnt = i + 3;
        *emitted_tris += 1;
    } else if out_n == 4 {
        if *stage_cnt + 6 > FLUSH_CAP {
            flush_stage(stage_cnt);
        }
        let c0 = out[0].to_clipped();
        let c1 = out[1].to_clipped();
        let c2 = out[2].to_clipped();
        let c3 = out[3].to_clipped();
        let i = *stage_cnt;
        buf[i] = c0;
        buf[i + 1] = c1;
        buf[i + 2] = c2;
        buf[i + 3] = c0;
        buf[i + 4] = c2;
        buf[i + 5] = c3;
        *stage_cnt = i + 6;
        *emitted_tris += 2;
    }
}

#[inline(always)]
unsafe fn clip_and_emit_tri_d(
    v0: WorkVert,
    v1: WorkVert,
    v2: WorkVert,
    d0: f32,
    d1: f32,
    d2: f32,
    stage_cnt: &mut usize,
    emitted_tris: &mut u32,
) {
    if d0 < 0.0 && d1 < 0.0 && d2 < 0.0 {
        return;
    }
    let buf = &mut *core::ptr::addr_of_mut!(CLIP_STAGE);
    if d0 >= 0.0 && d1 >= 0.0 && d2 >= 0.0 {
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
    let vin = [v0, v1, v2];
    let din = [d0, d1, d2];
    let mut out = [v0; 4];
    let mut out_n = 0usize;
    for e in 0..3 {
        let a = vin[e];
        let b = vin[(e + 1) % 3];
        let da = din[e];
        let db = din[(e + 1) % 3];
        let a_in = da >= 0.0;
        let b_in = db >= 0.0;
        if a_in {
            out[out_n] = a;
            out_n += 1;
        }
        if a_in != b_in {
            let denom = da - db;
            let t = if denom.abs() > 1e-7 { (da / denom).clamp(0.0, 1.0) } else { 0.5 };
            out[out_n] = WorkVert::lerp(a, b, t);
            out_n += 1;
        }
    }
    if out_n == 3 {
        if *stage_cnt + 3 > FLUSH_CAP {
            flush_stage(stage_cnt);
        }
        let i = *stage_cnt;
        buf[i] = out[0].to_clipped();
        buf[i + 1] = out[1].to_clipped();
        buf[i + 2] = out[2].to_clipped();
        *stage_cnt = i + 3;
        *emitted_tris += 1;
    } else if out_n == 4 {
        if *stage_cnt + 6 > FLUSH_CAP {
            flush_stage(stage_cnt);
        }
        let c0 = out[0].to_clipped();
        let c1 = out[1].to_clipped();
        let c2 = out[2].to_clipped();
        let c3 = out[3].to_clipped();
        let i = *stage_cnt;
        buf[i] = c0;
        buf[i + 1] = c1;
        buf[i + 2] = c2;
        buf[i + 3] = c0;
        buf[i + 4] = c2;
        buf[i + 5] = c3;
        *stage_cnt = i + 6;
        *emitted_tris += 2;
    }
}

/// CPU-clip quantized BSP/tile `PackVertex` triangles against `clip_z` while keeping the EXACT SAME
/// `Model = Translate(center) * Scale(scale)` matrix and normalized `[-1, 1]` local coordinates as
/// unclipped `VERTEX_16BIT` chunks — guarantees bit-identical shared edges with ZERO seam pinholes!
pub unsafe fn draw_clipped_pack_tris(
    verts: &[PackVertex],
    center: [f32; 3],
    scale: [f32; 3],
    cam_pos: [f32; 3],
    cam_fwd: [f32; 3],
    clip_z: f32,
) -> u32 {
    if verts.len() < 3 {
        return 0;
    }
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();
    let trans = sys::ScePspFVector3 { x: center[0], y: center[1], z: center[2] };
    let scl = sys::ScePspFVector3 { x: scale[0], y: scale[1], z: scale[2] };
    sys::sceGumTranslate(&trans);
    sys::sceGumScale(&scl);

    // Precompute linear plane equation directly in normalized local coords:
    // dot(center + loc * scale - cam_pos, cam_fwd) - clip_z = dot(loc, plane_n) + plane_d
    let pnx = scale[0] * cam_fwd[0];
    let pny = scale[1] * cam_fwd[1];
    let pnz = scale[2] * cam_fwd[2];
    let pd = (center[0] - cam_pos[0]) * cam_fwd[0]
        + (center[1] - cam_pos[1]) * cam_fwd[1]
        + (center[2] - cam_pos[2]) * cam_fwd[2]
        - clip_z;

    let mut stage_cnt = 0usize;
    let mut emitted_tris = 0u32;
    let mut i = 0usize;
    while i + 2 < verts.len() {
        let pv0 = &verts[i];
        let pv1 = &verts[i + 1];
        let pv2 = &verts[i + 2];
        let x0 = pv0.x as f32 * INV_32768;
        let y0 = pv0.y as f32 * INV_32768;
        let z0 = pv0.z as f32 * INV_32768;
        let x1 = pv1.x as f32 * INV_32768;
        let y1 = pv1.y as f32 * INV_32768;
        let z1 = pv1.z as f32 * INV_32768;
        let x2 = pv2.x as f32 * INV_32768;
        let y2 = pv2.y as f32 * INV_32768;
        let z2 = pv2.z as f32 * INV_32768;
        let d0 = x0 * pnx + y0 * pny + z0 * pnz + pd;
        let d1 = x1 * pnx + y1 * pny + z1 * pnz + pd;
        let d2 = x2 * pnx + y2 * pny + z2 * pnz + pd;
        if d0 < 0.0 && d1 < 0.0 && d2 < 0.0 {
            i += 3;
            continue;
        }
        let (r0, g0, b0) = unpack_565(pv0.color565);
        let (r1, g1, b1) = unpack_565(pv1.color565);
        let (r2, g2, b2) = unpack_565(pv2.color565);
        let v0 = WorkVert { u: pv0.u as f32 * INV_32768, v: pv0.v as f32 * INV_32768, r: r0, g: g0, b: b0, x: x0, y: y0, z: z0 };
        let v1 = WorkVert { u: pv1.u as f32 * INV_32768, v: pv1.v as f32 * INV_32768, r: r1, g: g1, b: b1, x: x1, y: y1, z: z1 };
        let v2 = WorkVert { u: pv2.u as f32 * INV_32768, v: pv2.v as f32 * INV_32768, r: r2, g: g2, b: b2, x: x2, y: y2, z: z2 };
        clip_and_emit_tri_d(v0, v1, v2, d0, d1, d2, &mut stage_cnt, &mut emitted_tris);
        i += 3;
    }
    flush_stage(&mut stage_cnt);
    emitted_tris
}

/// CPU-clip quantized `PackPropVert` triangles (e.g. skybox dome & Halo ring) against `clip_z`.
/// Sets the GUM Model matrix to Identity.
pub unsafe fn draw_clipped_prop_tris(
    verts: &[PackPropVert],
    world_center: [f32; 3],
    world_scale: [f32; 3],
    cam_pos: [f32; 3],
    cam_fwd: [f32; 3],
    clip_z: f32,
) -> u32 {
    if verts.len() < 3 {
        return 0;
    }
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();

    let sx = world_scale[0] * INV_32768;
    let sy = world_scale[1] * INV_32768;
    let sz = world_scale[2] * INV_32768;
    let mut stage_cnt = 0usize;
    let mut emitted_tris = 0u32;

    let mut i = 0usize;
    while i + 2 < verts.len() {
        let pv0 = &verts[i];
        let pv1 = &verts[i + 1];
        let pv2 = &verts[i + 2];
        let (r0, g0, b0) = unpack_565(pv0.color);
        let (r1, g1, b1) = unpack_565(pv1.color);
        let (r2, g2, b2) = unpack_565(pv2.color);
        let v0 = WorkVert {
            u: pv0.u as f32 * INV_32768,
            v: pv0.v as f32 * INV_32768,
            r: r0, g: g0, b: b0,
            x: world_center[0] + pv0.x as f32 * sx,
            y: world_center[1] + pv0.y as f32 * sy,
            z: world_center[2] + pv0.z as f32 * sz,
        };
        let v1 = WorkVert {
            u: pv1.u as f32 * INV_32768,
            v: pv1.v as f32 * INV_32768,
            r: r1, g: g1, b: b1,
            x: world_center[0] + pv1.x as f32 * sx,
            y: world_center[1] + pv1.y as f32 * sy,
            z: world_center[2] + pv1.z as f32 * sz,
        };
        let v2 = WorkVert {
            u: pv2.u as f32 * INV_32768,
            v: pv2.v as f32 * INV_32768,
            r: r2, g: g2, b: b2,
            x: world_center[0] + pv2.x as f32 * sx,
            y: world_center[1] + pv2.y as f32 * sy,
            z: world_center[2] + pv2.z as f32 * sz,
        };
        clip_and_emit_tri(v0, v1, v2, cam_pos, cam_fwd, clip_z, &mut stage_cnt, &mut emitted_tris);
        i += 3;
    }
    flush_stage(&mut stage_cnt);
    emitted_tris
}

/// CPU-clip a translated + yaw/pitch-rotated `PackVertex` model (e.g. close Warthog/Banshee)
/// against `clip_z` so standing next to a vehicle never drops its hood/turret triangles.
pub unsafe fn draw_clipped_model_tris(
    verts: &[PackVertex],
    world_pos: [f32; 3],
    yaw: f32,
    pitch: f32,
    model_center: [f32; 3],
    model_scale: [f32; 3],
    cam_pos: [f32; 3],
    cam_fwd: [f32; 3],
    clip_z: f32,
) -> u32 {
    if verts.len() < 3 {
        return 0;
    }
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();

    let (sy, cy) = halo_sim::sim_sin_cos(yaw);
    let (sp, cp) = halo_sim::sim_sin_cos(-pitch);
    let sx = model_scale[0] * INV_32768;
    let sy_s = model_scale[1] * INV_32768;
    let sz = model_scale[2] * INV_32768;

    let xform = |pv: &PackVertex| -> WorkVert {
        let lx = model_center[0] + pv.x as f32 * sx;
        let ly = model_center[1] + pv.y as f32 * sy_s;
        let lz = model_center[2] + pv.z as f32 * sz;
        // RotateY(-pitch) then RotateZ(yaw) then Translate(world_pos) — exact match to GUM stack!
        let px = lx * cp + lz * sp;
        let py = ly;
        let pz = -lx * sp + lz * cp;
        let wx = world_pos[0] + px * cy - py * sy;
        let wy = world_pos[1] + px * sy + py * cy;
        let wz = world_pos[2] + pz;
        let (r, g, b) = unpack_565(pv.color565);
        WorkVert {
            u: pv.u as f32 * INV_32768,
            v: pv.v as f32 * INV_32768,
            r, g, b,
            x: wx, y: wy, z: wz,
        }
    };

    let mut stage_cnt = 0usize;
    let mut emitted_tris = 0u32;
    let mut i = 0usize;
    while i + 2 < verts.len() {
        let v0 = xform(&verts[i]);
        let v1 = xform(&verts[i + 1]);
        let v2 = xform(&verts[i + 2]);
        clip_and_emit_tri(v0, v1, v2, cam_pos, cam_fwd, clip_z, &mut stage_cnt, &mut emitted_tris);
        i += 3;
    }
    flush_stage(&mut stage_cnt);
    emitted_tris
}
