//! Xbox Halo CE `bitm` bitmap decoder & Morton 2D unswizzler (Steps 1.9–1.10).

#[derive(Clone, Debug)]
pub struct DecodedBitmap {
    pub width: u32,
    pub height: u32,
    /// Row-major RGBA8888 pixels (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
}

impl DecodedBitmap {
    /// Sample bilinearly (or nearest at pixel center) in normalized UV `[0, 1]`.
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

/// Compute Xbox 2D Morton/Z-order swizzled texel index for `(x, y)` inside `width x height`.
#[inline]
pub fn xbox_swizzle_offset(x: u32, y: u32, width: u32, height: u32) -> usize {
    let mut off = 0u32;
    let mut mask = 1u32;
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
        let _ = mask;
        mask <<= 1;
    }
    off as usize
}

/// Decode an Xbox Halo CE bitmap entry (`fmt=6` R5G6B5, `fmt=10/11` X8R8G8B8/A8R8G8B8, `fmt=14` DXT1).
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
        // R5G6B5 (16-bit, standard Xbox Halo CE lightmap format!)
        6 => {
            if raw.len() < w * h * 2 {
                return None;
            }
            for y in 0..height {
                for x in 0..width {
                    let src_idx = if swizzled {
                        xbox_swizzle_offset(x, y, width, height)
                    } else {
                        (y * width + x) as usize
                    };
                    let px = u16::from_le_bytes([raw[src_idx * 2], raw[src_idx * 2 + 1]]);
                    let r = (((px >> 11) & 0x1F) * 255 / 31) as u8;
                    let g = (((px >> 5) & 0x3F) * 255 / 63) as u8;
                    let b = ((px & 0x1F) * 255 / 31) as u8;
                    let dst = ((y * width + x) * 4) as usize;
                    rgba[dst] = r;
                    rgba[dst + 1] = g;
                    rgba[dst + 2] = b;
                    rgba[dst + 3] = 255;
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
                    let src_idx = if swizzled {
                        xbox_swizzle_offset(x, y, width, height)
                    } else {
                        (y * width + x) as usize
                    };
                    let o = src_idx * 4;
                    let dst = ((y * width + x) * 4) as usize;
                    rgba[dst] = raw[o + 2];
                    rgba[dst + 1] = raw[o + 1];
                    rgba[dst + 2] = raw[o];
                    rgba[dst + 3] = if fmt == 11 { raw[o + 3] } else { 255 };
                }
            }
            Some(DecodedBitmap { width, height, rgba })
        }
        // DXT1 (14): 4x4 blocks, 8 bytes per block
        14 => {
            let bw = (w + 3) / 4;
            let bh = (h + 3) / 4;
            if raw.len() < bw * bh * 8 {
                return None;
            }
            for by in 0..bh {
                for bx in 0..bw {
                    let bo = (by * bw + bx) * 8;
                    let c0 = u16::from_le_bytes([raw[bo], raw[bo + 1]]);
                    let c1 = u16::from_le_bytes([raw[bo + 2], raw[bo + 3]]);
                    let bits = u32::from_le_bytes([raw[bo + 4], raw[bo + 5], raw[bo + 6], raw[bo + 7]]);
                    let unpack = |c: u16| -> [u8; 3] {
                        [
                            (((c >> 11) & 0x1F) * 255 / 31) as u8,
                            (((c >> 5) & 0x3F) * 255 / 63) as u8,
                            ((c & 0x1F) * 255 / 31) as u8,
                        ]
                    };
                    let p0 = unpack(c0);
                    let p1 = unpack(c1);
                    let pal = if c0 > c1 {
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
                    for py in 0..4 {
                        for px in 0..4 {
                            let gx = bx * 4 + px;
                            let gy = by * 4 + py;
                            if gx < w && gy < h {
                                let code = ((bits >> ((py * 4 + px) * 2)) & 3) as usize;
                                let dst = (gy * w + gx) * 4;
                                rgba[dst..dst + 3].copy_from_slice(&pal[code]);
                                rgba[dst + 3] = 255;
                            }
                        }
                    }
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
    fn xbox_r5g6b5_unswizzle_and_pixel_center_sample() {
        // 4x4 swizzled R5G6B5 bitmap with known color at (x=2, y=1)
        let mut raw = vec![0u8; 4 * 4 * 2];
        let idx = xbox_swizzle_offset(2, 1, 4, 4);
        // Pure green R5G6B5 = 0x07E0
        raw[idx * 2..idx * 2 + 2].copy_from_slice(&0x07E0u16.to_le_bytes());
        let bm = decode_xbox_bitmap(&raw, 4, 4, 6, true).expect("decode r5g6b5");
        let rgb = bm.sample_rgb((2.5) / 4.0, (1.5) / 4.0);
        assert_eq!(rgb, [0, 255, 0]);
        assert_eq!(bm.sample_rgb(0.1, 0.1), [0, 0, 0]);
    }
}
