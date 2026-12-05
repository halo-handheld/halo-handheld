//! Feature-gated GE sprite 8x8 bitmap text overlay and CSV perf capture (Steps 0.4, 0.7).
//! Completely excluded from the binary when `profiler` feature is disabled.
#![cfg(feature = "profiler")]

use core::ffi::c_void;
use core::ptr;
use halo_prof::{FrameSample, StackBuf, CSV_HEADER};
use psp::sys::{
    self, GuPrimitive, GuState, IoOpenFlags, MipmapLevel, TextureColorComponent, TextureEffect,
    TextureFilter, TexturePixelFormat, VertexType,
};

static MSX_FONT: &[u8; 2048] = include_bytes!("msxfont.bin");

/// 128x128 16-bit RGBA4444 font atlas (16x16 grid of 8x8 glyphs = 32 KB).
#[repr(C, align(16))]
struct FontAtlas([u16; 128 * 128]);

static mut FONT_ATLAS: FontAtlas = FontAtlas([0; 128 * 128]);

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

pub const MAX_CAPTURE_FRAMES: usize = 1000;

pub struct Profiler {
    samples: *mut FrameSample,
    count: usize,
    written: bool,
}

impl Profiler {
    pub fn init(sample_buf: *mut FrameSample) -> Self {
        unsafe {
            // Unpack 256 8x8 monochrome glyphs into a 128x128 RGBA4444 texture atlas.
            for ch in 0..256usize {
                let gx = (ch % 16) * 8;
                let gy = (ch / 16) * 8;
                for row in 0..8usize {
                    let bits = MSX_FONT[ch * 8 + row];
                    for col in 0..8usize {
                        let on = (bits & (0x80 >> col)) != 0;
                        // White opaque for glyph pixel, dark translucent backing for readability
                        FONT_ATLAS.0[(gy + row) * 128 + (gx + col)] = if on { 0xFFFF } else { 0x9000 };
                    }
                }
            }
            sys::sceKernelDcacheWritebackRange(
                &raw const FONT_ATLAS as *const c_void,
                core::mem::size_of::<FontAtlas>() as u32,
            );
        }
        Self {
            samples: sample_buf,
            count: 0,
            written: false,
        }
    }

    pub fn record(&mut self, sample: FrameSample) {
        if self.count < MAX_CAPTURE_FRAMES && !self.samples.is_null() {
            unsafe {
                self.samples.add(self.count).write(sample);
            }
            self.count += 1;
        }
    }

    pub fn recorded_count(&self) -> usize {
        self.count
    }

    pub fn is_written(&self) -> bool {
        self.written
    }

    /// Write recorded samples to `ms0:/PSP/GAME/HALO/perf/<run>.csv` (Step 0.7).
    pub fn write_csv(&mut self, path_z: &[u8]) -> bool {
        if self.count == 0 || self.samples.is_null() {
            return false;
        }
        unsafe {
            // Ensure parent directories exist (ignore errors if already present).
            sys::sceIoMkdir(b"ms0:/PSP\0".as_ptr(), 0o777);
            sys::sceIoMkdir(b"ms0:/PSP/GAME\0".as_ptr(), 0o777);
            sys::sceIoMkdir(b"ms0:/PSP/GAME/HALO\0".as_ptr(), 0o777);
            sys::sceIoMkdir(b"ms0:/PSP/GAME/HALO/perf\0".as_ptr(), 0o777);

            let fd = sys::sceIoOpen(
                path_z.as_ptr(),
                IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC,
                0o777,
            );
            if fd.0 < 0 {
                return false;
            }
            sys::sceIoWrite(fd, CSV_HEADER.as_ptr() as *const c_void, CSV_HEADER.len());
            let mut line = StackBuf::<256>::new();
            for i in 0..self.count {
                line.clear();
                let s = *self.samples.add(i);
                if s.write_csv_row(&mut line).is_ok() {
                    let b = line.as_bytes();
                    sys::sceIoWrite(fd, b.as_ptr() as *const c_void, b.len());
                }
            }
            sys::sceIoClose(fd);
        }
        self.written = true;
        true
    }

    /// Draw one line of 8x8 ASCII text using GE sprites (`GuPrimitive::Sprites`, 2 verts/char).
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
            sys::BlendOp::Add,
            sys::BlendFactor::SrcAlpha,
            sys::BlendFactor::OneMinusSrcAlpha,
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
}
