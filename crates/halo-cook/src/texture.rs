//! Step 1.10 texture pipeline: downscale to 64/128 px, median-cut 8-bit CLUT quantization,
//! and PSP GE 16-byte x 8-row texture swizzling.

#[derive(Clone, Debug)]
pub struct CookedTexture {
    pub width: u16,
    pub height: u16,
    /// Number of swizzled mip levels packed contiguously in `swizzled_pixels` (`1..=5`).
    pub mip_count: u8,
    /// 256 ABGR8888 palette entries (PSP GE `ClutPixelFormat::Psm8888`).
    pub palette_abgr: [u32; 256],
    /// PSP-swizzled 8-bit pixel indices (level 0 followed back-to-back by levels 1..mip_count).
    pub swizzled_pixels: Vec<u8>,
}

/// Box-filter downscale (or nearest upscale) RGBA8888 to `(dst_w, dst_h)`.
pub fn resize_rgba(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dst_w * dst_h * 4) as usize];
    if src_w == 0 || src_h == 0 || src.is_empty() {
        return out;
    }
    for dy in 0..dst_h {
        let sy0 = (dy * src_h) / dst_h;
        let sy1 = (((dy + 1) * src_h) / dst_h).max(sy0 + 1).min(src_h);
        for dx in 0..dst_w {
            let sx0 = (dx * src_w) / dst_w;
            let sx1 = (((dx + 1) * src_w) / dst_w).max(sx0 + 1).min(src_w);
            let mut sum = [0u32; 4];
            let mut cnt = 0u32;
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let o = ((sy * src_w + sx) * 4) as usize;
                    sum[0] += src[o] as u32;
                    sum[1] += src[o + 1] as u32;
                    sum[2] += src[o + 2] as u32;
                    sum[3] += src[o + 3] as u32;
                    cnt += 1;
                }
            }
            let d = ((dy * dst_w + dx) * 4) as usize;
            if cnt > 0 {
                out[d] = (sum[0] / cnt) as u8;
                out[d + 1] = (sum[1] / cnt) as u8;
                out[d + 2] = (sum[2] / cnt) as u8;
                out[d + 3] = (sum[3] / cnt) as u8;
            }
        }
    }
    out
}

/// Fast median-cut 8-bit RGBA palette quantizer (up to 256 colors).
/// Returns `(palette_abgr, linear_indices, mean_abs_channel_error)`.
pub fn quantize_rgba_to_clut8(rgba: &[u8]) -> ([u32; 256], Vec<u8>, f32) {
    let n_px = rgba.len() / 4;
    if n_px == 0 {
        return ([0xFFFF_FFFF; 256], Vec::new(), 0.0);
    }

    let mut pixels: Vec<[u8; 4]> = rgba
        .chunks_exact(4)
        .map(|c| [c[0], c[1], c[2], c[3]])
        .collect();

    // Partition alpha-cutout transparent (a < 128) and opaque (a >= 128) pixels into separate
    // initial median-cut boxes so cutout edges (e.g. a30 pine treelines & foliage) NEVER blend
    // transparent background pixels into opaque palette entries!
    let mut split = 0usize;
    for i in 0..pixels.len() {
        if pixels[i][3] < 128 {
            pixels.swap(i, split);
            split += 1;
        }
    }
    let mut boxes: Vec<(usize, usize)> = if split > 0 && split < pixels.len() {
        vec![(0, split), (split, pixels.len())]
    } else {
        vec![(0, pixels.len())]
    };
    while boxes.len() < 256 {
        // Pick box with largest channel range (preferring non-trivial boxes)
        let mut best_bi = None;
        let mut best_range = 0u32;
        let mut best_ch = 0usize;
        for (bi, &(lo, hi)) in boxes.iter().enumerate() {
            if hi - lo <= 1 {
                continue;
            }
            let mut mn = [255u8; 4];
            let mut mx = [0u8; 4];
            for p in &pixels[lo..hi] {
                for c in 0..4 {
                    if p[c] < mn[c] { mn[c] = p[c]; }
                    if p[c] > mx[c] { mx[c] = p[c]; }
                }
            }
            for c in 0..4 {
                let r = (mx[c] - mn[c]) as u32;
                if r > best_range {
                    best_range = r;
                    best_bi = Some(bi);
                    best_ch = c;
                }
            }
        }
        let Some(bi) = best_bi else { break };
        if best_range == 0 {
            break;
        }
        let (lo, hi) = boxes[bi];
        let mid = (lo + hi) / 2;
        pixels[lo..hi].select_nth_unstable_by_key(mid - lo, |p| p[best_ch]);
        boxes[bi] = (lo, mid);
        boxes.push((mid, hi));
    }

    let mut palette_rgba = [[0u8; 4]; 256];
    let mut palette_abgr = [0xFF00_0000u32; 256];
    let used = boxes.len().min(256);
    for (i, &(lo, hi)) in boxes.iter().take(used).enumerate() {
        let mut sum = [0u64; 4];
        let cnt = (hi - lo).max(1) as u64;
        for p in &pixels[lo..hi] {
            for c in 0..4 {
                sum[c] += p[c] as u64;
            }
        }
        let r = (sum[0] / cnt) as u8;
        let g = (sum[1] / cnt) as u8;
        let b = (sum[2] / cnt) as u8;
        let a = (sum[3] / cnt) as u8;
        palette_rgba[i] = [r, g, b, a];
        palette_abgr[i] = ((a as u32) << 24) | ((b as u32) << 16) | ((g as u32) << 8) | (r as u32);
    }

    // Map each original pixel to nearest palette entry and measure mean per-channel error
    let mut indices = Vec::with_capacity(n_px);
    let mut total_err: u64 = 0;
    for chunk in rgba.chunks_exact(4) {
        let r = chunk[0] as i32;
        let g = chunk[1] as i32;
        let b = chunk[2] as i32;
        let a = chunk[3] as i32;
        let mut best_i = 0usize;
        let mut best_d = i32::MAX;
        for (i, pal) in palette_rgba.iter().take(used).enumerate() {
            let dr = r - pal[0] as i32;
            let dg = g - pal[1] as i32;
            let db = b - pal[2] as i32;
            let da = a - pal[3] as i32;
            let d = dr * dr + dg * dg + db * db + da * da;
            if d < best_d {
                best_d = d;
                best_i = i;
                if d == 0 {
                    break;
                }
            }
        }
        let pal = palette_rgba[best_i];
        total_err += (r - pal[0] as i32).unsigned_abs() as u64
            + (g - pal[1] as i32).unsigned_abs() as u64
            + (b - pal[2] as i32).unsigned_abs() as u64;
        indices.push(best_i as u8);
    }

    let mean_err = total_err as f32 / (n_px as f32 * 3.0);
    (palette_abgr, indices, mean_err)
}

/// PSP GE texture swizzle: packs linear bytes into 16-byte x 8-row tiles.
/// `row_bytes` must be a multiple of 16 and `height` a multiple of 8.
pub fn swizzle_psp_bytes(linear: &[u8], row_bytes: usize, height: usize) -> Vec<u8> {
    assert_eq!(row_bytes % 16, 0);
    assert_eq!(height % 8, 0);
    assert_eq!(linear.len(), row_bytes * height);

    let mut out = vec![0u8; linear.len()];
    let row_blocks = row_bytes / 16;
    let mut dst = 0usize;
    for by in 0..(height / 8) {
        for bx in 0..row_blocks {
            for r in 0..8 {
                let src = (by * 8 + r) * row_bytes + bx * 16;
                out[dst..dst + 16].copy_from_slice(&linear[src..src + 16]);
                dst += 16;
            }
        }
    }
    out
}

/// Inverse of `swizzle_psp_bytes` (used by unit tests to verify lossless round-trip).
pub fn unswizzle_psp_bytes(swizzled: &[u8], row_bytes: usize, height: usize) -> Vec<u8> {
    assert_eq!(row_bytes % 16, 0);
    assert_eq!(height % 8, 0);
    assert_eq!(swizzled.len(), row_bytes * height);

    let mut out = vec![0u8; swizzled.len()];
    let row_blocks = row_bytes / 16;
    let mut src = 0usize;
    for by in 0..(height / 8) {
        for bx in 0..row_blocks {
            for r in 0..8 {
                let dst = (by * 8 + r) * row_bytes + bx * 16;
                out[dst..dst + 16].copy_from_slice(&swizzled[src..src + 16]);
                src += 16;
            }
        }
    }
    out
}

/// Cook an RGBA8888 bitmap into a PSP swizzled 8-bit CLUT texture of size `(dst_w, dst_h)`.
pub fn cook_texture_clut8(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u16,
    dst_h: u16,
) -> (CookedTexture, f32) {
    let resized = resize_rgba(rgba, src_w, src_h, dst_w as u32, dst_h as u32);
    let (palette_abgr, linear, mean_err) = quantize_rgba_to_clut8(&resized);
    let swizzled_pixels = swizzle_psp_bytes(&linear, dst_w as usize, dst_h as usize);
    (
        CookedTexture {
            width: dst_w,
            height: dst_h,
            mip_count: 1,
            palette_abgr,
            swizzled_pixels,
        },
        mean_err,
    )
}

/// Cook an RGBA8888 bitmap into a PSP-hardware-optimal swizzled 8-bit CLUT texture with
/// full box-filtered mipmap chain stopping at the PSP GE 16x8 T8 swizzle block floor (`16 px`).
/// Hardware benchmark (`psp-developer` PSP-3008): swizzled mipmapped T8 runs at `349-510 Mpix/s`
/// on oblique terrain vs `2-43 Mpix/s` for unmipmapped DXT1 (8x-100x GE speedup!).
pub fn cook_texture_clut8_mipmapped(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u16,
    dst_h: u16,
    alpha_cutout: bool,
) -> (CookedTexture, f32) {
    let mut cur_w = dst_w as usize;
    let mut cur_h = dst_h as usize;
    let mut cur_rgba = resize_rgba(rgba, src_w, src_h, cur_w as u32, cur_h as u32);
    let (palette_abgr, linear0, mean_err) = quantize_rgba_to_clut8(&cur_rgba);
    let mut palette_rgba = [[0u8; 4]; 256];
    for i in 0..256 {
        let abgr = palette_abgr[i];
        palette_rgba[i] = [
            (abgr & 0xFF) as u8,
            ((abgr >> 8) & 0xFF) as u8,
            ((abgr >> 16) & 0xFF) as u8,
            ((abgr >> 24) & 0xFF) as u8,
        ];
    }

    let mut swizzled_all = swizzle_psp_bytes(&linear0, cur_w, cur_h);
    let mut mip_count = 1u8;

    // Generate box-filtered mip levels down to 16x16 (PSP GE T8 swizzle block width = 16 bytes)
    while mip_count < 6 && cur_w >= 32 && cur_h >= 16 && (cur_w & 1) == 0 && (cur_h & 1) == 0 {
        let nw = cur_w >> 1;
        let nh = cur_h >> 1;
        let mut next_rgba = vec![0u8; nw * nh * 4];
        let mut linear = Vec::with_capacity(nw * nh);
        for y in 0..nh {
            for x in 0..nw {
                let mut sr = 0u32;
                let mut sg = 0u32;
                let mut sb = 0u32;
                let mut sa = 0u32;
                let mut opaque_cnt = 0u32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let o = (((y * 2 + dy) * cur_w) + (x * 2 + dx)) * 4;
                        let a = cur_rgba[o + 3] as u32;
                        if !alpha_cutout || a >= 128 {
                            sr += cur_rgba[o] as u32;
                            sg += cur_rgba[o + 1] as u32;
                            sb += cur_rgba[o + 2] as u32;
                            opaque_cnt += 1;
                        }
                        sa += a;
                    }
                }
                let (r, g, b, a) = if alpha_cutout {
                    let a_avg = (sa + 2) >> 2;
                    // Preserve cutout coverage slightly across mips so distant foliage/grates stay solid
                    let a_out = ((a_avg * 5) >> 2).min(255) as u8;
                    if opaque_cnt > 0 {
                        ((sr / opaque_cnt) as u8, (sg / opaque_cnt) as u8, (sb / opaque_cnt) as u8, a_out)
                    } else {
                        (0, 0, 0, a_out)
                    }
                } else {
                    (((sr + 2) >> 2) as u8, ((sg + 2) >> 2) as u8, ((sb + 2) >> 2) as u8, ((sa + 2) >> 2) as u8)
                };
                let dst = (y * nw + x) * 4;
                next_rgba[dst] = r;
                next_rgba[dst + 1] = g;
                next_rgba[dst + 2] = b;
                next_rgba[dst + 3] = a;
            }
        }

        // Offline mild mip unsharp mask (strength 0.22, ±18 clamp, non-compounding): keeps mid-to-far
        // PSP terrain/metal textures crisp at 0 FPS runtime cost without haloing or aliasing shimmer.
        for y in 0..nh {
            let ym = (y + nh - 1) % nh;
            let yp = (y + 1) % nh;
            for x in 0..nw {
                let xm = (x + nw - 1) % nw;
                let xp = (x + 1) % nw;
                let c = (y * nw + x) * 4;
                let a = next_rgba[c + 3];
                let (r, g, b) = if alpha_cutout && a < 128 {
                    (next_rgba[c], next_rgba[c + 1], next_rgba[c + 2])
                } else {
                    let nb = [
                        (y * nw + xm) * 4,
                        (y * nw + xp) * 4,
                        (ym * nw + x) * 4,
                        (yp * nw + x) * 4,
                    ];
                    let mut out_rgb = [next_rgba[c], next_rgba[c + 1], next_rgba[c + 2]];
                    let mut n_sum = [0.0f32; 3];
                    let mut n_cnt = 0.0f32;
                    for &ni in &nb {
                        if !alpha_cutout || next_rgba[ni + 3] >= 128 {
                            n_sum[0] += next_rgba[ni] as f32;
                            n_sum[1] += next_rgba[ni + 1] as f32;
                            n_sum[2] += next_rgba[ni + 2] as f32;
                            n_cnt += 1.0;
                        }
                    }
                    if n_cnt > 0.0 {
                        let inv = 1.0 / n_cnt;
                        for ch in 0..3 {
                            let cv = next_rgba[c + ch] as f32;
                            let avg = n_sum[ch] * inv;
                            let delta = ((cv - avg) * 0.22).clamp(-18.0, 18.0);
                            out_rgb[ch] = (cv + delta).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                    (out_rgb[0], out_rgb[1], out_rgb[2])
                };

                // Map to nearest entry in the shared 256-color CLUT
                let mut best_i = 0u8;
                let mut best_d = i32::MAX;
                let ri = r as i32; let gi = g as i32; let bi = b as i32; let ai = a as i32;
                for (ci, pal) in palette_rgba.iter().enumerate() {
                    let dr = ri - pal[0] as i32;
                    let dg = gi - pal[1] as i32;
                    let db = bi - pal[2] as i32;
                    let da = ai - pal[3] as i32;
                    let d = dr * dr + dg * dg + db * db + da * da;
                    if d < best_d {
                        best_d = d;
                        best_i = ci as u8;
                        if d == 0 { break; }
                    }
                }
                linear.push(best_i);
            }
        }
        let swiz = swizzle_psp_bytes(&linear, nw, nh);
        swizzled_all.extend_from_slice(&swiz);
        // Feed unsharpened box mip into the next level so sharpening never compounds across levels.
        cur_rgba = next_rgba;
        cur_w = nw;
        cur_h = nh;
        mip_count += 1;
    }

    (
        CookedTexture {
            width: dst_w,
            height: dst_h,
            mip_count,
            palette_abgr,
            swizzled_pixels: swizzled_all,
        },
        mean_err,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clut8_mipmapped_chain_stops_at_16px_swizzle_floor() {
        let rgba = vec![128u8; 256 * 256 * 4];
        let (t256, _) = cook_texture_clut8_mipmapped(&rgba, 256, 256, 256, 256, false);
        assert_eq!(t256.mip_count, 5); // 256, 128, 64, 32, 16
        assert_eq!(t256.swizzled_pixels.len(), 65536 + 16384 + 4096 + 1024 + 256);
        let (t128, _) = cook_texture_clut8_mipmapped(&rgba, 128, 128, 128, 128, false);
        assert_eq!(t128.mip_count, 4); // 128, 64, 32, 16
        assert_eq!(t128.swizzled_pixels.len(), 16384 + 4096 + 1024 + 256);
        let (t64, _) = cook_texture_clut8_mipmapped(&rgba, 64, 64, 64, 64, false);
        assert_eq!(t64.mip_count, 3); // 64, 32, 16
        assert_eq!(t64.swizzled_pixels.len(), 4096 + 1024 + 256);
    }

    #[test]
    fn psp_swizzle_round_trip_is_lossless() {
        let mut linear = vec![0u8; 64 * 64];
        for (i, b) in linear.iter_mut().enumerate() {
            *b = ((i * 73 + 19) & 0xFF) as u8;
        }
        let swiz = swizzle_psp_bytes(&linear, 64, 64);
        assert_ne!(swiz, linear);
        let back = unswizzle_psp_bytes(&swiz, 64, 64);
        assert_eq!(back, linear);
    }

    #[test]
    fn palette_quantizer_keeps_mean_error_at_or_below_4() {
        // 64x64 smooth gradient + multi-hue sample texture (Step 1.10 unit test)
        let mut rgba = vec![0u8; 64 * 64 * 4];
        for y in 0..64 {
            for x in 0..64 {
                let o = (y * 64 + x) * 4;
                rgba[o] = (x * 4) as u8;
                rgba[o + 1] = (y * 4) as u8;
                rgba[o + 2] = (((x + y) * 2) & 0xFF) as u8;
                rgba[o + 3] = 255;
            }
        }
        let (_tex, mean_err) = cook_texture_clut8(&rgba, 64, 64, 64, 64);
        assert!(
            mean_err <= 4.0,
            "mean channel error {:.2} exceeded Step 1.10 budget (4.0)",
            mean_err
        );
    }
}

/// Quantize RGBA8888 to a 16-color (4-bit) CLUT palette for PSP `PsmT4` character textures (Step 3.1).
pub fn quantize_rgba_to_clut4(rgba: &[u8]) -> ([u32; 16], Vec<u8>) {
    let n_px = rgba.len() / 4;
    if n_px == 0 {
        return ([0xFFFF_FFFF; 16], Vec::new());
    }
    let mut pixels: Vec<[u8; 4]> = rgba.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
    let mut boxes: Vec<(usize, usize)> = vec![(0, pixels.len())];
    while boxes.len() < 16 {
        let mut best_bi = None;
        let mut best_range = 0u32;
        let mut best_ch = 0usize;
        for (bi, &(lo, hi)) in boxes.iter().enumerate() {
            if hi - lo <= 1 { continue; }
            let mut mn = [255u8; 4];
            let mut mx = [0u8; 4];
            for p in &pixels[lo..hi] {
                for c in 0..4 {
                    if p[c] < mn[c] { mn[c] = p[c]; }
                    if p[c] > mx[c] { mx[c] = p[c]; }
                }
            }
            for c in 0..4 {
                let r = (mx[c] - mn[c]) as u32;
                if r > best_range {
                    best_range = r;
                    best_bi = Some(bi);
                    best_ch = c;
                }
            }
        }
        let Some(bi) = best_bi else { break };
        if best_range == 0 { break; }
        let (lo, hi) = boxes[bi];
        let mid = (lo + hi) / 2;
        pixels[lo..hi].select_nth_unstable_by_key(mid - lo, |p| p[best_ch]);
        boxes[bi] = (lo, mid);
        boxes.push((mid, hi));
    }

    let mut pal_rgba = [[0u8; 4]; 16];
    let mut pal_abgr = [0xFF00_0000u32; 16];
    let used = boxes.len().min(16);
    for (i, &(lo, hi)) in boxes.iter().take(used).enumerate() {
        let mut sum = [0u64; 4];
        let cnt = (hi - lo).max(1) as u64;
        for p in &pixels[lo..hi] {
            for c in 0..4 { sum[c] += p[c] as u64; }
        }
        let (r, g, b, a) = ((sum[0]/cnt) as u8, (sum[1]/cnt) as u8, (sum[2]/cnt) as u8, (sum[3]/cnt) as u8);
        pal_rgba[i] = [r, g, b, a];
        pal_abgr[i] = ((a as u32) << 24) | ((b as u32) << 16) | ((g as u32) << 8) | (r as u32);
    }

    // Pack two 4-bit indices per byte (low nibble = even pixel x, high nibble = odd pixel x — PSP PsmT4 order!)
    let mut packed = vec![0u8; (n_px + 1) / 2];
    for (px_i, chunk) in rgba.chunks_exact(4).enumerate() {
        let (r, g, b, a) = (chunk[0] as i32, chunk[1] as i32, chunk[2] as i32, chunk[3] as i32);
        let mut best_i = 0u8;
        let mut best_d = i32::MAX;
        for (i, pal) in pal_rgba.iter().take(used).enumerate() {
            let d = (r - pal[0] as i32).pow(2)
                + (g - pal[1] as i32).pow(2)
                + (b - pal[2] as i32).pow(2)
                + (a - pal[3] as i32).pow(2);
            if d < best_d {
                best_d = d;
                best_i = i as u8;
            }
        }
        if (px_i & 1) == 0 {
            packed[px_i / 2] |= best_i & 0x0F;
        } else {
            packed[px_i / 2] |= (best_i & 0x0F) << 4;
        }
    }
    (pal_abgr, packed)
}

#[derive(Clone, Debug)]
pub struct CookedTexture4 {
    pub width: u16,
    pub height: u16,
    pub palette_abgr: [u32; 16],
    pub swizzled_pixels: Vec<u8>,
}

/// Cook an RGBA8888 character texture into a 64x64 4-bit swizzled PSP `PsmT4` texture (2 KB pixels + 64 B CLUT!).
pub fn cook_texture_clut4(rgba: &[u8], src_w: u32, src_h: u32, dst_w: u16, dst_h: u16) -> CookedTexture4 {
    let resized = resize_rgba(rgba, src_w, src_h, dst_w as u32, dst_h as u32);
    let (palette_abgr, packed_linear) = quantize_rgba_to_clut4(&resized);
    let row_bytes = (dst_w as usize) / 2;
    let swizzled_pixels = swizzle_psp_bytes(&packed_linear, row_bytes, dst_h as usize);
    CookedTexture4 {
        width: dst_w,
        height: dst_h,
        palette_abgr,
        swizzled_pixels,
    }
}

#[cfg(test)]
mod clut4_tests {
    use super::*;

    #[test]
    fn character_clut4_texture_is_64px_and_2kb() {
        let rgba = vec![128u8; 64 * 64 * 4];
        let t4 = cook_texture_clut4(&rgba, 64, 64, 64, 64);
        assert_eq!(t4.width, 64);
        assert_eq!(t4.height, 64);
        assert_eq!(t4.swizzled_pixels.len(), 2048);
        assert_eq!(t4.palette_abgr.len(), 16);
    }
}

/// Encode RGBA8888 into PSP hardware `PsmDxt1` (4 bpp, 8 bytes per 4x4 block, ZERO CLUT palette!).
/// PSP GE DXT1 block word order (differs from PC/Xbox): `[indices: u32, c0: u16, c1: u16]` (unswizzled).
/// Directly inspired by Nazi Zombies: Portable (`nzportable`) PSP VRAM optimization.
pub fn cook_texture_psp_dxt1(rgba: &[u8], src_w: u32, src_h: u32, dst_w: u16, dst_h: u16) -> (Vec<u8>, f32) {
    let resized = resize_rgba(rgba, src_w, src_h, dst_w as u32, dst_h as u32);
    let w = dst_w as usize;
    let h = dst_h as usize;
    let bx_cnt = (w + 3) / 4;
    let by_cnt = (h + 3) / 4;
    let mut out = Vec::with_capacity(bx_cnt * by_cnt * 8);

    #[inline]
    fn pack565(r: u8, g: u8, b: u8) -> u16 {
        (((r as u16) >> 3) << 11) | (((g as u16) >> 2) << 5) | ((b as u16) >> 3)
    }
    #[inline]
    fn unpack565(c: u16) -> [i32; 3] {
        let r = ((c >> 11) & 0x1F) as i32;
        let g = ((c >> 5) & 0x3F) as i32;
        let b = (c & 0x1F) as i32;
        [(r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2)]
    }

    let mut err_sum = 0.0f64;
    let mut px_cnt = 0usize;

    for by in 0..by_cnt {
        for bx in 0..bx_cnt {
            // Find min/max RGB endpoints in 4x4 block (fast bbox endpoint selection)
            let mut min_c = [255u8; 3];
            let mut max_c = [0u8; 3];
            let mut block = [[0u8; 3]; 16];
            for py in 0..4 {
                for px in 0..4 {
                    let sx = (bx * 4 + px).min(w - 1);
                    let sy = (by * 4 + py).min(h - 1);
                    let o = (sy * w + sx) * 4;
                    let rgb = [resized[o], resized[o + 1], resized[o + 2]];
                    block[py * 4 + px] = rgb;
                    for ch in 0..3 {
                        if rgb[ch] < min_c[ch] { min_c[ch] = rgb[ch]; }
                        if rgb[ch] > max_c[ch] { max_c[ch] = rgb[ch]; }
                    }
                }
            }
            // Inset endpoints slightly by 1/16 to reduce RMS quantization error
            for ch in 0..3 {
                let inset = (max_c[ch] - min_c[ch]) >> 4;
                min_c[ch] = min_c[ch].saturating_add(inset);
                max_c[ch] = max_c[ch].saturating_sub(inset);
            }
            let mut c0 = pack565(max_c[0], max_c[1], max_c[2]);
            let mut c1 = pack565(min_c[0], min_c[1], min_c[2]);
            if c0 < c1 {
                core::mem::swap(&mut c0, &mut c1);
            }
            // Ensure 4-color opaque mode (`c0 > c1`) whenever possible
            if c0 == c1 {
                let p0 = unpack565(c0);
                for rgb in &block {
                    err_sum += ((rgb[0] as i32 - p0[0]).abs()
                        + (rgb[1] as i32 - p0[1]).abs()
                        + (rgb[2] as i32 - p0[2]).abs()) as f64 / 3.0;
                    px_cnt += 1;
                }
                // PSP DXT1 block layout: indices (u32) FIRST, then c0 (u16), c1 (u16)
                out.extend_from_slice(&0u32.to_le_bytes());
                out.extend_from_slice(&c0.to_le_bytes());
                out.extend_from_slice(&c1.to_le_bytes());
                continue;
            }
            let p0 = unpack565(c0);
            let p1 = unpack565(c1);
            let pal = [
                p0,
                p1,
                [(2 * p0[0] + p1[0] + 1) / 3, (2 * p0[1] + p1[1] + 1) / 3, (2 * p0[2] + p1[2] + 1) / 3],
                [(p0[0] + 2 * p1[0] + 1) / 3, (p0[1] + 2 * p1[1] + 1) / 3, (p0[2] + 2 * p1[2] + 1) / 3],
            ];
            let mut bits = 0u32;
            for (pi, rgb) in block.iter().enumerate() {
                let mut best_i = 0u32;
                let mut best_d = i32::MAX;
                for (ci, pc) in pal.iter().enumerate() {
                    let dr = rgb[0] as i32 - pc[0];
                    let dg = rgb[1] as i32 - pc[1];
                    let db = rgb[2] as i32 - pc[2];
                    let d = dr * dr + dg * dg + db * db;
                    if d < best_d {
                        best_d = d;
                        best_i = ci as u32;
                    }
                }
                bits |= best_i << (pi * 2);
                let pc = pal[best_i as usize];
                err_sum += ((rgb[0] as i32 - pc[0]).abs()
                    + (rgb[1] as i32 - pc[1]).abs()
                    + (rgb[2] as i32 - pc[2]).abs()) as f64 / 3.0;
                px_cnt += 1;
            }
            // PSP DXT1 block layout: indices (u32) FIRST, then c0 (u16), c1 (u16)
            out.extend_from_slice(&bits.to_le_bytes());
            out.extend_from_slice(&c0.to_le_bytes());
            out.extend_from_slice(&c1.to_le_bytes());
        }
    }
    let mean_err = if px_cnt > 0 { (err_sum / px_cnt as f64) as f32 } else { 0.0 };
    (out, mean_err)
}

#[cfg(test)]
mod psp_dxt1_tests {
    use super::*;

    #[test]
    fn psp_dxt1_halves_vram_with_low_error() {
        let mut rgba = vec![0u8; 64 * 64 * 4];
        for y in 0..64 {
            for x in 0..64 {
                let o = (y * 64 + x) * 4;
                rgba[o] = (x * 4) as u8;
                rgba[o + 1] = (y * 4) as u8;
                rgba[o + 2] = 100;
                rgba[o + 3] = 255;
            }
        }
        let (dxt, err) = cook_texture_psp_dxt1(&rgba, 64, 64, 64, 64);
        assert_eq!(dxt.len(), 2048, "64x64 DXT1 must be 2 KB (4 bpp)");
        assert!(err < 4.5, "DXT1 smooth gradient error too high: {}", err);
    }
}
