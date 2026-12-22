//! Custom Halo 3-inspired Spartan helmets (`HLM1` pack baked by `tools/bake_helmets.py`).
//!
//! Embedded in 16-byte aligned static `.rodata` (zero `ms0:` file handles, zero mid-frame
//! VRAM writes, zero mutable shared vertex buffers — 100% safe on real PSP-3000 hardware!).
//!
//! Helmet IDs match `pack_format::campaign::PROFILE_HELMET_NAMES`:
//! - `0` = Stock Halo CE Mark V (rendered directly from `shared.hpak` `Cyborg`)
//! - `1` = Mark VI
//! - `2` = Recon
//! - `3` = EVA
//! - `4` = ODST
//! - `5` = CQB
//! - `6` = Security
//! - `7` = Scout

use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{AtomicBool, Ordering};
use pack_format::campaign::{VISOR_COLOR_COUNT, VISOR_COLOR_RGB};
use psp::sys::{
    self, BlendFactor, BlendOp, ClutPixelFormat, GuPrimitive, GuState, GuTexWrapMode, LightMode,
    MatrixMode, MipmapLevel, ScePspFMatrix4, TextureColorComponent, TextureEffect, TextureFilter,
    TexturePixelFormat, VertexType,
};

#[repr(C, align(16))]
struct AlignedHelmets([u8; include_bytes!("../assets/helmets.bin").len()]);

static HELMETS_BIN: AlignedHelmets = AlignedHelmets(*include_bytes!("../assets/helmets.bin"));

/// Static 16-byte-aligned recolored visor CLUTs for all `VISOR_COLOR_COUNT` visor tints.
/// Initialized once from the baked Gold visor CLUT luminance and flushed via D-cache writeback
/// (`real-hw-gotchas.md` §1a: zero mid-frame VRAM writes!).
#[repr(C, align(16))]
struct AlignedVisorCluts([[u32; 256]; VISOR_COLOR_COUNT]);

static mut VISOR_CLUTS: AlignedVisorCluts = AlignedVisorCluts([[0; 256]; VISOR_COLOR_COUNT]);
static VISOR_CLUTS_READY: AtomicBool = AtomicBool::new(false);

unsafe fn ensure_visor_cluts(hdr: HelmetHeader) {
    if VISOR_CLUTS_READY.load(Ordering::Acquire) {
        return;
    }
    let src = HELMETS_BIN.0.as_ptr().add(hdr.visor_clut_off) as *const u32;
    let dst_all = (&raw mut VISOR_CLUTS.0) as *mut [[u32; 256]; VISOR_COLOR_COUNT];
    for v in 0..VISOR_COLOR_COUNT {
        let [tr, tg, tb] = VISOR_COLOR_RGB[v];
        for i in 0..256 {
            let abgr = ptr::read_unaligned(src.add(i));
            if v == 0 {
                (*dst_all)[v][i] = abgr;
            } else {
                let r = (abgr & 0xFF) as u32;
                let g = ((abgr >> 8) & 0xFF) as u32;
                let b = ((abgr >> 16) & 0xFF) as u32;
                let a = abgr & 0xFF00_0000;
                // Extract polarized visor luminance (boosted slightly so bright specular facets stay crisp).
                let lum = ((r * 77 + g * 150 + b * 29) >> 8).min(255);
                let nr = ((lum * (tr as u32) * 290) >> 16).min(255);
                let ng = ((lum * (tg as u32) * 290) >> 16).min(255);
                let nb = ((lum * (tb as u32) * 290) >> 16).min(255);
                (*dst_all)[v][i] = a | (nb << 16) | (ng << 8) | nr;
            }
        }
    }
    sys::sceKernelDcacheWritebackRange(
        dst_all as *const c_void,
        core::mem::size_of::<AlignedVisorCluts>() as u32,
    );
    VISOR_CLUTS_READY.store(true, Ordering::Release);
}

const MAGIC: [u8; 4] = *b"HLM1";
const HEADER_SIZE: usize = 64;
const TEX_BYTES: usize = 128 * 128;
const CLUT_BYTES: usize = 256 * 4;
const ARMOR_CLUT_COUNT: usize = 9; // 0 = campaign olive, 1..=8 = MP_COLOR_RGB[0..8]

#[derive(Clone, Copy)]
struct HelmetHeader {
    count: u32,
    extent: f32,
    armor_tex_off: usize,
    visor_tex_off: usize,
    armor_cluts_off: usize,
    visor_clut_off: usize,
    entries_off: usize,
}

#[derive(Clone, Copy)]
struct HelmetEntry {
    armor_v_off: usize,
    armor_v_cnt: usize,
    visor_v_off: usize,
    visor_v_cnt: usize,
}

#[inline]
fn read_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

#[inline]
fn read_f32(b: &[u8], off: usize) -> f32 {
    f32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn parse_header() -> Option<HelmetHeader> {
    let b = &HELMETS_BIN.0;
    if b.len() < HEADER_SIZE || b[0..4] != MAGIC || read_u32(b, 4) != 1 {
        return None;
    }
    let count = read_u32(b, 8);
    let extent = read_f32(b, 12);
    let armor_tex_off = read_u32(b, 16) as usize;
    let visor_tex_off = read_u32(b, 20) as usize;
    let armor_cluts_off = read_u32(b, 24) as usize;
    let visor_clut_off = read_u32(b, 28) as usize;
    let entries_off = read_u32(b, 32) as usize;
    if armor_tex_off + TEX_BYTES > b.len()
        || visor_tex_off + TEX_BYTES > b.len()
        || armor_cluts_off + ARMOR_CLUT_COUNT * CLUT_BYTES > b.len()
        || visor_clut_off + CLUT_BYTES > b.len()
        || entries_off + (count as usize) * 16 > b.len()
    {
        return None;
    }
    Some(HelmetHeader {
        count,
        extent,
        armor_tex_off,
        visor_tex_off,
        armor_cluts_off,
        visor_clut_off,
        entries_off,
    })
}

fn parse_entry(hdr: HelmetHeader, helmet_id: u8) -> Option<HelmetEntry> {
    if helmet_id == 0 {
        return None;
    }
    let idx = (helmet_id - 1) as u32;
    if idx >= hdr.count {
        return None;
    }
    let b = &HELMETS_BIN.0;
    let off = hdr.entries_off + (idx as usize) * 16;
    let armor_v_off = read_u32(b, off) as usize;
    let armor_v_cnt = read_u32(b, off + 4) as usize;
    let visor_v_off = read_u32(b, off + 8) as usize;
    let visor_v_cnt = read_u32(b, off + 12) as usize;
    if armor_v_off + armor_v_cnt * 16 > b.len() || visor_v_off + visor_v_cnt * 16 > b.len() {
        return None;
    }
    Some(HelmetEntry {
        armor_v_off,
        armor_v_cnt,
        visor_v_off,
        visor_v_cnt,
    })
}

/// Vertex quantization scale (`i16 [-32767..32767]` -> `[-extent..+extent]` in `Cyborg node[12]` local space).
#[inline]
pub fn helmet_extent() -> f32 {
    parse_header().map_or(0.125, |h| h.extent)
}

/// Draw custom helmet `helmet_id` (`1..=7`) with `team_clut` (`0` = campaign olive, `1..=8` = MP color),
/// rigidly positioned at `model_mat` (already scaled by `helmet_extent()`).
///
/// Leaves GE texture binding dirty — callers MUST reset `bound_tex = u16::MAX` afterward.
/// Strictly restores blend, depth mask, lighting, and texture wrap state (`real-hw-gotchas.md` §1c).
pub unsafe fn draw_helmet(
    helmet_id: u8,
    team_clut: u8,
    visor_color: u8,
    model_mat: &ScePspFMatrix4,
    camo_alpha: u8,
    tex_changes: &mut u32,
) -> u32 {
    let Some(hdr) = parse_header() else { return 0 };
    let Some(ent) = parse_entry(hdr, helmet_id) else { return 0 };
    let base = HELMETS_BIN.0.as_ptr();
    let clut_i = (team_clut as usize).min(ARMOR_CLUT_COUNT - 1);
    let visor_i = (visor_color as usize) % VISOR_COLOR_COUNT;
    if visor_i > 0 {
        ensure_visor_cluts(hdr);
    }

    if camo_alpha > 0 {
        let ca = camo_alpha as u32;
        let inv = (255u32).saturating_sub(ca);
        let c_fix = (ca << 16) | (ca << 8) | ca;
        let inv_fix = (inv << 16) | (inv << 8) | inv;
        sys::sceGuEnable(GuState::Blend);
        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::Fix, BlendFactor::Fix, c_fix, inv_fix);
        sys::sceGuDepthMask(1);
    } else {
        sys::sceGuDisable(GuState::Blend);
        sys::sceGuDepthMask(0);
    }

    sys::sceGuSetMatrix(MatrixMode::Model, model_mat);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
    sys::sceGuTexScale(32.0, 32.0);
    sys::sceGuTexOffset(0.0, 0.0);
    sys::sceGuTexMode(TexturePixelFormat::PsmT8, 0, 0, 1);
    sys::sceGuClutMode(ClutPixelFormat::Psm8888, 0, 0xFF, 0);

    let vtype_bits = (VertexType::TEXTURE_16BIT
        | VertexType::COLOR_5650
        | VertexType::NORMAL_8BIT
        | VertexType::VERTEX_16BIT
        | VertexType::TRANSFORM_3D)
        .bits();

    let mut tris = 0u32;

    // 1. Armor shell + charcoal rubber trim + cyan accent lights
    if ent.armor_v_cnt >= 3 {
        sys::sceGuEnable(GuState::Lighting);
        sys::sceGuLightMode(LightMode::SeparateSpecularColor);
        sys::sceGuSpecular(13.0);
        sys::sceGuModelColor(0x0000_0000, 0xFFFF_FFFF, 0xFFFF_FFFF, 0x00A8_A8A8);
        let armor_clut_ptr = base.add(hdr.armor_cluts_off + clut_i * CLUT_BYTES) as *const c_void;
        let armor_tex_ptr = base.add(hdr.armor_tex_off) as *const c_void;
        sys::sceGuClutLoad(32, armor_clut_ptr);
        sys::sceGuTexImage(MipmapLevel::None, 128, 128, 128, armor_tex_ptr);
        *tex_changes += 1;
        sys::sceGuDrawArray(
            GuPrimitive::Triangles,
            VertexType::from_bits_truncate(vtype_bits),
            ent.armor_v_cnt as i32,
            ptr::null_mut(),
            base.add(ent.armor_v_off) as *const c_void,
        );
        tris += (ent.armor_v_cnt / 3) as u32;
    }

    // 2. Metallic polarized gold visor — exact Cyborg material (`spec=13.0`, `0x00A8A8A8`)
    // so visor warmth & smoothness match Stock Halo CE Mark V 1:1 without washing out!
    if ent.visor_v_cnt >= 3 {
        sys::sceGuEnable(GuState::Lighting);
        sys::sceGuLightMode(LightMode::SeparateSpecularColor);
        sys::sceGuSpecular(13.0);
        sys::sceGuModelColor(0x0000_0000, 0xFFFF_FFFF, 0xFFFF_FFFF, 0x00A8_A8A8);
        let visor_clut_ptr = if visor_i > 0 {
            let tbl = (&raw const VISOR_CLUTS.0) as *const [[u32; 256]; VISOR_COLOR_COUNT];
            (*tbl)[visor_i].as_ptr() as *const c_void
        } else {
            base.add(hdr.visor_clut_off) as *const c_void
        };
        let visor_tex_ptr = base.add(hdr.visor_tex_off) as *const c_void;
        sys::sceGuClutLoad(32, visor_clut_ptr);
        sys::sceGuTexImage(MipmapLevel::None, 128, 128, 128, visor_tex_ptr);
        *tex_changes += 1;
        sys::sceGuDrawArray(
            GuPrimitive::Triangles,
            VertexType::from_bits_truncate(vtype_bits),
            ent.visor_v_cnt as i32,
            ptr::null_mut(),
            base.add(ent.visor_v_off) as *const c_void,
        );
        tris += (ent.visor_v_cnt / 3) as u32;
    }

    // Strictly restore neutral GE state before returning (`real-hw-gotchas.md` §1c).
    sys::sceGuDisable(GuState::Lighting);
    sys::sceGuLightMode(LightMode::SingleColor);
    sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
    if camo_alpha > 0 {
        sys::sceGuDepthMask(0);
        sys::sceGuBlendFunc(
            BlendOp::Add,
            BlendFactor::SrcAlpha,
            BlendFactor::OneMinusSrcAlpha,
            0,
            0,
        );
        sys::sceGuDisable(GuState::Blend);
    }

    tris
}
