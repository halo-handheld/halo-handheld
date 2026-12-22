//! Authentic Bungie Halo CE UI Font Renderer (`ui\large_ui` & `ui\small_ui` cooked from `ui.map`)
//! with automatic fallback to built-in 8x8 MSX sprite font + 2D solid rectangle helper.

use crate::ui_assets;
use core::ffi::c_void;
use core::ptr;
use pack_format::ui_pack::{UI_FONT_CHAR_COUNT, UI_FONT_FIRST_CHAR};
use psp::sys::{
    self, BlendFactor, BlendOp, GuPrimitive, GuState, GuTexWrapMode, MipmapLevel,
    TextureColorComponent, TextureEffect, TextureFilter, TexturePixelFormat, VertexType,
};

static MSX_FONT: &[u8; 2048] = include_bytes!("msxfont.bin");

#[repr(align(16))]
struct FontAtlas([u16; 128 * 128]);
static mut FONT_ATLAS: FontAtlas = FontAtlas([0; 128 * 128]);
static mut FONT_INIT: bool = false;

#[repr(C)]
#[derive(Clone, Copy)]
struct SpriteVert {
    u: i16,
    v: i16,
    color: u32,
    x: i16,
    y: i16,
    z: i16,
    _pad: i16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SolidSpriteVert {
    color: u32,
    x: i16,
    y: i16,
    z: i16,
    _pad: i16,
}

pub fn init_font() {
    unsafe {
        if FONT_INIT {
            return;
        }
        let dst = (&raw mut FONT_ATLAS.0) as *mut u16;
        for ch in 0..256usize {
            let gx = (ch % 16) * 8;
            let gy = (ch / 16) * 8;
            for row in 0..8usize {
                let bits = MSX_FONT[ch * 8 + row];
                for col in 0..8usize {
                    let on = (bits & (0x80 >> col)) != 0;
                    let idx = (gy + row) * 128 + (gx + col);
                    *dst.add(idx) = if on { 0xFFFF } else { 0x0000 };
                }
            }
        }
        sys::sceKernelDcacheWritebackAll();
        FONT_INIT = true;
    }
}

pub unsafe fn draw_rect(x0: i16, y0: i16, x1: i16, y1: i16, color_abgr: u32) {
    let verts = sys::sceGuGetMemory((2 * core::mem::size_of::<SolidSpriteVert>()) as i32)
        as *mut SolidSpriteVert;
    if verts.is_null() {
        return;
    }
    verts.add(0).write(SolidSpriteVert { color: color_abgr, x: x0, y: y0, z: 0, _pad: 0 });
    verts.add(1).write(SolidSpriteVert { color: color_abgr, x: x1, y: y1, z: 0, _pad: 0 });
    sys::sceGuDrawArray(
        GuPrimitive::Sprites,
        VertexType::COLOR_8888 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_2D,
        2,
        ptr::null(),
        verts as *const c_void,
    );
}

pub fn measure_text(text: &str, large: bool) -> i16 {
    if let Some((_desc, glyphs, _pixels)) = ui_assets::font_desc(large) {
        let mut w = 0i16;
        if text.is_ascii() {
            for &b in text.as_bytes() {
                let idx = b.saturating_sub(UI_FONT_FIRST_CHAR) as usize;
                if idx < UI_FONT_CHAR_COUNT {
                    w += glyphs[idx].advance as i16;
                } else {
                    w += 6;
                }
            }
            return w;
        }
        let pgf_scale = if large { 1.0 } else { 0.72 };
        for ch in text.chars() {
            if ch.is_ascii() {
                let idx = (ch as u8).saturating_sub(UI_FONT_FIRST_CHAR) as usize;
                if idx < UI_FONT_CHAR_COUNT {
                    w += glyphs[idx].advance as i16;
                } else {
                    w += 6;
                }
            } else {
                #[cfg(target_os = "psp")]
                {
                    w += crate::pgf_font::measure_char(ch, pgf_scale);
                }
                #[cfg(not(target_os = "psp"))]
                {
                    let _ = pgf_scale;
                    w += if large { 16 } else { 12 };
                }
            }
        }
        return w;
    }
    (text.chars().count() as i16) * 8
}

pub unsafe fn draw_text_styled(x: i16, y: i16, color_abgr: u32, text: &str, large: bool) {
    if !text.is_ascii() {
        let baseline = ui_assets::font_desc(large).map_or(y + 11, |(d, _, _)| y + d.ascent);
        let pgf_scale = if large { 1.0 } else { 0.72 };
        let mut cx = x;
        let bytes = text.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i].is_ascii() {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii() {
                    i += 1;
                }
                if let Ok(run) = core::str::from_utf8(&bytes[start..i]) {
                    draw_text_styled_ascii(cx, y, color_abgr, run, large);
                    cx += measure_text(run, large);
                }
            } else if let Ok(rest) = core::str::from_utf8(&bytes[i..]) {
                let Some(ch) = rest.chars().next() else { break };
                #[cfg(target_os = "psp")]
                {
                    cx += crate::pgf_font::draw_char(cx, baseline, color_abgr, ch, pgf_scale);
                }
                #[cfg(not(target_os = "psp"))]
                {
                    let _ = (baseline, pgf_scale);
                    cx += if large { 16 } else { 12 };
                }
                i += ch.len_utf8();
            } else {
                i += 1;
            }
        }
        return;
    }
    draw_text_styled_ascii(x, y, color_abgr, text, large);
}

unsafe fn draw_text_styled_ascii(x: i16, y: i16, color_abgr: u32, text: &str, large: bool) {
    let Some((desc, glyphs, pixels)) = ui_assets::font_desc(large) else {
        draw_text_msx(x, y, color_abgr, text);
        return;
    };
    let len = text.len().min(64);
    if len == 0 {
        return;
    }
    let bytes = &text.as_bytes()[..len];
    let mut quad_count = 0usize;
    for &b in bytes {
        let idx = b.saturating_sub(UI_FONT_FIRST_CHAR) as usize;
        if idx < UI_FONT_CHAR_COUNT && glyphs[idx].w > 0 && glyphs[idx].h > 0 {
            quad_count += 1;
        }
    }
    if quad_count == 0 {
        return;
    }

    let total_verts = quad_count * 4;
    let verts = sys::sceGuGetMemory((total_verts * core::mem::size_of::<SpriteVert>()) as i32)
        as *mut SpriteVert;
    if verts.is_null() {
        return;
    }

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
        desc.atlas_width as i32,
        desc.atlas_height as i32,
        desc.atlas_width as i32,
        pixels.as_ptr() as *const c_void,
    );
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Nearest, TextureFilter::Nearest);
    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);

    let alpha_top = color_abgr >> 24;
    let shadow_col = ((alpha_top * 3 / 4) << 24) | 0x0008_0400;
    let baseline = y + desc.ascent;
    let mut vi = 0usize;

    let mut cx = x;
    for &b in bytes {
        let idx = b.saturating_sub(UI_FONT_FIRST_CHAR) as usize;
        if idx < UI_FONT_CHAR_COUNT {
            let g = glyphs[idx];
            if g.w > 0 && g.h > 0 {
                let gx = cx + g.ox as i16 + 1;
                let gy = baseline - g.oy as i16 + 1;
                verts.add(vi).write(SpriteVert {
                    u: g.u as i16,
                    v: g.v as i16,
                    color: shadow_col,
                    x: gx,
                    y: gy,
                    z: 0,
                    _pad: 0,
                });
                verts.add(vi + 1).write(SpriteVert {
                    u: (g.u + g.w as u16) as i16,
                    v: (g.v + g.h as u16) as i16,
                    color: shadow_col,
                    x: gx + g.w as i16,
                    y: gy + g.h as i16,
                    z: 0,
                    _pad: 0,
                });
                vi += 2;
            }
            cx += g.advance as i16;
        } else {
            cx += 6;
        }
    }

    cx = x;
    for &b in bytes {
        let idx = b.saturating_sub(UI_FONT_FIRST_CHAR) as usize;
        if idx < UI_FONT_CHAR_COUNT {
            let g = glyphs[idx];
            if g.w > 0 && g.h > 0 {
                let gx = cx + g.ox as i16;
                let gy = baseline - g.oy as i16;
                verts.add(vi).write(SpriteVert {
                    u: g.u as i16,
                    v: g.v as i16,
                    color: color_abgr,
                    x: gx,
                    y: gy,
                    z: 0,
                    _pad: 0,
                });
                verts.add(vi + 1).write(SpriteVert {
                    u: (g.u + g.w as u16) as i16,
                    v: (g.v + g.h as u16) as i16,
                    color: color_abgr,
                    x: gx + g.w as i16,
                    y: gy + g.h as i16,
                    z: 0,
                    _pad: 0,
                });
                vi += 2;
            }
            cx += g.advance as i16;
        } else {
            cx += 6;
        }
    }

    sys::sceGuDrawArray(
        GuPrimitive::Sprites,
        VertexType::TEXTURE_16BIT
            | VertexType::COLOR_8888
            | VertexType::VERTEX_16BIT
            | VertexType::TRANSFORM_2D,
        vi as i32,
        ptr::null(),
        verts as *const c_void,
    );

    sys::sceGuDisable(GuState::Blend);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);
}

pub unsafe fn draw_text_large(x: i16, y: i16, color_abgr: u32, text: &str) {
    draw_text_styled(x, y, color_abgr, text, true);
}

/// Draw compact Bungie `ui\small_ui` text at exact PSP-480x272 Halo CE HUD scale (~0.78x).
pub unsafe fn draw_text_hud_compact(x: i16, y: i16, color_abgr: u32, text: &str) {
    if !text.is_ascii() {
        let sc = 0.78f32;
        let baseline = ui_assets::font_desc(false)
            .map_or(y + 9, |(d, _, _)| (y as f32 + (d.ascent as f32) * sc) as i16);
        let pgf_scale = 0.56f32;
        let mut cx = x;
        let bytes = text.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i].is_ascii() {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii() {
                    i += 1;
                }
                if let Ok(run) = core::str::from_utf8(&bytes[start..i]) {
                    draw_text_hud_compact_ascii(cx, y, color_abgr, run);
                    cx += ((measure_text(run, false) as f32) * sc + 0.5) as i16;
                }
            } else if let Ok(rest) = core::str::from_utf8(&bytes[i..]) {
                let Some(ch) = rest.chars().next() else { break };
                #[cfg(target_os = "psp")]
                {
                    cx += crate::pgf_font::draw_char(cx, baseline, color_abgr, ch, pgf_scale);
                }
                #[cfg(not(target_os = "psp"))]
                {
                    let _ = (baseline, pgf_scale);
                    cx += 10;
                }
                i += ch.len_utf8();
            } else {
                i += 1;
            }
        }
        return;
    }
    draw_text_hud_compact_ascii(x, y, color_abgr, text);
}

unsafe fn draw_text_hud_compact_ascii(x: i16, y: i16, color_abgr: u32, text: &str) {
    let Some((desc, glyphs, pixels)) = ui_assets::font_desc(false) else {
        draw_text_msx(x, y, color_abgr, text);
        return;
    };
    let len = text.len().min(64);
    if len == 0 {
        return;
    }
    let bytes = &text.as_bytes()[..len];
    let mut quad_count = 0usize;
    for &b in bytes {
        let idx = b.saturating_sub(UI_FONT_FIRST_CHAR) as usize;
        if idx < UI_FONT_CHAR_COUNT && glyphs[idx].w > 0 && glyphs[idx].h > 0 {
            quad_count += 1;
        }
    }
    if quad_count == 0 {
        return;
    }
    let verts = sys::sceGuGetMemory((quad_count * 4 * core::mem::size_of::<SpriteVert>()) as i32)
        as *mut SpriteVert;
    if verts.is_null() {
        return;
    }
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Fog);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
    sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 0);
    sys::sceGuTexImage(
        MipmapLevel::None,
        desc.atlas_width as i32,
        desc.atlas_height as i32,
        desc.atlas_width as i32,
        pixels.as_ptr() as *const c_void,
    );
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);

    let sc = 0.78f32;
    let alpha_top = color_abgr >> 24;
    let shadow_col = ((alpha_top * 3 / 4) << 24) | 0x0008_0400;
    let baseline = y as f32 + (desc.ascent as f32) * sc;
    let mut vi = 0usize;

    for pass in 0..2 {
        let col = if pass == 0 { shadow_col } else { color_abgr };
        let sh = if pass == 0 { 1i16 } else { 0i16 };
        let mut cx = x as f32;
        for &b in bytes {
            let idx = b.saturating_sub(UI_FONT_FIRST_CHAR) as usize;
            if idx < UI_FONT_CHAR_COUNT {
                let g = glyphs[idx];
                if g.w > 0 && g.h > 0 {
                    let gx = (cx + (g.ox as f32) * sc) as i16 + sh;
                    let gy = (baseline - (g.oy as f32) * sc) as i16 + sh;
                    let gw = ((g.w as f32) * sc + 0.5) as i16;
                    let gh = ((g.h as f32) * sc + 0.5) as i16;
                    verts.add(vi).write(SpriteVert {
                        u: g.u as i16, v: g.v as i16, color: col, x: gx, y: gy, z: 0, _pad: 0,
                    });
                    verts.add(vi + 1).write(SpriteVert {
                        u: (g.u + g.w as u16) as i16, v: (g.v + g.h as u16) as i16, color: col,
                        x: gx + gw.max(1), y: gy + gh.max(1), z: 0, _pad: 0,
                    });
                    vi += 2;
                }
                cx += (g.advance as f32) * sc;
            } else {
                cx += 5.0;
            }
        }
    }
    sys::sceGuDrawArray(
        GuPrimitive::Sprites,
        VertexType::TEXTURE_16BIT | VertexType::COLOR_8888 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_2D,
        vi as i32,
        ptr::null(),
        verts as *const c_void,
    );
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);
}

pub unsafe fn draw_text_small(x: i16, y: i16, color_abgr: u32, text: &str) {
    draw_text_styled(x, y, color_abgr, text, false);
}

#[repr(C, align(4))]
#[derive(Clone, Copy)]
struct SplashGlyphVert {
    u: f32,
    v: f32,
    color: u32,
    x: f32,
    y: f32,
    z: f32,
}

#[inline]
fn pack_abgr(r: u8, g: u8, b: u8, a: u8) -> u32 {
    ((a as u32) << 24) | ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

#[inline]
fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    let v = (a as f32) + ((b as f32) - (a as f32)) * t.clamp(0.0, 1.0);
    v.clamp(0.0, 255.0) as u8
}

/// Draw a Minecraft-inspired tilted, rhythmically pulsing Halo-aesthetic splash banner
/// using Bungie's `ui\large_ui` (Handel Gothic) font with:
/// - `-13.5°` diagonal tilt & energetic scale bounce (`halo_menu::splash_pulse_state`)
/// - Crisp deep-cobalt offset drop shadow + tight backing contour for ringworld contrast
/// - Breathing 4-tap radial additive Halo energy-shield golden bloom
/// - Per-vertex metallic MJOLNIR Visor Gold vertical gradient + periodic specular sheen
pub unsafe fn draw_text_splash(cx: f32, cy: f32, text: &str, frame_idx: u32) {
    let Some((desc, glyphs, pixels)) = ui_assets::font_desc(true) else {
        let w = (text.len().min(60) as i16) * 8;
        draw_text_msx((cx as i16) - w / 2, (cy as i16) - 4, 0xFF60_E8FF, text);
        return;
    };
    let len = text.len().min(48);
    if len == 0 {
        return;
    }
    let bytes = &text.as_bytes()[..len];

    // Measure exact unscaled width (with subtle +0.5px tracking so tight rotated strokes stay crisp)
    // and vertical glyph bounds so rotation pivots cleanly at the true visual center.
    const TRACKING: f32 = 0.55;
    let mut raw_w = 0.0f32;
    let mut min_y = 1000.0f32;
    let mut max_y = -1000.0f32;
    let mut quad_count = 0usize;
    let ascent = desc.ascent as f32;
    for (i, &b) in bytes.iter().enumerate() {
        let idx = b.saturating_sub(UI_FONT_FIRST_CHAR) as usize;
        if idx < UI_FONT_CHAR_COUNT {
            let g = glyphs[idx];
            if g.w > 0 && g.h > 0 {
                let gy0 = ascent - g.oy as f32;
                let gy1 = gy0 + g.h as f32;
                if gy0 < min_y {
                    min_y = gy0;
                }
                if gy1 > max_y {
                    max_y = gy1;
                }
                quad_count += 1;
            }
            raw_w += g.advance as f32;
        } else {
            raw_w += 6.0;
        }
        if i + 1 < len {
            raw_w += TRACKING;
        }
    }
    if quad_count == 0 || raw_w <= 1.0 {
        return;
    }
    if max_y <= min_y {
        min_y = 0.0;
        max_y = ascent.max(12.0);
    }

    let ox_mid = raw_w * 0.5;
    let oy_mid = (min_y + max_y) * 0.5;
    let inv_h = 1.0 / (max_y - min_y).max(1.0);
    let inv_w = 1.0 / raw_w;

    // Auto-fit to ~138 px nominal width so the splash tucks compactly beside the logo corner
    // with generous clearance from both the untouched menu panel and the right screen edge.
    let base_scale = (138.0 * inv_w).clamp(0.60, 0.82);
    let (bounce, glint_pos) = halo_menu::splash_pulse_state(frame_idx);
    let scale = base_scale * (1.0 + 0.095 * bounce);

    // Classic Minecraft counter-clockwise tilt (~-13.0 deg, slanting upward to the right).
    const TILT_RAD: f32 = -0.227;
    let (sin_a, cos_a) = halo_sim::sim_sin_cos(TILT_RAD);

    // Allocate 7 layered passes in one contiguous GE scratch buffer:
    //   Pass 1 (additive): 4 wide radial energy-shield bloom layers behind the letters
    //   Pass 2 (alpha):    2 crisp dark-cobalt shadow layers (deep Minecraft drop shadow + tight backing)
    //   Pass 3 (alpha):    1 razor-sharp metallic MJOLNIR Visor Gold gradient layer
    let verts_per_pass = quad_count * 6;
    let total_verts = verts_per_pass * 7;
    let verts = sys::sceGuGetMemory((total_verts * core::mem::size_of::<SplashGlyphVert>()) as i32)
        as *mut SplashGlyphVert;
    if verts.is_null() {
        return;
    }

    let aw = desc.atlas_width as f32;
    let ah = desc.atlas_height as f32;

    let emit_pass = |dst: *mut SplashGlyphVert,
                     start: usize,
                     dx: f32,
                     dy: f32,
                     sc: f32,
                     solid_col: Option<u32>|
     -> usize {
        let mut vi = start;
        let mut pen_x = 0.0f32;
        for &b in bytes {
            let idx = b.saturating_sub(UI_FONT_FIRST_CHAR) as usize;
            if idx < UI_FONT_CHAR_COUNT {
                let g = glyphs[idx];
                if g.w > 0 && g.h > 0 {
                    // Expand 0.5 texels into the 2px transparent atlas gutter for smooth rotated AA edges.
                    let pad = 0.5f32;
                    let u0 = (g.u as f32 - pad).max(0.0);
                    let v0 = (g.v as f32 - pad).max(0.0);
                    let u1 = (g.u as f32 + g.w as f32 + pad).min(aw);
                    let v1 = (g.v as f32 + g.h as f32 + pad).min(ah);

                    let lx0 = (pen_x + g.ox as f32 - pad) - ox_mid;
                    let ly0 = (ascent - g.oy as f32 - pad) - oy_mid;
                    let lx1 = lx0 + g.w as f32 + pad * 2.0;
                    let ly1 = ly0 + g.h as f32 + pad * 2.0;

                    let xform = |lx: f32, ly: f32| -> (f32, f32) {
                        (
                            cx + dx + (lx * cos_a - ly * sin_a) * sc,
                            cy + dy + (lx * sin_a + ly * cos_a) * sc,
                        )
                    };
                    let (x0, y0) = xform(lx0, ly0);
                    let (x1, y1) = xform(lx1, ly0);
                    let (x2, y2) = xform(lx1, ly1);
                    let (x3, y3) = xform(lx0, ly1);

                    let (c_top, c_bot) = if let Some(col) = solid_col {
                        (col, col)
                    } else {
                        // Normalized vertical position across string cap height for uniform gold gradient.
                        let t_top = ((ascent - g.oy as f32) - min_y) * inv_h;
                        let t_bot = ((ascent - g.oy as f32 + g.h as f32) - min_y) * inv_h;
                        let u_norm = (pen_x + (g.advance as f32) * 0.5) * inv_w;
                        let shimmer = (1.0 - (u_norm - glint_pos).abs() * 5.0).max(0.0) * 0.55;

                        let grad = |vt: f32| -> u32 {
                            // Top: luminous ice-gold highlight (#FFFCE0) -> Bottom: rich MJOLNIR amber (#FFA016)
                            let r = 255u8;
                            let gr = lerp_u8(252, 160, vt);
                            let bl = lerp_u8(224, 22, vt);
                            pack_abgr(
                                r,
                                lerp_u8(gr, 255, shimmer),
                                lerp_u8(bl, 248, shimmer),
                                255,
                            )
                        };
                        (grad(t_top), grad(t_bot))
                    };

                    let v_tl = SplashGlyphVert { u: u0, v: v0, color: c_top, x: x0, y: y0, z: 0.0 };
                    let v_tr = SplashGlyphVert { u: u1, v: v0, color: c_top, x: x1, y: y1, z: 0.0 };
                    let v_br = SplashGlyphVert { u: u1, v: v1, color: c_bot, x: x2, y: y2, z: 0.0 };
                    let v_bl = SplashGlyphVert { u: u0, v: v1, color: c_bot, x: x3, y: y3, z: 0.0 };
                    dst.add(vi).write(v_tl);
                    dst.add(vi + 1).write(v_tr);
                    dst.add(vi + 2).write(v_br);
                    dst.add(vi + 3).write(v_tl);
                    dst.add(vi + 4).write(v_br);
                    dst.add(vi + 5).write(v_bl);
                    vi += 6;
                }
                pen_x += g.advance as f32 + TRACKING;
            } else {
                pen_x += 6.0 + TRACKING;
            }
        }
        vi
    };

    // Pass 1: Subtle wide 4-tap radial Halo energy-shield aura behind the text (additive)
    let mut vi = 0usize;
    let glow_alpha = (12.0 + bounce * 16.0).clamp(10.0, 34.0) as u8;
    let glow_col = pack_abgr(255, 190, 44, glow_alpha);
    let glow_r = 1.55f32;
    vi = emit_pass(verts, vi, -glow_r, 0.0, scale, Some(glow_col));
    vi = emit_pass(verts, vi, glow_r, 0.0, scale, Some(glow_col));
    vi = emit_pass(verts, vi, 0.0, -glow_r, scale, Some(glow_col));
    vi = emit_pass(verts, vi, 0.0, glow_r, scale, Some(glow_col));
    let glow_end = vi;

    // Pass 2: Crisp deep Minecraft offset drop shadow + subtle dark edge separation (drawn OVER glow so letters stay sharp!)
    vi = emit_pass(verts, vi, 1.7, 2.1, scale, Some(pack_abgr(4, 10, 24, 228)));
    vi = emit_pass(verts, vi, 0.6, 0.75, scale, Some(pack_abgr(6, 12, 26, 175)));
    let shadow_end = vi;

    // Pass 3: Main metallic MJOLNIR Visor Gold vertical gradient + specular glint
    let main_end = emit_pass(verts, vi, 0.0, 0.0, scale, None);

    let vtype = || {
        VertexType::TEXTURE_32BITF
            | VertexType::COLOR_8888
            | VertexType::VERTEX_32BITF
            | VertexType::TRANSFORM_2D
    };

    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Fog);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 0);
    sys::sceGuTexImage(
        MipmapLevel::None,
        desc.atlas_width as i32,
        desc.atlas_height as i32,
        desc.atlas_width as i32,
        pixels.as_ptr() as *const c_void,
    );
    sys::sceGuTexFlush();
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
    sys::sceGuTexScale(1.0, 1.0);
    sys::sceGuTexOffset(0.0, 0.0);

    // 1. Additive Halo energy-shield aura behind the text
    sys::sceGuBlendFunc(
        BlendOp::Add,
        BlendFactor::SrcAlpha,
        BlendFactor::Fix,
        0,
        0xFFFF_FFFF,
    );
    sys::sceGuDrawArray(
        GuPrimitive::Triangles,
        vtype(),
        glow_end as i32,
        ptr::null(),
        verts as *const c_void,
    );

    // 2. Restore standard alpha blend (mandatory real-PSP-3000 invariant!) & draw crisp shadows + metallic gold text
    sys::sceGuBlendFunc(
        BlendOp::Add,
        BlendFactor::SrcAlpha,
        BlendFactor::OneMinusSrcAlpha,
        0,
        0,
    );
    sys::sceGuDrawArray(
        GuPrimitive::Triangles,
        vtype(),
        (main_end - glow_end) as i32,
        ptr::null(),
        verts.add(glow_end) as *const c_void,
    );
    let _ = shadow_end;

    sys::sceGuDisable(GuState::Blend);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);
}


pub unsafe fn draw_text_msx(x: i16, y: i16, color_abgr: u32, text: &str) {
    let len = text.len().min(60);
    if len == 0 {
        return;
    }
    let verts = sys::sceGuGetMemory((len * 2 * core::mem::size_of::<SpriteVert>()) as i32)
        as *mut SpriteVert;
    if verts.is_null() {
        return;
    }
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
        128,
        128,
        128,
        &raw const FONT_ATLAS as *const c_void,
    );
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Nearest, TextureFilter::Nearest);
    let mut cx = x;
    for (i, &ch) in text.as_bytes()[..len].iter().enumerate() {
        let u0 = ((ch as i16) % 16) * 8;
        let v0 = ((ch as i16) / 16) * 8;
        verts.add(i * 2).write(SpriteVert {
            u: u0,
            v: v0,
            color: color_abgr,
            x: cx,
            y,
            z: 0,
            _pad: 0,
        });
        verts.add(i * 2 + 1).write(SpriteVert {
            u: u0 + 8,
            v: v0 + 8,
            color: color_abgr,
            x: cx + 8,
            y: y + 8,
            z: 0,
            _pad: 0,
        });
        cx += 8;
    }
    sys::sceGuDrawArray(
        GuPrimitive::Sprites,
        VertexType::TEXTURE_16BIT
            | VertexType::COLOR_8888
            | VertexType::VERTEX_16BIT
            | VertexType::TRANSFORM_2D,
        (len * 2) as i32,
        ptr::null(),
        verts as *const c_void,
    );
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);
}
