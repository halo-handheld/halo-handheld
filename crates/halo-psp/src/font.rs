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
