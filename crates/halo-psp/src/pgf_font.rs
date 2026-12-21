//! Pure `#![no_std]` PSP PGF (`flash0:/font/*.pgf`) streaming decoder and 72-slot
//! LRU glyph atlas cache for non-ASCII Unicode characters (Spanish/European accents,
//! Cyrillic, Korean Hangul, Japanese Kana/Kanji, and Chinese Hanzi).
//!
//! Reads `flash0:/font/{ltn0,kr0,jpn0}.pgf` strictly read-only via `sceIoOpen` with
//! zero `sceLibFont` PRX imports (100% safe on real PSP-1000/2000/3000/Go/Vita and
//! PPSSPP) and zero EBOOT binary bloat. Pure ASCII text never touches this module.

use core::ffi::c_void;
use core::ptr;
use psp::sys::{
    self, BlendFactor, BlendOp, GuPrimitive, GuState, GuTexWrapMode, IoOpenFlags, IoWhence,
    MipmapLevel, SceUid, TextureColorComponent, TextureEffect, TextureFilter, TexturePixelFormat,
    VertexType,
};

const ATLAS_W: usize = 256;
const ATLAS_H: usize = 128;
const CELL: usize = 20;
const GRID_COLS: usize = ATLAS_W / CELL; // 12
const GRID_ROWS: usize = ATLAS_H / CELL; // 6
const CACHE_SLOTS: usize = GRID_COLS * GRID_ROWS; // 72 slots (~64 KB RGBA4444)

const FONT_LTN: usize = 0;
const FONT_KR: usize = 1;
const FONT_JPN: usize = 2;

const FONT_PATHS: [&[u8]; 3] = [
    b"flash0:/font/ltn0.pgf\0",
    b"flash0:/font/kr0.pgf\0",
    b"flash0:/font/jpn0.pgf\0",
];

#[repr(align(16))]
struct PgfAtlas([u16; ATLAS_W * ATLAS_H]);

#[derive(Clone, Copy)]
struct CachedGlyph {
    codepoint: u32,
    last_used: u32,
    u: u16,
    v: u16,
    w: u8,
    h: u8,
    left: i8,
    top: i8,
    adv_px: u8,
}

impl CachedGlyph {
    const EMPTY: Self = Self {
        codepoint: 0,
        last_used: 0,
        u: 0,
        v: 0,
        w: 0,
        h: 0,
        left: 0,
        top: 0,
        adv_px: 0,
    };
}

#[derive(Clone, Copy)]
struct PgfMeta {
    probed: bool,
    valid: bool,
    revision: u32,
    cm_min: u16,
    cm_max: u16,
    cmlen: u32,
    cplen: u32,
    cmbpe: u32,
    cpbpe: u32,
    adv_off: u32,
    adv_len: u8,
    comp1_off: u32,
    comp1_len: u32,
    cm_off: u32,
    cp_off: u32,
    cd_off: u32,
}

impl PgfMeta {
    const UNPROBED: Self = Self {
        probed: false,
        valid: false,
        revision: 0,
        cm_min: 0,
        cm_max: 0,
        cmlen: 0,
        cplen: 0,
        cmbpe: 0,
        cpbpe: 0,
        adv_off: 0,
        adv_len: 0,
        comp1_off: 0,
        comp1_len: 0,
        cm_off: 0,
        cp_off: 0,
        cd_off: 0,
    };
}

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

static mut PGF_ATLAS: PgfAtlas = PgfAtlas([0; ATLAS_W * ATLAS_H]);
static mut CACHE: [CachedGlyph; CACHE_SLOTS] = [CachedGlyph::EMPTY; CACHE_SLOTS];
static mut FONTS: [PgfMeta; 3] = [PgfMeta::UNPROBED; 3];
static mut LRU_TICK: u32 = 1;

#[inline]
fn le_u16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

#[inline]
fn le_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

#[inline]
fn le_i32(b: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

#[inline]
fn get_bits(buf: &[u8], bit_pos: usize, nbits: usize) -> u32 {
    let mut val = 0u32;
    for i in 0..nbits {
        let idx = (bit_pos + i) >> 3;
        if idx >= buf.len() {
            break;
        }
        if ((buf[idx] >> ((bit_pos + i) & 7)) & 1) != 0 {
            val |= 1u32 << i;
        }
    }
    val
}

fn read_at(fd: SceUid, offset: u32, dst: &mut [u8]) -> usize {
    unsafe {
        if sys::sceIoLseek(fd, offset as i64, IoWhence::Set) < 0 {
            return 0;
        }
        let n = sys::sceIoRead(fd, dst.as_mut_ptr() as *mut c_void, dst.len() as u32);
        if n <= 0 {
            0
        } else {
            (n as usize).min(dst.len())
        }
    }
}

fn parse_header(hdr: &[u8]) -> Option<PgfMeta> {
    if hdr.len() < 392 || &hdr[4..8] != b"PGF0" {
        return None;
    }
    let hlen = le_u16(hdr, 2) as u32;
    let rev = le_u32(hdr, 8);
    let cmlen = le_u32(hdr, 16);
    let cplen = le_u32(hdr, 20);
    let cmbpe = le_u32(hdr, 24);
    let cpbpe = le_u32(hdr, 28);
    if hlen < 392 || cmlen == 0 || cplen == 0 || cmbpe == 0 || cmbpe > 24 || cpbpe == 0 || cpbpe > 28 {
        return None;
    }
    let cm_min = le_u16(hdr, 182);
    let cm_max = le_u16(hdr, 184);
    let dim_len = hdr[258];
    let xadj_len = hdr[259];
    let yadj_len = hdr[260];
    let adv_len = hdr[261];
    let sh_len = le_u32(hdr, 364);
    let sh_bpe = le_u32(hdr, 368);

    let mut pos = hlen;
    pos = pos.saturating_add((dim_len as u32) * 8);
    pos = pos.saturating_add((xadj_len as u32) * 8);
    pos = pos.saturating_add((yadj_len as u32) * 8);
    let adv_off = pos;
    pos = pos.saturating_add((adv_len as u32) * 8);

    let mut comp1_off = 0u32;
    let mut comp1_len = 0u32;
    if rev >= 3 && hlen >= 424 && hdr.len() >= 424 {
        let c1_len = le_u32(hdr, 396);
        let c2_len = le_u32(hdr, 404);
        if c1_len <= 4096 && c2_len <= 4096 {
            comp1_off = pos;
            comp1_len = c1_len;
            pos = pos.saturating_add(c1_len * 4);
            pos = pos.saturating_add(c2_len * 4);
        }
    }

    let sh_bytes = (((sh_len as u64 * sh_bpe as u64) + 31) / 32) as u32 * 4;
    pos = pos.saturating_add(sh_bytes);
    let cm_off = pos;
    let cm_bytes = (((cmlen as u64 * cmbpe as u64) + 31) / 32) as u32 * 4;
    pos = pos.saturating_add(cm_bytes);
    let cp_off = pos;
    let cp_bytes = (((cplen as u64 * cpbpe as u64) + 31) / 32) as u32 * 4;
    let cd_off = pos.saturating_add(cp_bytes);

    Some(PgfMeta {
        probed: true,
        valid: true,
        revision: rev,
        cm_min,
        cm_max,
        cmlen,
        cplen,
        cmbpe,
        cpbpe,
        adv_off,
        adv_len,
        comp1_off,
        comp1_len,
        cm_off,
        cp_off,
        cd_off,
    })
}

fn ensure_meta(font_idx: usize) -> Option<PgfMeta> {
    unsafe {
        let slot = &mut (*(&raw mut FONTS))[font_idx];
        if slot.probed {
            return slot.valid.then_some(*slot);
        }
        slot.probed = true;
        let fd = sys::sceIoOpen(FONT_PATHS[font_idx].as_ptr(), IoOpenFlags::RD_ONLY, 0);
        if fd.0 < 0 {
            return None;
        }
        let mut hdr = [0u8; 424];
        let n = read_at(fd, 0, &mut hdr);
        let _ = sys::sceIoClose(fd);
        if let Some(meta) = parse_header(&hdr[..n]) {
            *slot = meta;
            Some(meta)
        } else {
            None
        }
    }
}

/// Resolve `codepoint` to its `charmap` index (supports both rev 2 flat & rev 3 compressed ranges).
fn resolve_cm_index(fd: SceUid, meta: &PgfMeta, cp: u16) -> Option<u32> {
    if cp < meta.cm_min || cp > meta.cm_max {
        return None;
    }
    if meta.revision >= 3 && meta.comp1_len > 0 {
        // Each range entry is `(base: u16, count: u16)` (4 bytes). Scan in small 256-byte chunks.
        let mut idx = 0u32;
        let mut rem = meta.comp1_len;
        let mut file_off = meta.comp1_off;
        let mut buf = [0u8; 256];
        while rem > 0 {
            let chunk_entries = rem.min(64);
            let want = (chunk_entries * 4) as usize;
            let got = read_at(fd, file_off, &mut buf[..want]);
            if got < want {
                return None;
            }
            for i in 0..chunk_entries as usize {
                let base = le_u16(&buf, i * 4);
                let count = le_u16(&buf, i * 4 + 2);
                if cp < base {
                    return None;
                }
                if cp < base.saturating_add(count) {
                    return Some(idx + (cp - base) as u32);
                }
                idx = idx.saturating_add(count as u32);
            }
            file_off += want as u32;
            rem -= chunk_entries;
        }
        None
    } else {
        Some((cp - meta.cm_min) as u32)
    }
}

fn read_packed_entry(fd: SceUid, table_off: u32, index: u32, bpe: u32) -> Option<u32> {
    let bit_off = (index as u64) * (bpe as u64);
    let byte_off = (bit_off >> 3) as u32;
    let bit_rem = (bit_off & 7) as usize;
    let mut tmp = [0u8; 8];
    let got = read_at(fd, table_off.saturating_add(byte_off), &mut tmp);
    if got == 0 {
        return None;
    }
    Some(get_bits(&tmp[..got], bit_rem, bpe as usize))
}

struct DecodedGlyph {
    w: u8,
    h: u8,
    left: i8,
    top: i8,
    adv_px: u8,
    alpha: [u8; CELL * CELL],
}

fn load_glyph_from_font(font_idx: usize, cp: u16) -> Option<DecodedGlyph> {
    let meta = ensure_meta(font_idx)?;
    if cp < meta.cm_min || cp > meta.cm_max {
        return None;
    }
    let fd = unsafe { sys::sceIoOpen(FONT_PATHS[font_idx].as_ptr(), IoOpenFlags::RD_ONLY, 0) };
    if fd.0 < 0 {
        return None;
    }
    let res = (|| {
        let cm_idx = resolve_cm_index(fd, &meta, cp)?;
        if cm_idx >= meta.cmlen {
            return None;
        }
        let glyph_idx = read_packed_entry(fd, meta.cm_off, cm_idx, meta.cmbpe)?;
        if glyph_idx >= meta.cplen {
            return None;
        }
        let ptr_words = read_packed_entry(fd, meta.cp_off, glyph_idx, meta.cpbpe)?;
        // All-ones sentinel marks missing glyph in PGF tables.
        let sentinel = (1u32 << meta.cpbpe) - 1;
        if ptr_words == sentinel {
            return None;
        }
        let glyph_off = meta.cd_off.saturating_add(ptr_words.saturating_mul(4));
        let mut g = [0u8; 256];
        let got = read_at(fd, glyph_off, &mut g);
        if got < 12 {
            return None;
        }
        let _gsize = get_bits(&g, 0, 14);
        let raw_w = get_bits(&g, 14, 7) as usize;
        let raw_h = get_bits(&g, 21, 7) as usize;
        let mut left = get_bits(&g, 28, 7) as i32;
        if left >= 64 {
            left -= 128;
        }
        let mut top = get_bits(&g, 35, 7) as i32;
        if top >= 64 {
            top -= 128;
        }
        let flags = get_bits(&g, 42, 6);
        let mut bp = 64usize; // 48 header + 7 magic + 9 shadow_id
        bp += if (flags & 0x04) != 0 { 8 } else { 64 };
        bp += if (flags & 0x08) != 0 { 8 } else { 64 };
        bp += if (flags & 0x10) != 0 { 8 } else { 64 };
        let adv_x_26_6 = if (flags & 0x20) != 0 {
            let adv_idx = get_bits(&g, bp, 8) as u32;
            bp += 8;
            if adv_idx < meta.adv_len as u32 {
                let mut abuf = [0u8; 4];
                if read_at(fd, meta.adv_off + adv_idx * 8, &mut abuf) == 4 {
                    le_i32(&abuf, 0)
                } else {
                    (raw_w as i32) << 6
                }
            } else {
                (raw_w as i32) << 6
            }
        } else {
            let v = get_bits(&g, bp, 32) as i32;
            bp += 64;
            v
        };
        let adv_px = ((adv_x_26_6 + 32) >> 6).clamp(4, 24) as u8;
        let mut out = DecodedGlyph {
            w: raw_w.min(CELL) as u8,
            h: raw_h.min(CELL) as u8,
            left: left.clamp(-16, 16) as i8,
            top: top.clamp(-16, 20) as i8,
            adv_px,
            alpha: [0; CELL * CELL],
        };
        if raw_w == 0 || raw_h == 0 || raw_w > 32 || raw_h > 32 {
            return Some(out);
        }
        let horiz = (flags & 3) == 1;
        let total = raw_w * raw_h;
        let mut nib = bp / 4;
        let max_nib = got * 2;
        let mut idx = 0usize;
        while idx < total && nib < max_nib {
            let code = ((g[nib >> 1] >> ((nib & 1) * 4)) & 0xF) as usize;
            nib += 1;
            if code < 8 {
                let count = code + 1;
                if nib >= max_nib {
                    break;
                }
                let val = (g[nib >> 1] >> ((nib & 1) * 4)) & 0xF;
                nib += 1;
                for _ in 0..count {
                    if idx >= total {
                        break;
                    }
                    let (px, py) = if horiz {
                        (idx % raw_w, idx / raw_w)
                    } else {
                        (idx / raw_h, idx % raw_h)
                    };
                    if px < CELL && py < CELL {
                        out.alpha[py * CELL + px] = val;
                    }
                    idx += 1;
                }
            } else {
                let count = 16 - code;
                for _ in 0..count {
                    if idx >= total || nib >= max_nib {
                        break;
                    }
                    let val = (g[nib >> 1] >> ((nib & 1) * 4)) & 0xF;
                    nib += 1;
                    let (px, py) = if horiz {
                        (idx % raw_w, idx / raw_w)
                    } else {
                        (idx / raw_h, idx % raw_h)
                    };
                    if px < CELL && py < CELL {
                        out.alpha[py * CELL + px] = val;
                    }
                    idx += 1;
                }
            }
        }
        Some(out)
    })();
    unsafe {
        let _ = sys::sceIoClose(fd);
    }
    res
}

fn fallback_box() -> DecodedGlyph {
    let mut alpha = [0u8; CELL * CELL];
    for y in 0..12 {
        for x in 0..10 {
            if y == 0 || y == 11 || x == 0 || x == 9 {
                alpha[y * CELL + x] = 0xE;
            }
        }
    }
    DecodedGlyph {
        w: 10,
        h: 12,
        left: 1,
        top: 12,
        adv_px: 12,
        alpha,
    }
}

fn font_search_order(cp: u16) -> [usize; 3] {
    match cp {
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => [FONT_KR, FONT_JPN, FONT_LTN],
        0x00A0..=0x04FF => [FONT_LTN, FONT_JPN, FONT_KR],
        _ => [FONT_JPN, FONT_KR, FONT_LTN],
    }
}

fn fetch_or_cache(ch: char) -> CachedGlyph {
    let cp_u32 = ch as u32;
    let cp = if cp_u32 <= 0xFFFF { cp_u32 as u16 } else { b'?' as u16 };
    unsafe {
        LRU_TICK = LRU_TICK.wrapping_add(1).max(1);
        let tick = LRU_TICK;
        let cache = &mut *(&raw mut CACHE);
        let mut victim = 0usize;
        let mut oldest = u32::MAX;
        for (i, entry) in cache.iter_mut().enumerate() {
            if entry.codepoint == cp as u32 {
                entry.last_used = tick;
                return *entry;
            }
            if entry.codepoint == 0 {
                victim = i;
                oldest = 0;
            } else if oldest != 0 && entry.last_used < oldest {
                oldest = entry.last_used;
                victim = i;
            }
        }
        let order = font_search_order(cp);
        let decoded = load_glyph_from_font(order[0], cp)
            .or_else(|| load_glyph_from_font(order[1], cp))
            .or_else(|| load_glyph_from_font(order[2], cp))
            .unwrap_or_else(fallback_box);

        let gx = (victim % GRID_COLS) * CELL;
        let gy = (victim / GRID_COLS) * CELL;
        let atlas = &mut (*(&raw mut PGF_ATLAS)).0;
        for py in 0..CELL {
            let row_off = (gy + py) * ATLAS_W + gx;
            for px in 0..CELL {
                let a = decoded.alpha[py * CELL + px] as u16;
                atlas[row_off + px] = if a == 0 { 0 } else { (a << 12) | 0x0FFF };
            }
        }
        sys::sceKernelDcacheWritebackAll();

        let entry = CachedGlyph {
            codepoint: cp as u32,
            last_used: tick,
            u: gx as u16,
            v: gy as u16,
            w: decoded.w,
            h: decoded.h,
            left: decoded.left,
            top: decoded.top,
            adv_px: decoded.adv_px,
        };
        cache[victim] = entry;
        entry
    }
}

/// Measure the advance width in pixels of a single non-ASCII Unicode character.
pub fn measure_char(ch: char, scale: f32) -> i16 {
    let g = fetch_or_cache(ch);
    ((g.adv_px as f32) * scale + 0.5) as i16
}

/// Draw a single non-ASCII Unicode character using the cached PGF RGBA4444 atlas and
/// return its horizontal advance in pixels.
pub unsafe fn draw_char(
    x: i16,
    baseline: i16,
    color_abgr: u32,
    ch: char,
    scale: f32,
) -> i16 {
    let g = fetch_or_cache(ch);
    let adv = ((g.adv_px as f32) * scale + 0.5) as i16;
    if g.w == 0 || g.h == 0 {
        return adv;
    }
    let verts = sys::sceGuGetMemory((4 * core::mem::size_of::<SpriteVert>()) as i32)
        as *mut SpriteVert;
    if verts.is_null() {
        return adv;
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
        ATLAS_W as i32,
        ATLAS_H as i32,
        ATLAS_W as i32,
        (&raw const PGF_ATLAS.0) as *const c_void,
    );
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);

    let alpha_top = color_abgr >> 24;
    let shadow_col = ((alpha_top * 3 / 4) << 24) | 0x0008_0400;
    let gx = x + ((g.left as f32) * scale) as i16;
    let gy = baseline - ((g.top as f32) * scale + 0.5) as i16;
    let gw = (((g.w as f32) * scale + 0.5) as i16).max(1);
    let gh = (((g.h as f32) * scale + 0.5) as i16).max(1);

    // Drop shadow
    verts.add(0).write(SpriteVert {
        u: g.u as i16,
        v: g.v as i16,
        color: shadow_col,
        x: gx + 1,
        y: gy + 1,
        z: 0,
        _pad: 0,
    });
    verts.add(1).write(SpriteVert {
        u: (g.u + g.w as u16) as i16,
        v: (g.v + g.h as u16) as i16,
        color: shadow_col,
        x: gx + gw + 1,
        y: gy + gh + 1,
        z: 0,
        _pad: 0,
    });
    // Foreground glyph
    verts.add(2).write(SpriteVert {
        u: g.u as i16,
        v: g.v as i16,
        color: color_abgr,
        x: gx,
        y: gy,
        z: 0,
        _pad: 0,
    });
    verts.add(3).write(SpriteVert {
        u: (g.u + g.w as u16) as i16,
        v: (g.v + g.h as u16) as i16,
        color: color_abgr,
        x: gx + gw,
        y: gy + gh,
        z: 0,
        _pad: 0,
    });

    sys::sceGuDrawArray(
        GuPrimitive::Sprites,
        VertexType::TEXTURE_16BIT
            | VertexType::COLOR_8888
            | VertexType::VERTEX_16BIT
            | VertexType::TRANSFORM_2D,
        4,
        ptr::null(),
        verts as *const c_void,
    );

    sys::sceGuDisable(GuState::Blend);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);
    adv
}
