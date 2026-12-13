//! Xbox Halo CE `bitm` bitmap decoder & Morton 2D unswizzler (Steps 1.9–1.10).

#[derive(Clone, Debug)]
pub struct DecodedBitmap {
    pub width: u32,
    pub height: u32,
    /// Row-major RGBA8888 pixels (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
}

impl DecodedBitmap {
    pub fn sample_rgb(&self, u: f32, v: f32) -> [u8; 3] {
        if self.width == 0 || self.height == 0 || self.rgba.is_empty() {
            return [255, 255, 255];
        }
        let uc = u.clamp(0.0, 1.0);
        let vc = v.clamp(0.0, 1.0);
        let x = ((uc * (self.width as f32)).floor() as u32).min(self.width - 1);
        let y = ((vc * (self.height as f32)).floor() as u32).min(self.height - 1);
        let idx = ((y * self.width + x) * 4) as usize;
        [self.rgba[idx], self.rgba[idx + 1], self.rgba[idx + 2]]
    }
}

#[inline]
pub fn xbox_swizzle_offset(x: u32, y: u32, width: u32, height: u32) -> usize {
    let mut off = 0u32;
    let mut shift = 0u32;
    let mut w = width;
    let mut h = height;
    let mut cx = x;
    let mut cy = y;
    while w > 1 || h > 1 {
        if w > 1 {
            off |= (cx & 1) << shift;
            cx >>= 1;
            shift += 1;
            w >>= 1;
        }
        if h > 1 {
            off |= (cy & 1) << shift;
            cy >>= 1;
            shift += 1;
            h >>= 1;
        }
    }
    off as usize
}

fn unpack_565(c: u16) -> [u8; 3] {
    [
        (((c >> 11) & 0x1F) * 255 / 31) as u8,
        (((c >> 5) & 0x3F) * 255 / 63) as u8,
        ((c & 0x1F) * 255 / 31) as u8,
    ]
}

fn decode_dxt_color_block(block: &[u8], four_color_always: bool) -> ([[u8; 3]; 4], u32, bool) {
    let c0 = u16::from_le_bytes([block[0], block[1]]);
    let c1 = u16::from_le_bytes([block[2], block[3]]);
    let bits = u32::from_le_bytes([block[4], block[5], block[6], block[7]]);
    let p0 = unpack_565(c0);
    let p1 = unpack_565(c1);
    let has_punch = !four_color_always && c0 <= c1;
    let pal = if !has_punch {
        [
            p0,
            p1,
            [
                ((2 * p0[0] as u16 + p1[0] as u16) / 3) as u8,
                ((2 * p0[1] as u16 + p1[1] as u16) / 3) as u8,
                ((2 * p0[2] as u16 + p1[2] as u16) / 3) as u8,
            ],
            [
                ((p0[0] as u16 + 2 * p1[0] as u16) / 3) as u8,
                ((p0[1] as u16 + 2 * p1[1] as u16) / 3) as u8,
                ((p0[2] as u16 + 2 * p1[2] as u16) / 3) as u8,
            ],
        ]
    } else {
        [
            p0,
            p1,
            [
                ((p0[0] as u16 + p1[0] as u16) / 2) as u8,
                ((p0[1] as u16 + p1[1] as u16) / 2) as u8,
                ((p0[2] as u16 + p1[2] as u16) / 2) as u8,
            ],
            [0, 0, 0],
        ]
    };
    (pal, bits, has_punch)
}

/// Decode an Xbox Halo CE bitmap (`fmt`: 0=A8, 1=Y8, 6=R5G6B5, 8=A1R5G5B5, 9=A4R4G4B4, 10=X8R8G8B8, 11=A8R8G8B8, 14=DXT1, 15=DXT3, 16=DXT5).
pub fn decode_xbox_bitmap(
    raw: &[u8],
    width: u32,
    height: u32,
    fmt: u16,
    swizzled: bool,
) -> Option<DecodedBitmap> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return None;
    }
    let mut rgba = vec![255u8; w * h * 4];

    match fmt {
        // A8 (0) / Y8 (1)
        0 | 1 => {
            if raw.len() < w * h {
                return None;
            }
            for y in 0..height {
                for x in 0..width {
                    let s = if swizzled { xbox_swizzle_offset(x, y, width, height) } else { (y * width + x) as usize };
                    let v = raw[s];
                    let dst = ((y * width + x) * 4) as usize;
                    if fmt == 0 {
                        rgba[dst] = 255;
                        rgba[dst + 1] = 255;
                        rgba[dst + 2] = 255;
                        rgba[dst + 3] = v;
                    } else {
                        rgba[dst] = v;
                        rgba[dst + 1] = v;
                        rgba[dst + 2] = v;
                        rgba[dst + 3] = 255;
                    }
                }
            }
            Some(DecodedBitmap { width, height, rgba })
        }
        // AY8 (2): 8-bit intensity & alpha equal
        2 => {
            if raw.len() < w * h {
                return None;
            }
            for y in 0..height {
                for x in 0..width {
                    let s = if swizzled { xbox_swizzle_offset(x, y, width, height) } else { (y * width + x) as usize };
                    let v = raw[s];
                    let dst = ((y * width + x) * 4) as usize;
                    rgba[dst] = v;
                    rgba[dst + 1] = v;
                    rgba[dst + 2] = v;
                    rgba[dst + 3] = v;
                }
            }
            Some(DecodedBitmap { width, height, rgba })
        }
        // A8Y8 (3): 16-bit (Y8 low, A8 high)
        3 => {
            if raw.len() < w * h * 2 {
                return None;
            }
            for y in 0..height {
                for x in 0..width {
                    let s = if swizzled { xbox_swizzle_offset(x, y, width, height) } else { (y * width + x) as usize };
                    let yv = raw[s * 2];
                    let av = raw[s * 2 + 1];
                    let dst = ((y * width + x) * 4) as usize;
                    rgba[dst] = yv;
                    rgba[dst + 1] = yv;
                    rgba[dst + 2] = yv;
                    rgba[dst + 3] = av;
                }
            }
            Some(DecodedBitmap { width, height, rgba })
        }
        // R5G6B5 (6)
        6 => {
            if raw.len() < w * h * 2 {
                return None;
            }
            for y in 0..height {
                for x in 0..width {
                    let s = if swizzled { xbox_swizzle_offset(x, y, width, height) } else { (y * width + x) as usize };
                    let px = u16::from_le_bytes([raw[s * 2], raw[s * 2 + 1]]);
                    let rgb = unpack_565(px);
                    let dst = ((y * width + x) * 4) as usize;
                    rgba[dst..dst + 3].copy_from_slice(&rgb);
                    rgba[dst + 3] = 255;
                }
            }
            Some(DecodedBitmap { width, height, rgba })
        }
        // A1R5G5B5 (8)
        8 => {
            if raw.len() < w * h * 2 {
                return None;
            }
            for y in 0..height {
                for x in 0..width {
                    let s = if swizzled { xbox_swizzle_offset(x, y, width, height) } else { (y * width + x) as usize };
                    let px = u16::from_le_bytes([raw[s * 2], raw[s * 2 + 1]]);
                    let dst = ((y * width + x) * 4) as usize;
                    rgba[dst] = (((px >> 10) & 0x1F) * 255 / 31) as u8;
                    rgba[dst + 1] = (((px >> 5) & 0x1F) * 255 / 31) as u8;
                    rgba[dst + 2] = ((px & 0x1F) * 255 / 31) as u8;
                    rgba[dst + 3] = if (px & 0x8000) != 0 { 255 } else { 0 };
                }
            }
            Some(DecodedBitmap { width, height, rgba })
        }
        // A4R4G4B4 (9)
        9 => {
            if raw.len() < w * h * 2 {
                return None;
            }
            for y in 0..height {
                for x in 0..width {
                    let s = if swizzled { xbox_swizzle_offset(x, y, width, height) } else { (y * width + x) as usize };
                    let px = u16::from_le_bytes([raw[s * 2], raw[s * 2 + 1]]);
                    let dst = ((y * width + x) * 4) as usize;
                    rgba[dst] = (((px >> 8) & 0xF) * 17) as u8;
                    rgba[dst + 1] = (((px >> 4) & 0xF) * 17) as u8;
                    rgba[dst + 2] = ((px & 0xF) * 17) as u8;
                    rgba[dst + 3] = (((px >> 12) & 0xF) * 17) as u8;
                }
            }
            Some(DecodedBitmap { width, height, rgba })
        }
        // X8R8G8B8 (10) / A8R8G8B8 (11)
        10 | 11 => {
            if raw.len() < w * h * 4 {
                return None;
            }
            for y in 0..height {
                for x in 0..width {
                    let s = if swizzled { xbox_swizzle_offset(x, y, width, height) } else { (y * width + x) as usize };
                    let o = s * 4;
                    let dst = ((y * width + x) * 4) as usize;
                    rgba[dst] = raw[o + 2];
                    rgba[dst + 1] = raw[o + 1];
                    rgba[dst + 2] = raw[o];
                    rgba[dst + 3] = if fmt == 11 { raw[o + 3] } else { 255 };
                }
            }
            Some(DecodedBitmap { width, height, rgba })
        }
        // DXT1 (14)
        14 => {
            let bw = (w + 3) / 4;
            let bh = (h + 3) / 4;
            if raw.len() < bw * bh * 8 {
                return None;
            }
            for by in 0..bh {
                for bx in 0..bw {
                    let bo = (by * bw + bx) * 8;
                    let (pal, bits, has_punch) = decode_dxt_color_block(&raw[bo..bo + 8], false);
                    for py in 0..4 {
                        for px in 0..4 {
                            let gx = bx * 4 + px;
                            let gy = by * 4 + py;
                            if gx < w && gy < h {
                                let code = ((bits >> ((py * 4 + px) * 2)) & 3) as usize;
                                let dst = (gy * w + gx) * 4;
                                rgba[dst..dst + 3].copy_from_slice(&pal[code]);
                                rgba[dst + 3] = if has_punch && code == 3 { 0 } else { 255 };
                            }
                        }
                    }
                }
            }
            Some(DecodedBitmap { width, height, rgba })
        }
        // DXT3 (15): 8-byte explicit 4-bit alpha + 8-byte color block
        15 => {
            let bw = (w + 3) / 4;
            let bh = (h + 3) / 4;
            if raw.len() < bw * bh * 16 {
                return None;
            }
            for by in 0..bh {
                for bx in 0..bw {
                    let bo = (by * bw + bx) * 16;
                    let abits = u64::from_le_bytes(raw[bo..bo + 8].try_into().unwrap());
                    let (pal, bits, _) = decode_dxt_color_block(&raw[bo + 8..bo + 16], true);
                    for py in 0..4 {
                        for px in 0..4 {
                            let gx = bx * 4 + px;
                            let gy = by * 4 + py;
                            if gx < w && gy < h {
                                let i = py * 4 + px;
                                let code = ((bits >> (i * 2)) & 3) as usize;
                                let a4 = ((abits >> (i * 4)) & 0xF) as u8;
                                let dst = (gy * w + gx) * 4;
                                rgba[dst..dst + 3].copy_from_slice(&pal[code]);
                                rgba[dst + 3] = a4 * 17;
                            }
                        }
                    }
                }
            }
            Some(DecodedBitmap { width, height, rgba })
        }
        // DXT5 (16): 8-byte interpolated alpha + 8-byte color block
        16 => {
            let bw = (w + 3) / 4;
            let bh = (h + 3) / 4;
            if raw.len() < bw * bh * 16 {
                return None;
            }
            for by in 0..bh {
                for bx in 0..bw {
                    let bo = (by * bw + bx) * 16;
                    let a0 = raw[bo] as u16;
                    let a1 = raw[bo + 1] as u16;
                    let mut apal = [0u8; 8];
                    apal[0] = a0 as u8;
                    apal[1] = a1 as u8;
                    if a0 > a1 {
                        for k in 1..=6 {
                            apal[k + 1] = (((7 - k as u16) * a0 + (k as u16) * a1) / 7) as u8;
                        }
                    } else {
                        for k in 1..=4 {
                            apal[k + 1] = (((5 - k as u16) * a0 + (k as u16) * a1) / 5) as u8;
                        }
                        apal[6] = 0;
                        apal[7] = 255;
                    }
                    let mut abits = 0u64;
                    for k in 0..6 {
                        abits |= (raw[bo + 2 + k] as u64) << (k * 8);
                    }
                    let (pal, bits, _) = decode_dxt_color_block(&raw[bo + 8..bo + 16], true);
                    for py in 0..4 {
                        for px in 0..4 {
                            let gx = bx * 4 + px;
                            let gy = by * 4 + py;
                            if gx < w && gy < h {
                                let i = py * 4 + px;
                                let code = ((bits >> (i * 2)) & 3) as usize;
                                let acode = ((abits >> (i * 3)) & 7) as usize;
                                let dst = (gy * w + gx) * 4;
                                rgba[dst..dst + 3].copy_from_slice(&pal[code]);
                                rgba[dst + 3] = apal[acode];
                            }
                        }
                    }
                }
            }
            Some(DecodedBitmap { width, height, rgba })
        }
        // P8_BUMP (17): 8-bit indexed Xbox vector bump map (OpenCE source/bitmaps/bitmaps.c:320 global_vector_palette[256]).
        // Palette entries 0..=248 carry alpha = 0xFF; entries 249..=255 carry alpha = 0x00 (255 = 0x008080FF).
        // Used by Xbox `senv` `_shader_environment_alpha_tested_bit` (`rasterizer_xbox_environment.c:751-765`) for alpha cutouts!
        17 => {
            if raw.len() < w * h {
                return None;
            }
            for y in 0..h {
                for x in 0..w {
                    let si = if swizzled { xbox_swizzle_offset(x as u32, y as u32, width, height) } else { y * w + x };
                    let idx = *raw.get(si).unwrap_or(&255);
                    let dst = (y * w + x) * 4;
                    let a = if idx >= 249 { 0u8 } else { 255u8 };
                    rgba[dst] = 128;
                    rgba[dst + 1] = 128;
                    rgba[dst + 2] = 255;
                    rgba[dst + 3] = a;
                }
            }
            Some(DecodedBitmap { width, height, rgba })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xbox_p8_bump_decodes_open_ce_alpha_cutout() {
        let mut raw = [128u8; 16];
        raw[xbox_swizzle_offset(0, 0, 4, 4)] = 255; // transparent (0x008080FF)
        raw[xbox_swizzle_offset(1, 0, 4, 4)] = 249; // transparent (0x00000000)
        raw[xbox_swizzle_offset(2, 0, 4, 4)] = 248; // opaque (0xFF...)
        let bm = decode_xbox_bitmap(&raw, 4, 4, 17, true).expect("P8_BUMP decode");
        assert_eq!(bm.rgba[0 * 4 + 3], 0);
        assert_eq!(bm.rgba[1 * 4 + 3], 0);
        assert_eq!(bm.rgba[2 * 4 + 3], 255);
    }

    #[test]
    fn xbox_r5g6b5_unswizzle_and_pixel_center_sample() {
        let mut raw = vec![0u8; 4 * 4 * 2];
        let idx = xbox_swizzle_offset(2, 1, 4, 4);
        raw[idx * 2..idx * 2 + 2].copy_from_slice(&0x07E0u16.to_le_bytes());
        let bm = decode_xbox_bitmap(&raw, 4, 4, 6, true).expect("decode r5g6b5");
        assert_eq!(bm.sample_rgb(2.5 / 4.0, 1.5 / 4.0), [0, 255, 0]);
        assert_eq!(bm.sample_rgb(0.1, 0.1), [0, 0, 0]);
    }
}
