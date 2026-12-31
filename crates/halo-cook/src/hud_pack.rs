//! Cooks authentic Bungie Xbox Halo CE HUD bitmaps from a retail campaign `.map` (e.g. `a10.map`)
//! into ONE compact `512x256` `Psm4444` atlas (`packs/ui/hud.hpak`, ~257 KB) for Phase 10B.
//!
//! Shared across all 10 campaign missions (`a10`..`d40`): renders the entire authentic Halo CE
//! visor HUD in ~1-2 PSP GE texture binds with zero runtime allocations.

use halo_tags::{bitmap::DecodedBitmap, HaloMap};
use pack_format::hud_pack::{
    HudPackHeader, HudRect, HudSpriteId, HUD_PACK_MAGIC, HUD_PACK_VERSION,
};

pub struct CookedHudStats {
    pub pack_bytes: usize,
    pub sprite_count: usize,
    pub atlas_width: u16,
    pub atlas_height: u16,
    pub atlas_used_rows: u16,
}

#[derive(Clone, Copy)]
enum AlphaMode {
    /// Keep original RGBA (good for outlines with dark interior + bright border, blips).
    PreserveRgba,
    /// Set RGB = 255 and use source Alpha as crisp mask (ideal for Bungie `A8Y8` meters & `AY8` icons/reticles).
    PureWhiteAlpha,
    /// Convert grayscale luminance into alpha (`RGB=255, A=luma`) for additive/glow rings like `hud_sweeper`.
    LumaToAlpha,
    /// Bungie `A8Y8` holographic weapon pickup icon (`hud_msg_icons`): preserves shaded core + bright rim under 4-bit Psm4444.
    HoloIcon,
}

fn crop_rect(src: &DecodedBitmap, x0: u32, y0: u32, x1: u32, y1: u32) -> DecodedBitmap {
    let x0 = x0.min(src.width);
    let y0 = y0.min(src.height);
    let x1 = x1.min(src.width).max(x0);
    let y1 = y1.min(src.height).max(y0);
    let cw = x1 - x0;
    let ch = y1 - y0;
    let mut rgba = vec![0u8; (cw * ch * 4) as usize];
    for y in 0..ch {
        let s = (((y0 + y) * src.width + x0) * 4) as usize;
        let d = ((y * cw) * 4) as usize;
        rgba[d..d + (cw * 4) as usize].copy_from_slice(&src.rgba[s..s + (cw * 4) as usize]);
    }
    DecodedBitmap { width: cw, height: ch, rgba }
}

fn crop_alpha_tight(src: &DecodedBitmap, margin: u32) -> DecodedBitmap {
    let mut min_x = src.width;
    let mut min_y = src.height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in 0..src.height {
        for x in 0..src.width {
            let o = ((y * src.width + x) * 4) as usize;
            if src.rgba[o + 3] > 6 || src.rgba[o] > 8 {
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
    crop_rect(
        src,
        min_x.saturating_sub(margin),
        min_y.saturating_sub(margin),
        (max_x + 1 + margin).min(src.width),
        (max_y + 1 + margin).min(src.height),
    )
}

fn downsample_rgba(src: &DecodedBitmap, dst_w: u32, dst_h: u32) -> DecodedBitmap {
    if src.width == dst_w && src.height == dst_h {
        return src.clone();
    }
    let sw = src.width as f32;
    let sh = src.height as f32;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let mut out = vec![0u8; dw * dh * 4];
    let sx_scale = sw / dst_w as f32;
    let sy_scale = sh / dst_h as f32;
    for y in 0..dh {
        let iy0 = ((y as f32 * sy_scale).floor() as u32).min(src.height - 1);
        let iy1 = (((y + 1) as f32 * sy_scale).ceil() as u32).max(iy0 + 1).min(src.height);
        for x in 0..dw {
            let ix0 = ((x as f32 * sx_scale).floor() as u32).min(src.width - 1);
            let ix1 = (((x + 1) as f32 * sx_scale).ceil() as u32).max(ix0 + 1).min(src.width);
            let mut acc = [0.0f32; 4];
            let mut n = 0.0f32;
            for py in iy0..iy1 {
                for px in ix0..ix1 {
                    let o = ((py * src.width + px) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += src.rgba[o + c] as f32;
                    }
                    n += 1.0;
                }
            }
            let inv = if n > 0.0 { 1.0 / n } else { 1.0 };
            let d = (y * dw + x) * 4;
            for c in 0..4 {
                out[d + c] = (acc[c] * inv).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    DecodedBitmap { width: dst_w, height: dst_h, rgba: out }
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


/// Generate crisp 1:1 `56x28` rounded slanted `\` parallelogram background & 1px outline matching
/// Halo CE's top-right multiplayer gametype indicator box beside the curved Shield & Health bar.
fn build_mp_badge_frame() -> (DecodedBitmap, DecodedBitmap) {
    let w = 56u32;
    let h = 28u32;
    let mut bg = vec![0u8; (w * h * 4) as usize];
    let mut out = vec![0u8; (w * h * 4) as usize];
    let k = 0.45f32;
    let cx = (w as f32 - 1.0) * 0.5;
    let cy = (h as f32 - 1.0) * 0.5;
    let half_w = 20.0f32;
    let half_h = 12.2f32;
    let rad = 2.6f32;
    let inv_n = 1.0f32 / (1.0 + k * k).sqrt();
    for y in 0..h {
        let dy = y as f32 - cy;
        for x in 0..w {
            let sx = x as f32 - (cx + k * dy);
            let dx_perp = (sx.abs() - (half_w - rad)) * inv_n;
            let dy_perp = dy.abs() - (half_h - rad);
            let sd = if dx_perp > 0.0 && dy_perp > 0.0 {
                (dx_perp * dx_perp + dy_perp * dy_perp).sqrt() - rad
            } else {
                dx_perp.max(dy_perp) - rad
            };
            let o = ((y * w + x) * 4) as usize;
            let a_bg = ((-sd).clamp(0.0, 1.0) * 255.0).round() as u8;
            bg[o] = 255;
            bg[o + 1] = 255;
            bg[o + 2] = 255;
            bg[o + 3] = a_bg;
            let d_ring = (sd + 0.15).abs();
            let a_out = (((0.98 - d_ring) / 0.72).clamp(0.0, 1.0) * 255.0).round() as u8;
            out[o] = 255;
            out[o + 1] = 255;
            out[o + 2] = 255;
            out[o + 3] = a_out;
        }
    }
    (
        DecodedBitmap { width: w, height: h, rgba: bg },
        DecodedBitmap { width: w, height: h, rgba: out },
    )
}

/// Extract a crisp alpha-masked gametype silhouette from Bungie's retail `ui.map`
/// `ui\shell\bitmaps\game_type_grafix` (`sub 0=CTF, 1=KOTH, 2=Slayer, 3=Oddball, 4=Race`).
fn extract_gtg_icon(src: &DecodedBitmap, sub_idx: usize) -> Option<DecodedBitmap> {
    let w = src.width.min(140);
    let h = src.height.min(114);
    if w < 32 || h < 32 {
        return None;
    }
    let mut mask = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let bg_b = 40.0f32 + (y as f32 / (h.saturating_sub(1).max(1) as f32)) * 70.0;
        for x in 0..w {
            let so = ((y * src.width + x) * 4) as usize;
            let b = src.rgba[so + 2] as f32;
            let a = src.rgba[so + 3];
            if a < 16 {
                continue;
            }
            let alpha = match sub_idx {
                // Oddball (3) & Race (4): extract bright cyan skull / lightning bolt + subtle ring/diamond
                3 | 4 => {
                    if b > bg_b + 40.0 {
                        (((b - (bg_b + 25.0)) / 75.0) * 255.0).clamp(0.0, 255.0) as u8
                    } else {
                        0
                    }
                }
                // Slayer (2): solid black Spartan silhouette + outer rim, leaving the chest bullseye
                // ring semi-translucent so the iconic target ring stands out clearly in team color!
                2 => {
                    let in_chest = (58..=82).contains(&x) && (22..=44).contains(&y);
                    if b < 32.0 {
                        (((32.0 - b) / 24.0) * 255.0).clamp(0.0, 255.0) as u8
                    } else if !in_chest && b > bg_b + 65.0 {
                        (((b - (bg_b + 55.0)) / 80.0) * 220.0).clamp(0.0, 220.0) as u8
                    } else if in_chest && b > bg_b + 65.0 {
                        45
                    } else {
                        0
                    }
                }
                // CTF (0) & KOTH (1): solid black body + bright cyan flagpole/crown prongs
                _ => {
                    if b < 32.0 {
                        (((32.0 - b) / 24.0) * 255.0).clamp(0.0, 255.0) as u8
                    } else if b > bg_b + 55.0 {
                        (((b - (bg_b + 45.0)) / 75.0) * 255.0).clamp(0.0, 255.0) as u8
                    } else {
                        0
                    }
                }
            };
            if alpha > 0 {
                let doff = ((y * w + x) * 4) as usize;
                mask[doff] = 255;
                mask[doff + 1] = 255;
                mask[doff + 2] = 255;
                mask[doff + 3] = alpha;
            }
        }
    }
    let cropped = crop_alpha_tight(&DecodedBitmap { width: w, height: h, rgba: mask }, 1);
    let th = if sub_idx == 2 { 24u32 } else { 22u32 };
    let tw = if sub_idx == 2 {
        14u32
    } else {
        (((cropped.width as f32) * (th as f32) / (cropped.height.max(1) as f32)).round() as u32)
            .clamp(12, 32)
    };
    Some(downsample_rgba(&cropped, tw, th))
}

/// Convert Bungie's retail `scenery\hilltop\bitmaps\hilltop` (`256x256` DXT3/5) into a crisp
/// `64x48` alpha-cutout hologram sprite for 3D King of the Hill perimeter rendering.
/// Preserves the exact tall notched Forerunner shield + shorter asymmetric chevron + dark recessed
/// panel grooves while clearing exterior black pixels to `alpha = 0` and normalizing face luminance
/// so PSP GE `Modulate` tints cleanly into Halo CE gold (or green/red control states).
fn extract_hilltop_sprite(src: &DecodedBitmap) -> DecodedBitmap {
    // Bungie `game_engine_king.c:309` maps `v = 0.2..1.0`; crop top empty margin (`y = 64..256`).
    let y0 = (src.height / 4).min(src.height.saturating_sub(1));
    let cropped = crop_rect(src, 0, y0, src.width, src.height);
    let w = cropped.width as usize;
    let h = cropped.height as usize;

    // Flood-fill pure-black exterior (`max(r,g,b) <= 6`) from top/left/right borders so internal
    // recessed dark grooves between the outer frame and inner core stay visible (just like Halo CE!).
    let mut is_ext = vec![false; w * h];
    let mut queue: Vec<usize> = Vec::with_capacity(w * 2 + h * 2);
    let is_bg_px = |idx: usize| -> bool {
        let o = idx * 4;
        let m = cropped.rgba[o].max(cropped.rgba[o + 1]).max(cropped.rgba[o + 2]);
        m <= 8
    };
    for x in 0..w {
        let top = x;
        if is_bg_px(top) && !is_ext[top] {
            is_ext[top] = true;
            queue.push(top);
        }
    }
    for y in 0..h {
        for x in [0usize, w.saturating_sub(1)] {
            let idx = y * w + x;
            if is_bg_px(idx) && !is_ext[idx] {
                is_ext[idx] = true;
                queue.push(idx);
            }
        }
    }
    // Also seed bottom edge black pixels so space between the two pylons & under legs is transparent!
    if h > 0 {
        for x in 0..w {
            let bot = (h - 1) * w + x;
            if is_bg_px(bot) && !is_ext[bot] {
                is_ext[bot] = true;
                queue.push(bot);
            }
        }
    }
    let mut head = 0usize;
    while head < queue.len() {
        let cur = queue[head];
        head += 1;
        let cx = cur % w;
        let cy = cur / w;
        let nbrs = [
            if cx > 0 { Some(cur - 1) } else { None },
            if cx + 1 < w { Some(cur + 1) } else { None },
            if cy > 0 { Some(cur - w) } else { None },
            if cy + 1 < h { Some(cur + w) } else { None },
        ];
        for n in nbrs.into_iter().flatten() {
            if !is_ext[n] && is_bg_px(n) {
                is_ext[n] = true;
                queue.push(n);
            }
        }
    }

    let mut out = vec![0u8; w * h * 4];
    for i in 0..(w * h) {
        if is_ext[i] {
            continue;
        }
        let o = i * 4;
        let (r, g, b, a) = (cropped.rgba[o], cropped.rgba[o + 1], cropped.rgba[o + 2], cropped.rgba[o + 3]);
        let peak = r.max(g).max(b) as f32;
        if peak <= 8.0 {
            // Interior recessed panel groove: dark translucent slate-bronze matching Halo CE!
            out[o] = 92;
            out[o + 1] = 86;
            out[o + 2] = 74;
            out[o + 3] = 175;
        } else {
            // Normalize Bungie's dark bronze (`#603800`..`#A06010`) + specular alpha highlights into
            // luminous warm-white (`185..255`) so PSP vertex tint reproduces Halo CE sunlit gold!
            let spec = (a as f32) * 0.20;
            let lum = ((peak * 2.25) + spec).clamp(170.0, 255.0);
            let rr = lum.min(255.0) as u8;
            let gg = (lum * 0.96).min(255.0) as u8;
            let bb = (lum * 0.86).min(255.0) as u8;
            let aa = (195.0 + (peak / 140.0).clamp(0.0, 1.0) * 55.0).min(250.0) as u8;
            out[o] = rr;
            out[o + 1] = gg;
            out[o + 2] = bb;
            out[o + 3] = aa;
        }
    }
    downsample_rgba(&DecodedBitmap { width: cropped.width, height: cropped.height, rgba: out }, 128, 96)
}

/// Cook `packs/ui/hud.hpak` from `a10.map` (or any campaign/MP map containing standard `ui\hud` tags).
pub fn cook_hud_pack(map: &HaloMap) -> Result<(Vec<u8>, CookedHudStats, Vec<u8>), String> {
    cook_hud_pack_with_extras(map, None, None)
}

/// Cook `packs/ui/hud.hpak`, optionally also reading `ui.map`'s `ui\shell\bitmaps\game_type_grafix`
/// to pack all 5 authentic Bungie multiplayer gametype HUD icons (Slayer, CTF, KOTH, Oddball, Race).
pub fn cook_hud_pack_with_ui(map: &HaloMap, ui_map: Option<&HaloMap>) -> Result<(Vec<u8>, CookedHudStats, Vec<u8>), String> {
    cook_hud_pack_with_extras(map, ui_map, None)
}

/// Cook `packs/ui/hud.hpak` with optional sibling `ui.map` (gametype icons) and MP map
/// (`scenery\hilltop\bitmaps\hilltop` for authentic 3D King of the Hill Forerunner markers).
pub fn cook_hud_pack_with_extras(
    map: &HaloMap,
    ui_map: Option<&HaloMap>,
    mp_map: Option<&HaloMap>,
) -> Result<(Vec<u8>, CookedHudStats, Vec<u8>), String> {
    let atlas_w = 512usize;
    let atlas_h = 256usize;
    let mut atlas_rgba = vec![0u8; atlas_w * atlas_h * 4];
    let mut atlas_4444 = vec![0u16; atlas_w * atlas_h];

    // Collect `(id, bitmap, alpha_mode)`
    let mut items: Vec<(HudSpriteId, DecodedBitmap, AlphaMode)> = Vec::new();
    let push_full = |items: &mut Vec<(HudSpriteId, DecodedBitmap, AlphaMode)>, id: HudSpriteId, path: &str, sub: usize, tight: bool, resize: Option<(u32, u32)>, mode: AlphaMode| {
        if let Some(mut bm) = map.decode_bitmap_by_path(path, sub) {
            if tight {
                bm = crop_alpha_tight(&bm, 1);
            }
            if let Some((w, h)) = resize {
                bm = downsample_rgba(&bm, w, h);
            }
            items.push((id, bm, mode));
        }
    };
    let push_rect = |items: &mut Vec<(HudSpriteId, DecodedBitmap, AlphaMode)>, id: HudSpriteId, path: &str, sub: usize, rect: (u32, u32, u32, u32), resize: Option<(u32, u32)>, mode: AlphaMode| {
        if let Some(bm) = map.decode_bitmap_by_path(path, sub) {
            let mut c = crop_rect(&bm, rect.0, rect.1, rect.2, rect.3);
            if let Some((w, h)) = resize {
                c = downsample_rgba(&c, w, h);
            }
            items.push((id, c, mode));
        }
    };

    // 1. Top-right Shield & Health Visor (exact Bungie coordinates from `hud_unit_backgrounds` & `hud_unit_meters`)
    push_rect(&mut items, HudSpriteId::ShieldOutline, "ui\\hud\\bitmaps\\combined\\hud_unit_backgrounds", 0, (0, 0, 122, 31), None, AlphaMode::PureWhiteAlpha);
    push_rect(&mut items, HudSpriteId::ShieldFill, "ui\\hud\\bitmaps\\combined\\hud_unit_meters", 0, (0, 34, 122, 65), None, AlphaMode::PureWhiteAlpha);
    // 8 slanted health segments (`seq[2]` = (88,65)..(176,79) in `hud_unit_meters`)
    push_rect(&mut items, HudSpriteId::HealthFill, "ui\\hud\\bitmaps\\combined\\hud_unit_meters", 0, (88, 65, 176, 79), None, AlphaMode::PureWhiteAlpha);
    push_full(&mut items, HudSpriteId::HealthCross, "ui\\hud\\bitmaps\\combined\\hud_unit_backgrounds", 2, true, None, AlphaMode::PureWhiteAlpha);

    // 2. Top-left Weapon, Ammo & Grenade Visor
    push_full(&mut items, HudSpriteId::WeaponBg, "ui\\hud\\bitmaps\\combined\\hud_weapon_backgrounds", 1, true, None, AlphaMode::PureWhiteAlpha);
    push_full(&mut items, HudSpriteId::WeaponOutline, "ui\\hud\\bitmaps\\combined\\hud_ammo_outlines", 2, true, None, AlphaMode::PreserveRgba);
    push_full(&mut items, HudSpriteId::GrenadeBg, "ui\\hud\\bitmaps\\combined\\hud_weapon_backgrounds", 0, true, None, AlphaMode::PureWhiteAlpha);
    push_full(&mut items, HudSpriteId::GrenadeOutline, "ui\\hud\\bitmaps\\combined\\hud_ammo_outlines", 3, true, None, AlphaMode::PreserveRgba);
    push_full(&mut items, HudSpriteId::IconBullet, "ui\\hud\\bitmaps\\combined\\hud_ammo_type_icons", 0, true, None, AlphaMode::PureWhiteAlpha);
    push_full(&mut items, HudSpriteId::IconPlasma, "ui\\hud\\bitmaps\\combined\\hud_ammo_type_icons", 1, true, None, AlphaMode::PureWhiteAlpha);
    push_full(&mut items, HudSpriteId::IconFragGrenade, "ui\\hud\\bitmaps\\combined\\hud_ammo_type_icons", 2, true, None, AlphaMode::PureWhiteAlpha);
    push_full(&mut items, HudSpriteId::IconPlasmaGrenade, "ui\\hud\\bitmaps\\combined\\hud_ammo_type_icons", 3, true, None, AlphaMode::PureWhiteAlpha);
    // Individual Bungie bullet rows & plasma bar from `hud_ammo_meters`
    push_rect(&mut items, HudSpriteId::MeterArBullets, "ui\\hud\\bitmaps\\combined\\hud_ammo_meters", 0, (0, 0, 114, 27), None, AlphaMode::PureWhiteAlpha);
    push_rect(&mut items, HudSpriteId::MeterPistolBullets, "ui\\hud\\bitmaps\\combined\\hud_ammo_meters", 0, (0, 45, 108, 62), None, AlphaMode::PureWhiteAlpha);
    push_rect(&mut items, HudSpriteId::MeterPlasmaBar, "ui\\hud\\bitmaps\\combined\\hud_ammo_meters", 0, (0, 62, 105, 78), None, AlphaMode::PureWhiteAlpha);

    // 3. Bottom-left Motion Tracker Dish, Sweeper & Blip
    push_full(&mut items, HudSpriteId::RadarDish, "ui\\hud\\bitmaps\\combined\\hud_unit_backgrounds", 7, false, None, AlphaMode::PureWhiteAlpha);
    {
        // Generate a crisp pure-circular 56x56 anti-aliased glass disc (zero square corners!)
        let d = 56u32;
        let mut rgba = vec![0u8; (d * d * 4) as usize];
        let c = 27.5f32;
        let r_max = 26.5f32;
        for y in 0..d {
            for x in 0..d {
                let dx = x as f32 - c;
                let dy = y as f32 - c;
                let dist = (dx * dx + dy * dy).sqrt();
                let a = if dist <= r_max - 1.5 {
                    255u8
                } else if dist < r_max + 0.5 {
                    (((r_max + 0.5 - dist) / 2.0) * 255.0).clamp(0.0, 255.0) as u8
                } else {
                    0u8
                };
                let o = ((y * d + x) * 4) as usize;
                rgba[o] = 255;
                rgba[o + 1] = 255;
                rgba[o + 2] = 255;
                rgba[o + 3] = a;
            }
        }
        items.push((HudSpriteId::RadarDiscBg, DecodedBitmap { width: d, height: d, rgba }, AlphaMode::PureWhiteAlpha));
    }
    push_full(&mut items, HudSpriteId::RadarSweeper, "ui\\hud\\bitmaps\\hud_sweeper", 0, false, Some((48, 48)), AlphaMode::LumaToAlpha);
    push_full(&mut items, HudSpriteId::RadarBlip, "ui\\hud\\bitmaps\\hud_sensor_blip", 0, true, Some((12, 12)), AlphaMode::PreserveRgba);

    // 4. Center Weapon-Accurate Reticles & 2x Scope Mask
    push_rect(&mut items, HudSpriteId::ReticleAr, "ui\\hud\\bitmaps\\combined\\hud_reticles", 0, (0, 0, 66, 66), Some((44, 44)), AlphaMode::PureWhiteAlpha);
    push_rect(&mut items, HudSpriteId::ReticlePistol, "ui\\hud\\bitmaps\\combined\\hud_reticles", 0, (66, 0, 94, 28), None, AlphaMode::PureWhiteAlpha);
    push_full(&mut items, HudSpriteId::ReticlePlasmaRifle, "ui\\hud\\bitmaps\\combined\\hud_reticles", 5, false, Some((44, 44)), AlphaMode::PureWhiteAlpha);
    push_full(&mut items, HudSpriteId::ReticlePlasmaPistol, "ui\\hud\\bitmaps\\combined\\hud_reticles", 1, false, Some((44, 44)), AlphaMode::PureWhiteAlpha);
    push_full(&mut items, HudSpriteId::ReticleWarthog, "ui\\hud\\bitmaps\\combined\\hud_reticles", 4, false, Some((48, 48)), AlphaMode::PureWhiteAlpha);
    push_full(&mut items, HudSpriteId::ReticleBanshee, "ui\\hud\\bitmaps\\combined\\hud_reticles", 6, false, Some((48, 48)), AlphaMode::PureWhiteAlpha);
    push_full(&mut items, HudSpriteId::ReticleGhost, "ui\\hud\\bitmaps\\combined\\hud_reticles", 11, false, Some((48, 48)), AlphaMode::PureWhiteAlpha);
    push_full(&mut items, HudSpriteId::ScopeMask, "ui\\hud\\bitmaps\\pistol\\pistol_scope_mask", 0, true, Some((96, 96)), AlphaMode::PureWhiteAlpha);
    // Authentic Bungie retail "2x" and "10x" scope magnification overlays (`hud_reticles_scope`)
    push_rect(&mut items, HudSpriteId::ScopeZoom2x, "ui\\hud\\bitmaps\\sniper\\hud_reticles_scope", 0, (0, 0, 31, 24), None, AlphaMode::PureWhiteAlpha);
    push_rect(&mut items, HudSpriteId::ScopeZoom10x, "ui\\hud\\bitmaps\\sniper\\hud_reticles_scope", 0, (0, 24, 43, 48), None, AlphaMode::PureWhiteAlpha);

    // 5. Directional Damage Arc & Orange Navpoint Arrow
    push_rect(&mut items, HudSpriteId::DamageArc, "ui\\hud\\bitmaps\\combined\\hud_damage_arrows", 0, (0, 0, 231, 40), Some((116, 20)), AlphaMode::PureWhiteAlpha);
    push_rect(&mut items, HudSpriteId::WaypointArrow, "ui\\hud\\bitmaps\\combined\\hud_waypoints", 0, (0, 0, 34, 34), Some((22, 22)), AlphaMode::PureWhiteAlpha);

    // 6. Real Bungie Italic HUD Counter Numerals (`hud_counter_numbers` exact sprite coordinates!)
    let num_rects: [(HudSpriteId, (u32, u32, u32, u32)); 14] = [
        (HudSpriteId::Digit0, (0, 24, 18, 36)),
        (HudSpriteId::Digit1, (0, 0, 18, 12)),
        (HudSpriteId::Digit2, (18, 0, 36, 12)),
        (HudSpriteId::Digit3, (36, 0, 54, 12)),
        (HudSpriteId::Digit4, (34, 12, 53, 24)),
        (HudSpriteId::Digit5, (71, 12, 89, 24)),
        (HudSpriteId::Digit6, (107, 12, 125, 24)),
        (HudSpriteId::Digit7, (18, 24, 36, 36)),
        (HudSpriteId::Digit8, (108, 0, 126, 12)),
        (HudSpriteId::Digit9, (54, 0, 72, 12)),
        (HudSpriteId::DigitDot, (72, 0, 90, 12)),
        (HudSpriteId::DigitColon, (53, 12, 71, 24)),
        (HudSpriteId::DigitDash, (90, 0, 108, 12)),
        (HudSpriteId::DigitM, (89, 12, 107, 24)),
    ];
    for (did, rc) in num_rects {
        push_rect(&mut items, did, "ui\\hud\\bitmaps\\combined\\hud_counter_numbers", 0, rc, None, AlphaMode::PureWhiteAlpha);
    }

    // 7. Top-right Multiplayer Gametype & Team Indicator Box (`MpBadgeBg`, `MpBadgeOutline`,
    //    plus authentic Bungie retail icons for Slayer, CTF, KOTH, Oddball, and Race!)
    {
        let (mp_bg, mp_out) = build_mp_badge_frame();
        items.push((HudSpriteId::MpBadgeBg, mp_bg, AlphaMode::PureWhiteAlpha));
        items.push((HudSpriteId::MpBadgeOutline, mp_out, AlphaMode::PureWhiteAlpha));

        let gtg_specs: [(HudSpriteId, usize, Option<(u32, u32, u32, u32)>); 5] = [
            // (sprite_id, game_type_grafix sub_index, optional fallback rect in hud_waypoints)
            (HudSpriteId::MpIconCtf, 0, Some((34, 0, 68, 34))),
            (HudSpriteId::MpIconKoth, 1, Some((34, 34, 68, 68))),
            (HudSpriteId::MpIconSlayer, 2, None),
            (HudSpriteId::MpIconOddball, 3, Some((0, 34, 34, 68))),
            (HudSpriteId::MpIconRace, 4, Some((68, 0, 102, 34))),
        ];
        for (sid, gtg_sub, wp_fallback) in gtg_specs {
            let from_ui = ui_map
                .and_then(|um| um.decode_bitmap_by_path("ui\\shell\\bitmaps\\game_type_grafix", gtg_sub))
                .and_then(|bm| extract_gtg_icon(&bm, gtg_sub));
            if let Some(icon_bm) = from_ui {
                items.push((sid, icon_bm, AlphaMode::PureWhiteAlpha));
            } else if let Some(rc) = wp_fallback {
                push_rect(
                    &mut items,
                    sid,
                    "ui\\hud\\bitmaps\\combined\\hud_waypoints",
                    0,
                    rc,
                    Some((22, 22)),
                    AlphaMode::PureWhiteAlpha,
                );
            }
        }
    }

    // 8. Authentic Bungie 3D King of the Hill Forerunner Holo-Pylon Markers (`scenery\hilltop\bitmaps\hilltop`)
    if let Some(hill_bm) = map
        .decode_bitmap_by_path("scenery\\hilltop\\bitmaps\\hilltop", 0)
        .or_else(|| {
            mp_map.and_then(|mm| mm.decode_bitmap_by_path("scenery\\hilltop\\bitmaps\\hilltop", 0))
        })
    {
        items.push((
            HudSpriteId::KothHilltop,
            extract_hilltop_sprite(&hill_bm),
            AlphaMode::PreserveRgba,
        ));
    }

    // 9. Authentic Bungie Retail Weapon Pickup / Swap Holographic Icons (`ui\hud\bitmaps\combined\hud_msg_icons`)
    //    Exact `wphi` messaging_icon sequence rectangles verified against retail Xbox `bloodgulch.map` & `a10.map`.
    let weapon_msg_specs: [(HudSpriteId, usize, (u32, u32, u32, u32), (u32, u32)); 8] = [
        (HudSpriteId::WeaponIconAr,           1, (0,  82,  82, 115), (44, 18)), // seq 8:  MA5B Assault Rifle
        (HudSpriteId::WeaponIconPistol,       0, (36,  0,  74,  40), (20, 20)), // seq 9:  M6D Pistol
        (HudSpriteId::WeaponIconPlasmaRifle,  1, (36, 42, 102,  81), (34, 20)), // seq 11: Plasma Rifle
        (HudSpriteId::WeaponIconPlasmaPistol, 0, (74,  0, 122,  39), (25, 20)), // seq 6:  Plasma Pistol
        (HudSpriteId::WeaponIconSniper,       0, (0, 102, 122, 128), (62, 14)), // seq 4:  Sniper Rifle
        (HudSpriteId::WeaponIconNeedler,      2, (0,   0,  62,  56), (22, 20)), // seq 10: Needler
        (HudSpriteId::WeaponIconRocket,       0, (0,  40, 100,  72), (54, 18)), // seq 5:  M41 Rocket Launcher
        (HudSpriteId::WeaponIconShotgun,      2, (0,  92, 122, 118), (62, 14)), // seq 12: M90 Shotgun
    ];
    for (sid, sub, rc, dst_sz) in weapon_msg_specs {
        if let Some(bm) = map.decode_bitmap_by_path("ui\\hud\\bitmaps\\combined\\hud_msg_icons", sub) {
            let cropped = crop_alpha_tight(&crop_rect(&bm, rc.0, rc.1, rc.2, rc.3), 1);
            let scaled = downsample_rgba(&cropped, dst_sz.0, dst_sz.1);
            items.push((sid, scaled, AlphaMode::HoloIcon));
        }
    }

    // Sort tallest-first for compact shelf packing inside 512x256!
    items.sort_by(|a, b| b.1.height.cmp(&a.1.height).then(b.1.width.cmp(&a.1.width)));

    let mut rects: Vec<HudRect> = Vec::with_capacity(items.len());
    let mut cur_x = 1usize;
    let mut cur_y = 1usize;
    let mut shelf_h = 0usize;

    for (id, bm, mode) in &items {
        let w = bm.width as usize;
        let h = bm.height as usize;
        if w == 0 || h == 0 {
            continue;
        }
        if cur_x + w + 2 > atlas_w {
            cur_x = 1;
            cur_y += shelf_h + 2;
            shelf_h = 0;
        }
        if cur_y + h + 1 > atlas_h {
            return Err(format!(
                "HUD atlas overflow at sprite {:?} ({}x{}) cur_y={} atlas_h={}",
                id, w, h, cur_y, atlas_h
            ));
        }

        for y in 0..h {
            for x in 0..w {
                let so = (y * w + x) * 4;
                let (sr, sg, sb, sa) = (bm.rgba[so], bm.rgba[so + 1], bm.rgba[so + 2], bm.rgba[so + 3]);
                let (r, g, b, a) = match mode {
                    AlphaMode::PreserveRgba => (sr, sg, sb, sa),
                    AlphaMode::PureWhiteAlpha => (255, 255, 255, sa),
                    AlphaMode::LumaToAlpha => {
                        let luma = ((sr as u16 + sg as u16 + sb as u16) / 3) as u8;
                        (255, 255, 255, luma)
                    }
                    AlphaMode::HoloIcon => {
                        let yf = (sr as f32) / 255.0;
                        let af = (sa as f32) / 255.0;
                        let y_out = if yf > 0.01 {
                            (yf.powf(0.72) * 255.0).round().clamp(0.0, 255.0) as u8
                        } else {
                            0
                        };
                        let a_out = if af > 0.02 {
                            (af.powf(0.78) * 255.0).round().clamp(0.0, 255.0) as u8
                        } else {
                            0
                        };
                        (y_out, y_out, y_out, a_out)
                    }
                };
                let ax = cur_x + x;
                let ay = cur_y + y;
                let doff = (ay * atlas_w + ax) * 4;
                atlas_rgba[doff] = r;
                atlas_rgba[doff + 1] = g;
                atlas_rgba[doff + 2] = b;
                atlas_rgba[doff + 3] = a;

                let r4 = (r as u16) >> 4;
                let g4 = (g as u16) >> 4;
                let b4 = (b as u16) >> 4;
                let a4 = (a as u16) >> 4;
                atlas_4444[ay * atlas_w + ax] = if a4 > 0 {
                    r4 | (g4 << 4) | (b4 << 8) | (a4 << 12)
                } else {
                    0
                };
            }
        }

        rects.push(HudRect {
            id: *id as u16,
            u: cur_x as u16,
            v: cur_y as u16,
            w: w as u16,
            h: h as u16,
            _pad: 0,
        });
        cur_x += w + 2;
        shelf_h = shelf_h.max(h);
    }

    let used_rows = (cur_y + shelf_h + 1) as u16;
    rects.sort_by_key(|r| r.id);

    // Serialize binary `hud.hpak`
    let mut out = vec![0u8; core::mem::size_of::<HudPackHeader>()];
    align16(&mut out);
    let sprites_off = out.len() as u32;
    for r in &rects {
        write_raw(&mut out, r);
    }
    align16(&mut out);
    let pixels_off = out.len() as u32;
    for px in &atlas_4444 {
        out.extend_from_slice(&px.to_le_bytes());
    }
    let pixels_len = (atlas_4444.len() * 2) as u32;

    let hdr = HudPackHeader {
        magic: HUD_PACK_MAGIC,
        version: HUD_PACK_VERSION,
        atlas_width: atlas_w as u16,
        atlas_height: atlas_h as u16,
        sprite_count: rects.len() as u32,
        sprites_off,
        pixels_off,
        pixels_len,
    };
    let hdr_bytes = unsafe {
        core::slice::from_raw_parts(
            (&hdr as *const HudPackHeader) as *const u8,
            core::mem::size_of::<HudPackHeader>(),
        )
    };
    out[..hdr_bytes.len()].copy_from_slice(hdr_bytes);

    let stats = CookedHudStats {
        pack_bytes: out.len(),
        sprite_count: rects.len(),
        atlas_width: atlas_w as u16,
        atlas_height: atlas_h as u16,
        atlas_used_rows: used_rows,
    };
    Ok((out, stats, atlas_rgba))
}
