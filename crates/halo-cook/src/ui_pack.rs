//! Cooks retail Xbox `ui.map` into PSP-efficient `packs/ui/ui.hpak` (Phase 10A).
//!
//! Includes:
//! - Authentic Bungie fonts (`ui\large_ui`, `ui\small_ui`) packed into 256x128 `Psm4444` atlases
//! - Famous `ui\shell\main_menu\halo_logo` (512x128 `Psm4444`)
//! - `difficulty_options[0..4]` shield emblems (128x128 `Psm4444` each)
//! - `sp_levels[0..10]` campaign mission preview thumbnails (128x64 `Psm5650` each)
//! - `list_field` & `list_item_bkd` translucent glass UI panels (`Psm4444`)
//! - Live 3D Halo Ringworld (`scenery\halo\halo`) + Space/Threshold/Basis sky (`sky\sky_ui\sky_ui`)
//!   with authentic `scnr` placement and `cutscene_camera_points`.

use halo_tags::{
    bitmap::DecodedBitmap,
    font::extract_font,
    HaloMap, ShaderSurfaceKind,
};
use pack_format::ui_pack::{
    UiCameraPoint, UiFontDesc, UiGlyph, UiMeshPart, UiPackHeader, UiSpriteDesc, UiSpriteId,
    UiVertex, UI_BLEND_ADDITIVE, UI_BLEND_ALPHA, UI_BLEND_OPAQUE, UI_FMT_RGB565, UI_FMT_RGBA4444,
    UI_FONT_CHAR_COUNT, UI_FONT_FIRST_CHAR, UI_MESH_RING, UI_MESH_SKY, UI_PACK_MAGIC,
    UI_PACK_VERSION,
};

pub struct CookedUiStats {
    pub pack_bytes: usize,
    pub font_count: usize,
    pub sprite_count: usize,
    pub scene_tex_count: usize,
    pub mesh_parts: usize,
    pub total_tris: usize,
    pub camera_count: usize,
}

fn align16(buf: &mut Vec<u8>) {
    while buf.len() % 16 != 0 {
        buf.push(0);
    }
}

fn write_raw<T: Copy>(buf: &mut Vec<u8>, val: &T) {
    let bytes = unsafe {
        core::slice::from_raw_parts((val as *const T) as *const u8, core::mem::size_of::<T>())
    };
    buf.extend_from_slice(bytes);
}


/// Crop a bitmap to its non-black (or non-transparent) bounding box with optional margin.
fn crop_bitmap_bounds(src: &DecodedBitmap, by_alpha: bool, margin: u32) -> DecodedBitmap {
    let mut min_x = src.width;
    let mut min_y = src.height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in 0..src.height {
        for x in 0..src.width {
            let o = ((y * src.width + x) * 4) as usize;
            let active = if by_alpha {
                src.rgba[o + 3] > 12
            } else {
                src.rgba[o] > 8 || src.rgba[o + 1] > 8 || src.rgba[o + 2] > 8
            };
            if active {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if min_x > max_x || min_y > max_y {
        return src.clone();
    }
    let x0 = min_x.saturating_sub(margin);
    let y0 = min_y.saturating_sub(margin);
    let x1 = (max_x + 1 + margin).min(src.width);
    let y1 = (max_y + 1 + margin).min(src.height);
    let cw = x1 - x0;
    let ch = y1 - y0;
    let mut rgba = vec![0u8; (cw * ch * 4) as usize];
    for y in 0..ch {
        let srow = (((y0 + y) * src.width + x0) * 4) as usize;
        let drow = ((y * cw) * 4) as usize;
        rgba[drow..drow + (cw * 4) as usize].copy_from_slice(&src.rgba[srow..srow + (cw * 4) as usize]);
    }
    DecodedBitmap { width: cw, height: ch, rgba }
}

/// Smooth area-box / bilinear resampler for crisp PSP UI & Ringworld textures.
fn resample_rgba(src: &DecodedBitmap, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let sw = src.width as f32;
    let sh = src.height as f32;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let mut out = vec![0u8; dw * dh * 4];
    let scale_x = sw / dst_w as f32;
    let scale_y = sh / dst_h as f32;

    for y in 0..dh {
        let sy0 = y as f32 * scale_y;
        let sy1 = ((y + 1) as f32 * scale_y).min(sh);
        let iy0 = (sy0.floor() as u32).min(src.height - 1);
        let iy1 = ((sy1.ceil() as u32).max(iy0 + 1)).min(src.height);
        for x in 0..dw {
            let sx0 = x as f32 * scale_x;
            let sx1 = ((x + 1) as f32 * scale_x).min(sw);
            let ix0 = (sx0.floor() as u32).min(src.width - 1);
            let ix1 = ((sx1.ceil() as u32).max(ix0 + 1)).min(src.width);

            let mut acc = [0.0f32; 4];
            let mut weight = 0.0f32;
            for py in iy0..iy1 {
                for px in ix0..ix1 {
                    let o = ((py * src.width + px) * 4) as usize;
                    acc[0] += src.rgba[o] as f32;
                    acc[1] += src.rgba[o + 1] as f32;
                    acc[2] += src.rgba[o + 2] as f32;
                    acc[3] += src.rgba[o + 3] as f32;
                    weight += 1.0;
                }
            }
            let inv = if weight > 0.0 { 1.0 / weight } else { 1.0 };
            let d = (y * dw + x) * 4;
            out[d] = (acc[0] * inv).round().clamp(0.0, 255.0) as u8;
            out[d + 1] = (acc[1] * inv).round().clamp(0.0, 255.0) as u8;
            out[d + 2] = (acc[2] * inv).round().clamp(0.0, 255.0) as u8;
            out[d + 3] = (acc[3] * inv).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// Convert RGBA8888 to PSP GE `Psm5650` (little-endian: R5 low, G6 mid, B5 high).
fn rgba_to_psm5650(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len() / 2);
    for px in rgba.chunks_exact(4) {
        let r = (px[0] as u16) >> 3;
        let g = (px[1] as u16) >> 2;
        let b = (px[2] as u16) >> 3;
        let v = r | (g << 5) | (b << 11);
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Convert RGBA8888 to PSP GE `Psm4444` (little-endian: R4, G4, B4, A4).
fn rgba_to_psm4444(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len() / 2);
    for px in rgba.chunks_exact(4) {
        let r = (px[0] as u16) >> 4;
        let g = (px[1] as u16) >> 4;
        let b = (px[2] as u16) >> 4;
        let a = (px[3] as u16) >> 4;
        let v = r | (g << 4) | (b << 8) | (a << 12);
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Pack a Bungie `font` tag into a 256x128 `Psm4444` white+alpha atlas + 95 ASCII glyph metrics.
fn cook_font_atlas(map: &HaloMap, font_path: &str) -> Option<(UiFontDesc, [UiGlyph; UI_FONT_CHAR_COUNT], Vec<u8>)> {
    let ef = extract_font(map, font_path)?;
    let atlas_w = 256usize;
    let atlas_h = 128usize;
    let mut atlas = vec![0u16; atlas_w * atlas_h];
    let mut glyphs = [UiGlyph::default(); UI_FONT_CHAR_COUNT];

    let mut cur_x = 1usize;
    let mut cur_y = 1usize;
    let mut row_h = 0usize;

    for code in UI_FONT_FIRST_CHAR..=(UI_FONT_FIRST_CHAR + UI_FONT_CHAR_COUNT as u8 - 1) {
        let slot = (code - UI_FONT_FIRST_CHAR) as usize;
        if let Some(g) = ef.glyphs.iter().find(|g| g.code == code as u16) {
            let bw = (g.width as usize).min(24);
            let bh = (g.height as usize).min(24);
            if cur_x + bw + 2 > atlas_w {
                cur_x = 1;
                cur_y += row_h + 2;
                row_h = 0;
            }
            if bw > 0 && bh > 0 && cur_y + bh < atlas_h {
                for y in 0..bh {
                    for x in 0..bw {
                        let a8 = g.alpha.get(y * g.width as usize + x).copied().unwrap_or(0);
                        let a4 = (a8 as u16) >> 4;
                        atlas[(cur_y + y) * atlas_w + (cur_x + x)] = if a4 > 0 {
                            0x0FFF | (a4 << 12)
                        } else {
                            0x0000
                        };
                    }
                }
                glyphs[slot] = UiGlyph {
                    u: cur_x as u16,
                    v: cur_y as u16,
                    w: bw as u8,
                    h: bh as u8,
                    ox: g.origin_x.clamp(-64, 64) as i8,
                    oy: g.origin_y.clamp(-64, 64) as i8,
                    advance: g.advance.clamp(1, 32) as i8,
                    _pad: [0; 3],
                };
                cur_x += bw + 2;
                row_h = row_h.max(bh);
            } else {
                glyphs[slot] = UiGlyph {
                    u: 0,
                    v: 0,
                    w: 0,
                    h: 0,
                    ox: 0,
                    oy: 0,
                    advance: g.advance.clamp(2, 24) as i8,
                    _pad: [0; 3],
                };
            }
        } else {
            glyphs[slot].advance = 6;
        }
    }

    let mut pix_bytes = Vec::with_capacity(atlas.len() * 2);
    for px in atlas {
        pix_bytes.extend_from_slice(&px.to_le_bytes());
    }
    let line_h = (ef.ascent + ef.descent + ef.leading_height).max(10);
    let desc = UiFontDesc {
        atlas_width: atlas_w as u16,
        atlas_height: atlas_h as u16,
        ascent: ef.ascent,
        descent: ef.descent,
        line_height: line_h,
        _pad: 0,
        glyphs_off: 0,
        pixels_off: 0,
        pixels_len: pix_bytes.len() as u32,
    };
    Some((desc, glyphs, pix_bytes))
}

pub fn cook_ui_pack(map: &HaloMap) -> Result<(Vec<u8>, CookedUiStats), String> {
    let mut hdr = UiPackHeader {
        magic: UI_PACK_MAGIC,
        version: UI_PACK_VERSION,
        ..Default::default()
    };

    // Reserve header bytes at offset 0 (patched at the end)
    let mut out = vec![0u8; core::mem::size_of::<UiPackHeader>()];
    align16(&mut out);

    // 1. Bungie UI Fonts: [0] = ui\large_ui, [1] = ui\small_ui
    let font_paths = ["ui\\large_ui", "ui\\small_ui"];
    let mut font_count = 0usize;
    for (fi, fpath) in font_paths.iter().enumerate() {
        if let Some((mut desc, glyphs, pix_bytes)) = cook_font_atlas(map, fpath) {
            align16(&mut out);
            desc.glyphs_off = out.len() as u32;
            for g in &glyphs {
                write_raw(&mut out, g);
            }
            align16(&mut out);
            desc.pixels_off = out.len() as u32;
            out.extend_from_slice(&pix_bytes);
            hdr.fonts[fi] = desc;
            font_count += 1;
        }
    }

    // 2. Authentic 2D UI Bitmaps
    struct SpriteJob {
        id: UiSpriteId,
        path: &'static str,
        sub: usize,
        dst_w: u32,
        dst_h: u32,
        fmt: u16,
    }
    let jobs = [
        SpriteJob {
            id: UiSpriteId::HaloLogo,
            path: "ui\\shell\\main_menu\\halo_logo",
            sub: 0,
            dst_w: 512,
            dst_h: 128,
            fmt: UI_FMT_RGBA4444,
        },
        SpriteJob {
            id: UiSpriteId::DifficultyEasy,
            path: "ui\\shell\\main_menu\\difficulty_select\\difficulty_options",
            sub: 0,
            dst_w: 128,
            dst_h: 128,
            fmt: UI_FMT_RGBA4444,
        },
        SpriteJob {
            id: UiSpriteId::DifficultyNormal,
            path: "ui\\shell\\main_menu\\difficulty_select\\difficulty_options",
            sub: 1,
            dst_w: 128,
            dst_h: 128,
            fmt: UI_FMT_RGBA4444,
        },
        SpriteJob {
            id: UiSpriteId::DifficultyHeroic,
            path: "ui\\shell\\main_menu\\difficulty_select\\difficulty_options",
            sub: 2,
            dst_w: 128,
            dst_h: 128,
            fmt: UI_FMT_RGBA4444,
        },
        SpriteJob {
            id: UiSpriteId::DifficultyLegendary,
            path: "ui\\shell\\main_menu\\difficulty_select\\difficulty_options",
            sub: 3,
            dst_w: 128,
            dst_h: 128,
            fmt: UI_FMT_RGBA4444,
        },
        SpriteJob { id: UiSpriteId::MissionThumb0, path: "ui\\shell\\bitmaps\\sp_levels", sub: 0, dst_w: 128, dst_h: 64, fmt: UI_FMT_RGB565 },
        SpriteJob { id: UiSpriteId::MissionThumb1, path: "ui\\shell\\bitmaps\\sp_levels", sub: 1, dst_w: 128, dst_h: 64, fmt: UI_FMT_RGB565 },
        SpriteJob { id: UiSpriteId::MissionThumb2, path: "ui\\shell\\bitmaps\\sp_levels", sub: 2, dst_w: 128, dst_h: 64, fmt: UI_FMT_RGB565 },
        SpriteJob { id: UiSpriteId::MissionThumb3, path: "ui\\shell\\bitmaps\\sp_levels", sub: 3, dst_w: 128, dst_h: 64, fmt: UI_FMT_RGB565 },
        SpriteJob { id: UiSpriteId::MissionThumb4, path: "ui\\shell\\bitmaps\\sp_levels", sub: 4, dst_w: 128, dst_h: 64, fmt: UI_FMT_RGB565 },
        SpriteJob { id: UiSpriteId::MissionThumb5, path: "ui\\shell\\bitmaps\\sp_levels", sub: 5, dst_w: 128, dst_h: 64, fmt: UI_FMT_RGB565 },
        SpriteJob { id: UiSpriteId::MissionThumb6, path: "ui\\shell\\bitmaps\\sp_levels", sub: 6, dst_w: 128, dst_h: 64, fmt: UI_FMT_RGB565 },
        SpriteJob { id: UiSpriteId::MissionThumb7, path: "ui\\shell\\bitmaps\\sp_levels", sub: 7, dst_w: 128, dst_h: 64, fmt: UI_FMT_RGB565 },
        SpriteJob { id: UiSpriteId::MissionThumb8, path: "ui\\shell\\bitmaps\\sp_levels", sub: 8, dst_w: 128, dst_h: 64, fmt: UI_FMT_RGB565 },
        SpriteJob { id: UiSpriteId::MissionThumb9, path: "ui\\shell\\bitmaps\\sp_levels", sub: 9, dst_w: 128, dst_h: 64, fmt: UI_FMT_RGB565 },
        SpriteJob {
            id: UiSpriteId::ListField,
            path: "ui\\shell\\bitmaps\\list_field",
            sub: 0,
            dst_w: 128,
            dst_h: 128,
            fmt: UI_FMT_RGBA4444,
        },
        SpriteJob {
            id: UiSpriteId::ListItemBkd,
            path: "ui\\shell\\bitmaps\\list_item_bkd",
            sub: 1,
            dst_w: 128,
            dst_h: 32,
            fmt: UI_FMT_RGBA4444,
        },
        // Authentic Bungie Xbox Halo CE multiplayer map preview bitmaps (`mp_map_grafix`, ~140x114 cropped)
        SpriteJob {
            id: UiSpriteId::MpThumbBloodGulch,
            path: "ui\\shell\\bitmaps\\mp_map_grafix",
            sub: 9,
            dst_w: 128,
            dst_h: 128,
            fmt: UI_FMT_RGB565,
        },
        SpriteJob {
            id: UiSpriteId::MpThumbBattleCreek,
            path: "ui\\shell\\bitmaps\\mp_map_grafix",
            sub: 0,
            dst_w: 128,
            dst_h: 128,
            fmt: UI_FMT_RGB565,
        },
        SpriteJob {
            id: UiSpriteId::MpThumbHangEmHigh,
            path: "ui\\shell\\bitmaps\\mp_map_grafix",
            sub: 5,
            dst_w: 128,
            dst_h: 128,
            fmt: UI_FMT_RGB565,
        },
        SpriteJob {
            id: UiSpriteId::MpThumbChillOut,
            path: "ui\\shell\\bitmaps\\mp_map_grafix",
            sub: 6,
            dst_w: 128,
            dst_h: 128,
            fmt: UI_FMT_RGB565,
        },
        SpriteJob {
            id: UiSpriteId::MpThumbWizard,
            path: "ui\\shell\\bitmaps\\mp_map_grafix",
            sub: 10,
            dst_w: 128,
            dst_h: 128,
            fmt: UI_FMT_RGB565,
        },
        SpriteJob {
            id: UiSpriteId::MpThumbDamnation,
            path: "ui\\shell\\bitmaps\\mp_map_grafix",
            sub: 2,
            dst_w: 128,
            dst_h: 128,
            fmt: UI_FMT_RGB565,
        },
        SpriteJob {
            id: UiSpriteId::MpThumbSidewinder,
            path: "ui\\shell\\bitmaps\\mp_map_grafix",
            sub: 1,
            dst_w: 128,
            dst_h: 128,
            fmt: UI_FMT_RGB565,
        },
    ];

    let mut sprite_descs: Vec<UiSpriteDesc> = Vec::new();
    for job in &jobs {
        let Some(raw_bm) = map.decode_bitmap_by_path(job.path, job.sub) else {
            continue;
        };
        let bm = match job.id {
            UiSpriteId::HaloLogo => crop_bitmap_bounds(&raw_bm, true, 6),
            UiSpriteId::ListItemBkd => crop_bitmap_bounds(&raw_bm, true, 0),
            UiSpriteId::MissionThumb0
            | UiSpriteId::MissionThumb1
            | UiSpriteId::MissionThumb2
            | UiSpriteId::MissionThumb3
            | UiSpriteId::MissionThumb4
            | UiSpriteId::MissionThumb5
            | UiSpriteId::MissionThumb6
            | UiSpriteId::MissionThumb7
            | UiSpriteId::MissionThumb8
            | UiSpriteId::MissionThumb9
            | UiSpriteId::MpThumbBloodGulch
            | UiSpriteId::MpThumbBattleCreek
            | UiSpriteId::MpThumbHangEmHigh
            | UiSpriteId::MpThumbChillOut
            | UiSpriteId::MpThumbWizard
            | UiSpriteId::MpThumbDamnation
            | UiSpriteId::MpThumbSidewinder => crop_bitmap_bounds(&raw_bm, false, 0),
            _ => raw_bm,
        };
        let rgba = resample_rgba(&bm, job.dst_w, job.dst_h);
        let raw = if job.fmt == UI_FMT_RGB565 {
            rgba_to_psm5650(&rgba)
        } else {
            rgba_to_psm4444(&rgba)
        };
        align16(&mut out);
        let off = out.len() as u32;
        out.extend_from_slice(&raw);
        sprite_descs.push(UiSpriteDesc {
            id: job.id as u16,
            fmt: job.fmt,
            width: job.dst_w as u16,
            height: job.dst_h as u16,
            orig_width: bm.width as u16,
            orig_height: bm.height as u16,
            data_off: off,
            data_len: raw.len() as u32,
        });
    }
    align16(&mut out);
    hdr.sprites_count = sprite_descs.len() as u32;
    hdr.sprites_off = out.len() as u32;
    for sd in &sprite_descs {
        write_raw(&mut out, sd);
    }

    // 3. Live 3D Halo Ringworld (`scenery\halo\halo`) + Space Sky (`sky\sky_ui\sky_ui`)
    let mut scene_tex_descs: Vec<UiSpriteDesc> = Vec::new();
    let mut mesh_parts: Vec<UiMeshPart> = Vec::new();
    let mut total_tris = 0usize;

    let mut push_scene_model = |model_path: &str, kind: u8| {
        let Some(model) = map.extract_model(model_path) else {
            return;
        };
        // Cook one PSP texture per shader in this model
        let base_tex_idx = scene_tex_descs.len();
        let mut shader_tex: Vec<Option<u16>> = Vec::with_capacity(model.shaders.len());
        let mut shader_blend: Vec<u8> = Vec::with_capacity(model.shaders.len());

        for (si, sh) in model.shaders.iter().enumerate() {
            let low = sh.path.to_ascii_lowercase();
            // Pick crisp, PSP-friendly target dimensions per shader
            let (tw, th, fmt, blend) = if low.contains("inner ring shadow") {
                (256u32, 16u32, UI_FMT_RGBA4444, UI_BLEND_ALPHA)
            } else if low.contains("inner ring") {
                (512u32, 64u32, UI_FMT_RGB565, UI_BLEND_OPAQUE)
            } else if low.contains("outer ring") {
                (256u32, 128u32, UI_FMT_RGB565, UI_BLEND_OPAQUE)
            } else if low.contains("threshold") {
                (128u32, 128u32, UI_FMT_RGBA4444, UI_BLEND_ALPHA)
            } else if low.contains("basis") {
                (64u32, 64u32, UI_FMT_RGBA4444, UI_BLEND_ALPHA)
            } else if low.contains("galaxy") {
                (128u32, 128u32, UI_FMT_RGBA4444, UI_BLEND_ADDITIVE)
            } else if low.contains("space") {
                (128u32, 128u32, UI_FMT_RGB565, UI_BLEND_OPAQUE)
            } else {
                let bl = match sh.surface_kind {
                    ShaderSurfaceKind::Additive => UI_BLEND_ADDITIVE,
                    ShaderSurfaceKind::AlphaBlend => UI_BLEND_ALPHA,
                    _ => UI_BLEND_OPAQUE,
                };
                (
                    128u32,
                    128u32,
                    if bl == UI_BLEND_OPAQUE { UI_FMT_RGB565 } else { UI_FMT_RGBA4444 },
                    bl,
                )
            };
            shader_blend.push(blend);

            // For `sky\sky_x10\shaders\space`, prefer `sky\space\bitmaps\stars` so deep space has crisp stars
            let bm_opt = if low.contains("space") {
                map.decode_bitmap_by_path("sky\\space\\bitmaps\\stars", 0)
                    .or_else(|| sh.bitmap.clone())
            } else {
                sh.bitmap.clone()
            };

            if let Some(bm) = bm_opt {
                let mut rgba = resample_rgba(&bm, tw, th);
                // Space starfield: tint slightly deep cosmic blue-black so stars pop against void
                if low.contains("space") {
                    for px in rgba.chunks_exact_mut(4) {
                        let l = px[0] as u16;
                        px[0] = ((l * 220) / 255).min(255) as u8;
                        px[1] = ((l * 235) / 255).min(255) as u8;
                        px[2] = (l + 8).min(255) as u8;
                        px[3] = 255;
                    }
                } else if low.contains("inner ring shadow") {
                    // Xbox uses multiplicative darken; convert bright->transparent, dark->translucent eclipse shadow!
                    for px in rgba.chunks_exact_mut(4) {
                        let luma = ((px[0] as u16 + px[1] as u16 + px[2] as u16) / 3) as u8;
                        px[0] = 4;
                        px[1] = 8;
                        px[2] = 18;
                        px[3] = ((255u16.saturating_sub(luma as u16) * 200) / 255) as u8;
                    }
                }
                let raw = if fmt == UI_FMT_RGB565 {
                    rgba_to_psm5650(&rgba)
                } else {
                    rgba_to_psm4444(&rgba)
                };
                align16(&mut out);
                let off = out.len() as u32;
                out.extend_from_slice(&raw);
                let tidx = (base_tex_idx + si) as u16;
                scene_tex_descs.push(UiSpriteDesc {
                    id: tidx,
                    fmt,
                    width: tw as u16,
                    height: th as u16,
                    orig_width: bm.width as u16,
                    orig_height: bm.height as u16,
                    data_off: off,
                    data_len: raw.len() as u32,
                });
                shader_tex.push(Some(scene_tex_descs.len() as u16 - 1));
            } else {
                shader_tex.push(None);
            }
        }

        // Group triangles by shader index
        for si in 0..model.shaders.len() {
            let Some(tex_idx) = shader_tex[si] else {
                continue;
            };
            let mut verts: Vec<UiVertex> = Vec::new();
            for tri in &model.triangles {
                if tri.shader_index != si {
                    continue;
                }
                for v in &tri.verts {
                    // Subtle warm sunlight / rim tint on Halo Ringworld for depth
                    let col = if kind == UI_MESH_RING {
                        0xFFFF_FFFFu32
                    } else {
                        0xFFFF_FFFFu32
                    };
                    verts.push(UiVertex {
                        u: v.uv[0],
                        v: v.uv[1],
                        color: col,
                        x: v.pos[0],
                        y: v.pos[1],
                        z: v.pos[2],
                    });
                }
            }
            if verts.is_empty() {
                continue;
            }
            total_tris += verts.len() / 3;
            align16(&mut out);
            let voff = out.len() as u32;
            for v in &verts {
                write_raw(&mut out, v);
            }
            mesh_parts.push(UiMeshPart {
                kind,
                blend: shader_blend[si],
                tex_index: tex_idx,
                vert_off: voff,
                vert_count: verts.len() as u32,
            });
        }
    };

    push_scene_model("sky\\sky_ui\\sky_ui", UI_MESH_SKY);
    push_scene_model("scenery\\halo\\halo", UI_MESH_RING);

    align16(&mut out);
    hdr.scene_tex_count = scene_tex_descs.len() as u32;
    hdr.scene_tex_off = out.len() as u32;
    for td in &scene_tex_descs {
        write_raw(&mut out, td);
    }

    align16(&mut out);
    hdr.meshes_count = mesh_parts.len() as u32;
    hdr.meshes_off = out.len() as u32;
    for mp in &mesh_parts {
        write_raw(&mut out, mp);
    }

    // 4. Ringworld scenery placement & cutscene flyby cameras from `ui.map` scnr
    let scens = map.extract_scenery_placements();
    if let Some((_, pos, ypr)) = scens.iter().find(|(p, _, _)| p.to_ascii_lowercase().contains("halo")) {
        hdr.ring_pos = *pos;
        hdr.ring_ypr = *ypr;
    } else {
        hdr.ring_pos = [12.3, -1.8, 15.5];
        hdr.ring_ypr = [-0.419, 0.0, -0.175];
    }

    let cams = map.extract_cutscene_cameras();
    let mut ui_cams: Vec<UiCameraPoint> = Vec::new();
    for (_name, pos, ypr, fov) in &cams {
        ui_cams.push(UiCameraPoint {
            pos: *pos,
            ypr: *ypr,
            fov: if *fov > 0.2 && *fov < 2.5 { *fov } else { 1.222 },
        });
    }
    align16(&mut out);
    hdr.cameras_count = ui_cams.len() as u32;
    hdr.cameras_off = out.len() as u32;
    for c in &ui_cams {
        write_raw(&mut out, c);
    }

    // Patch final header at offset 0
    let hdr_bytes = unsafe {
        core::slice::from_raw_parts(
            (&hdr as *const UiPackHeader) as *const u8,
            core::mem::size_of::<UiPackHeader>(),
        )
    };
    out[..hdr_bytes.len()].copy_from_slice(hdr_bytes);

    Ok((
        out.clone(),
        CookedUiStats {
            pack_bytes: out.len(),
            font_count,
            sprite_count: sprite_descs.len(),
            scene_tex_count: scene_tex_descs.len(),
            mesh_parts: mesh_parts.len(),
            total_tris,
            camera_count: ui_cams.len(),
        },
    ))
}
