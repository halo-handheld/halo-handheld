//! Always-compiled 8x8 MSX GE sprite font & 2D solid rectangle helper (Phase 9 HUD & Menus).
use core::ffi::c_void;
use core::ptr;
use psp::sys::{
    self, BlendFactor, BlendOp, GuPrimitive, GuState, MipmapLevel, TextureColorComponent,
    TextureEffect, TextureFilter, TexturePixelFormat, VertexType,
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

pub unsafe fn draw_text(x: i16, y: i16, color_abgr: u32, text: &str) {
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
