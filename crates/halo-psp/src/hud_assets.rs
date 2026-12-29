//! Single-atlas Bungie HUD loader & batched GE 2D sprite renderer (`packs/ui/hud.hpak`, Phase 10B).
//!
//! Loads the `512x256` `Psm4444` Bungie HUD atlas (`256.5 KB`) once at boot into `mission_arena`
//! so the entire authentic Halo: Combat Evolved visor HUD renders in ONE single texture bind!

use core::ffi::c_void;
use core::ptr;
use halo_prof::Arena;
use pack_format::hud_pack::{
    hud_atlas_pixels, hud_rect_by_id, parse_hud_header, HudPackHeader, HudRect, HudSpriteId,
};
use psp::sys::{
    self, BlendFactor, BlendOp, GuPrimitive, GuState, GuTexWrapMode, IoOpenFlags, IoWhence,
    MipmapLevel, TextureColorComponent, TextureEffect, TextureFilter, TexturePixelFormat,
    VertexType,
};

static mut HUD_PACK_PTR: *const u8 = ptr::null();
static mut HUD_PACK_LEN: usize = 0;

#[repr(C)]
#[derive(Clone, Copy)]
struct HudSpriteVert {
    u: i16,
    v: i16,
    color: u32,
    x: i16,
    y: i16,
    z: i16,
    _pad: i16,
}

pub fn init_hud_assets(arena: &mut Arena) -> bool {
    unsafe {
        if !HUD_PACK_PTR.is_null() {
            return true;
        }
        let fd = crate::paths::open_app_file("packs/ui/hud.hpak", IoOpenFlags::RD_ONLY, 0o777);
        if fd.0 < 0 {
            return false;
        }
        let fsize = sys::sceIoLseek(fd, 0, IoWhence::End);
        sys::sceIoLseek(fd, 0, IoWhence::Set);
        if fsize <= 0 || (fsize as usize) > 512 * 1024 {
            sys::sceIoClose(fd);
            return false;
        }
        let sz = fsize as usize;
        let Ok(raw_ptr) = arena.alloc_aligned(sz, 16) else {
            sys::sceIoClose(fd);
            return false;
        };
        let mut off = 0usize;
        while off < sz {
            let chunk = (sz - off).min(65536);
            let n = sys::sceIoRead(fd, raw_ptr.add(off) as *mut c_void, chunk as u32);
            if n <= 0 {
                break;
            }
            off += n as usize;
        }
        sys::sceIoClose(fd);
        if off != sz {
            return false;
        }
        let slice = core::slice::from_raw_parts(raw_ptr as *const u8, sz);
        if parse_hud_header(slice).is_none() {
            return false;
        }
        sys::sceKernelDcacheWritebackAll();
        HUD_PACK_PTR = raw_ptr as *const u8;
        HUD_PACK_LEN = sz;
        true
    }
}

#[allow(dead_code)]
pub fn is_loaded() -> bool {
    unsafe { !HUD_PACK_PTR.is_null() && HUD_PACK_LEN > 0 }
}

fn hud_slice() -> Option<(&'static [u8], &'static HudPackHeader)> {
    unsafe {
        if HUD_PACK_PTR.is_null() || HUD_PACK_LEN == 0 {
            return None;
        }
        let s = core::slice::from_raw_parts(HUD_PACK_PTR, HUD_PACK_LEN);
        let h = parse_hud_header(s)?;
        Some((s, h))
    }
}

pub fn sprite_rect(id: HudSpriteId) -> Option<HudRect> {
    let (bytes, hdr) = hud_slice()?;
    hud_rect_by_id(bytes, hdr, id).copied()
}

/// Bind the single `512x256` `Psm4444` Bungie HUD atlas ONCE for the entire HUD frame!
pub unsafe fn begin_hud_atlas() -> bool {
    let Some((bytes, hdr)) = hud_slice() else {
        return false;
    };
    let Some(pixels) = hud_atlas_pixels(bytes, hdr) else {
        return false;
    };
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Fog);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(
        BlendOp::Add,
        BlendFactor::SrcAlpha,
        BlendFactor::OneMinusSrcAlpha,
        0,
        0,
    );
    sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 0);
    sys::sceGuTexImage(
        MipmapLevel::None,
        hdr.atlas_width as i32,
        hdr.atlas_height as i32,
        hdr.atlas_width as i32,
        pixels.as_ptr() as *const c_void,
    );
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
    true
}

pub unsafe fn end_hud_atlas() {
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);
}

/// Bind the already-loaded `512x256` `Psm4444` Bungie HUD atlas for 3D world-space rendering
/// (used by authentic 3D King of the Hill Forerunner marker polygons with depth test kept active!).
pub unsafe fn bind_hud_atlas_3d() -> Option<(u16, u16)> {
    let (bytes, hdr) = hud_slice()?;
    let pixels = hud_atlas_pixels(bytes, hdr)?;
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 0);
    sys::sceGuTexImage(
        MipmapLevel::None,
        hdr.atlas_width as i32,
        hdr.atlas_height as i32,
        hdr.atlas_width as i32,
        pixels.as_ptr() as *const c_void,
    );
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
    Some((hdr.atlas_width, hdr.atlas_height))
}

/// Draw a full Bungie HUD sprite from the currently bound HUD atlas.
pub unsafe fn draw_sprite(
    id: HudSpriteId,
    x0: i16,
    y0: i16,
    x1: i16,
    y1: i16,
    color_abgr: u32,
) {
    let Some(rc) = sprite_rect(id) else {
        return;
    };
    draw_uv_quad(
        rc.u as i16,
        rc.v as i16,
        (rc.u + rc.w) as i16,
        (rc.v + rc.h) as i16,
        x0,
        y0,
        x1,
        y1,
        color_abgr,
    );
}

/// Draw a clipped sub-rectangle (`[u0..u1, v0..v1]` in `0.0..=1.0`) of a Bungie HUD sprite
/// — powers smooth right-to-left curved shield fill, 8-tick health fill, and bullet rows!
pub unsafe fn draw_sprite_subuv(
    id: HudSpriteId,
    uf0: f32,
    vf0: f32,
    uf1: f32,
    vf1: f32,
    x0: i16,
    y0: i16,
    x1: i16,
    y1: i16,
    color_abgr: u32,
) {
    if uf1 <= uf0 || vf1 <= vf0 || x1 <= x0 || y1 <= y0 {
        return;
    }
    let Some(rc) = sprite_rect(id) else {
        return;
    };
    let su0 = rc.u as i16 + ((rc.w as f32) * uf0) as i16;
    let sv0 = rc.v as i16 + ((rc.h as f32) * vf0) as i16;
    let su1 = rc.u as i16 + ((rc.w as f32) * uf1 + 0.5) as i16;
    let sv1 = rc.v as i16 + ((rc.h as f32) * vf1 + 0.5) as i16;
    draw_uv_quad(su0, sv0, su1, sv1, x0, y0, x1, y1, color_abgr);
}

/// Draw a 90-degree rotated quad (`rot_q = 0: top, 1: right, 2: bottom, 3: left`) for directional hit arcs!
pub unsafe fn draw_sprite_oriented(
    id: HudSpriteId,
    cx: i16,
    cy: i16,
    half_len: i16,
    half_thick: i16,
    rot_q: u8,
    color_abgr: u32,
) {
    let Some(rc) = sprite_rect(id) else {
        return;
    };
    let u0 = rc.u as i16;
    let v0 = rc.v as i16;
    let u1 = (rc.u + rc.w) as i16;
    let v1 = (rc.v + rc.h) as i16;

    // Emit 2 triangles (6 vertices) in TRANSFORM_2D so arbitrary 90-degree rotations work cleanly
    let verts = sys::sceGuGetMemory((6 * core::mem::size_of::<HudSpriteVert>()) as i32)
        as *mut HudSpriteVert;
    if verts.is_null() {
        return;
    }
    let (p0, p1, p2, p3) = match rot_q & 3 {
        // 0 = bottom arc (original DamageArc points downward!)
        0 => (
            (cx - half_len, cy - half_thick),
            (cx + half_len, cy - half_thick),
            (cx + half_len, cy + half_thick),
            (cx - half_len, cy + half_thick),
        ),
        // 1 = right arc (rotated -90 deg)
        1 => (
            (cx - half_thick, cy + half_len),
            (cx - half_thick, cy - half_len),
            (cx + half_thick, cy - half_len),
            (cx + half_thick, cy + half_len),
        ),
        // 2 = top arc (rotated 180 deg)
        2 => (
            (cx + half_len, cy + half_thick),
            (cx - half_len, cy + half_thick),
            (cx - half_len, cy - half_thick),
            (cx + half_len, cy - half_thick),
        ),
        // 3 = left arc (rotated +90 deg)
        _ => (
            (cx + half_thick, cy - half_len),
            (cx + half_thick, cy + half_len),
            (cx - half_thick, cy + half_len),
            (cx - half_thick, cy - half_len),
        ),
    };
    let v_tl = HudSpriteVert { u: u0, v: v0, color: color_abgr, x: p0.0, y: p0.1, z: 0, _pad: 0 };
    let v_tr = HudSpriteVert { u: u1, v: v0, color: color_abgr, x: p1.0, y: p1.1, z: 0, _pad: 0 };
    let v_br = HudSpriteVert { u: u1, v: v1, color: color_abgr, x: p2.0, y: p2.1, z: 0, _pad: 0 };
    let v_bl = HudSpriteVert { u: u0, v: v1, color: color_abgr, x: p3.0, y: p3.1, z: 0, _pad: 0 };
    verts.add(0).write(v_tl);
    verts.add(1).write(v_tr);
    verts.add(2).write(v_br);
    verts.add(3).write(v_tl);
    verts.add(4).write(v_br);
    verts.add(5).write(v_bl);
    sys::sceGuDrawArray(
        GuPrimitive::Triangles,
        VertexType::TEXTURE_16BIT
            | VertexType::COLOR_8888
            | VertexType::VERTEX_16BIT
            | VertexType::TRANSFORM_2D,
        6,
        ptr::null(),
        verts as *const c_void,
    );
}

/// Draw a HUD atlas sprite centered at `(cx, cy)` oriented along unit outward normal `(ux, uy)`
/// (`(0, 1)` = bottom, `(1, 0)` = right, `(0, -1)` = top, `(-1, 0)` = left) in one 2-tri 2D GE call.
pub unsafe fn draw_sprite_rotated(
    id: HudSpriteId,
    cx: f32,
    cy: f32,
    half_len: f32,
    half_thick: f32,
    ux: f32,
    uy: f32,
    color_abgr: u32,
) {
    let Some(rc) = sprite_rect(id) else {
        return;
    };
    let u0 = rc.u as i16;
    let v0 = rc.v as i16;
    let u1 = (rc.u + rc.w) as i16;
    let v1 = (rc.v + rc.h) as i16;

    let verts = sys::sceGuGetMemory((6 * core::mem::size_of::<HudSpriteVert>()) as i32)
        as *mut HudSpriteVert;
    if verts.is_null() {
        return;
    }
    let tx = uy * half_len;
    let ty = -ux * half_len;
    let nx = ux * half_thick;
    let ny = uy * half_thick;
    let p0 = ((cx - tx - nx + 0.5) as i16, (cy - ty - ny + 0.5) as i16);
    let p1 = ((cx + tx - nx + 0.5) as i16, (cy + ty - ny + 0.5) as i16);
    let p2 = ((cx + tx + nx + 0.5) as i16, (cy + ty + ny + 0.5) as i16);
    let p3 = ((cx - tx + nx + 0.5) as i16, (cy - ty + ny + 0.5) as i16);

    let v_tl = HudSpriteVert { u: u0, v: v0, color: color_abgr, x: p0.0, y: p0.1, z: 0, _pad: 0 };
    let v_tr = HudSpriteVert { u: u1, v: v0, color: color_abgr, x: p1.0, y: p1.1, z: 0, _pad: 0 };
    let v_br = HudSpriteVert { u: u1, v: v1, color: color_abgr, x: p2.0, y: p2.1, z: 0, _pad: 0 };
    let v_bl = HudSpriteVert { u: u0, v: v1, color: color_abgr, x: p3.0, y: p3.1, z: 0, _pad: 0 };
    verts.add(0).write(v_tl);
    verts.add(1).write(v_tr);
    verts.add(2).write(v_br);
    verts.add(3).write(v_tl);
    verts.add(4).write(v_br);
    verts.add(5).write(v_bl);
    sys::sceGuDrawArray(
        GuPrimitive::Triangles,
        VertexType::TEXTURE_16BIT
            | VertexType::COLOR_8888
            | VertexType::VERTEX_16BIT
            | VertexType::TRANSFORM_2D,
        6,
        ptr::null(),
        verts as *const c_void,
    );
}

#[inline]
unsafe fn draw_uv_quad(
    u0: i16,
    v0: i16,
    u1: i16,
    v1: i16,
    x0: i16,
    y0: i16,
    x1: i16,
    y1: i16,
    color_abgr: u32,
) {
    let verts = sys::sceGuGetMemory((2 * core::mem::size_of::<HudSpriteVert>()) as i32)
        as *mut HudSpriteVert;
    if verts.is_null() {
        return;
    }
    verts.add(0).write(HudSpriteVert { u: u0, v: v0, color: color_abgr, x: x0, y: y0, z: 0, _pad: 0 });
    verts.add(1).write(HudSpriteVert { u: u1, v: v1, color: color_abgr, x: x1, y: y1, z: 0, _pad: 0 });
    sys::sceGuDrawArray(
        GuPrimitive::Sprites,
        VertexType::TEXTURE_16BIT
            | VertexType::COLOR_8888
            | VertexType::VERTEX_16BIT
            | VertexType::TRANSFORM_2D,
        2,
        ptr::null(),
        verts as *const c_void,
    );
}

/// Draw an unsigned integer using Bungie's real italic `hud_counter_numbers`. Returns right edge X.
pub unsafe fn draw_hud_number(
    x: i16,
    y: i16,
    digit_w: i16,
    digit_h: i16,
    val: u32,
    min_digits: usize,
    color_abgr: u32,
) -> i16 {
    let mut digits = [0u8; 6];
    let mut len = 0usize;
    let mut v = val;
    loop {
        digits[len] = (v % 10) as u8;
        len += 1;
        v /= 10;
        if v == 0 || len >= digits.len() {
            break;
        }
    }
    while len < min_digits && len < digits.len() {
        digits[len] = 0;
        len += 1;
    }
    let mut cx = x;
    let step = (digit_w - 3).max(5);
    for i in (0..len).rev() {
        draw_sprite(HudSpriteId::digit(digits[i]), cx, y, cx + digit_w, y + digit_h, color_abgr);
        cx += step;
    }
    cx
}

/// Draw a Halo CE navpoint distance (`"42.5m"`) using real Bungie italic HUD counter digits!
pub unsafe fn draw_hud_distance(x: i16, y: i16, meters_tenths: u32, color_abgr: u32) {
    let whole = meters_tenths / 10;
    let tenths = meters_tenths % 10;
    let dw = 11i16;
    let dh = 8i16;
    let mut cx = draw_hud_number(x, y, dw, dh, whole, 1, color_abgr);
    draw_sprite(HudSpriteId::DigitDot, cx - 2, y, cx + 6, y + dh, color_abgr);
    cx += 4;
    cx = draw_hud_number(cx, y, dw, dh, tenths, 1, color_abgr);
    draw_sprite(HudSpriteId::DigitM, cx - 1, y, cx + 10, y + dh, color_abgr);
}
