//! Xbox Halo CE (v5) `font` tag extractor (Phase 10A).

use crate::HaloMap;

#[derive(Clone, Debug)]
pub struct ExtractedGlyph {
    pub code: u16,
    pub advance: i16,
    pub width: u16,
    pub height: u16,
    pub origin_x: i16,
    pub origin_y: i16,
    /// 8-bit anti-aliased alpha pixels (`width * height`).
    pub alpha: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct ExtractedFont {
    pub path: String,
    pub ascent: i16,
    pub descent: i16,
    pub leading_height: i16,
    pub glyphs: Vec<ExtractedGlyph>,
}

fn r_u16(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
fn r_i16(b: &[u8], o: usize) -> Option<i16> {
    Some(i16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
fn r_u32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

/// Extract an authentic Bungie `font` tag (`ui\large_ui`, `ui\small_ui`, `ui\interstate`).
pub fn extract_font(map: &HaloMap, exact_path: &str) -> Option<ExtractedFont> {
    let tag = map
        .tags
        .iter()
        .find(|t| t.class == *b"tnof" && t.path.eq_ignore_ascii_case(exact_path))?;
    if tag.data_va < map.magic_delta {
        return None;
    }
    let mo = (tag.data_va - map.magic_delta) as usize;
    if mo + 0x9C > map.data.len() {
        return None;
    }
    let ascent = r_i16(&map.data, mo + 4)?;
    let descent = r_i16(&map.data, mo + 6)?;
    let leading_height = r_i16(&map.data, mo + 8)?;
    let char_cnt = r_u32(&map.data, mo + 0x7C)? as usize;
    let char_va = r_u32(&map.data, mo + 0x80)?;
    let pix_sz = r_u32(&map.data, mo + 0x88)? as usize;
    let pix_va = r_u32(&map.data, mo + 0x94)?;
    if char_cnt == 0 || char_va < map.magic_delta || pix_va < map.magic_delta {
        return None;
    }
    let co = (char_va - map.magic_delta) as usize;
    let po = (pix_va - map.magic_delta) as usize;
    let pix_slice = map.data.get(po..po.checked_add(pix_sz)?)?;

    let mut glyphs = Vec::with_capacity(char_cnt);
    for ci in 0..char_cnt {
        let eo = co + ci * 20;
        if eo + 20 > map.data.len() {
            break;
        }
        let code = r_u16(&map.data, eo)?;
        let advance = r_i16(&map.data, eo + 2)?;
        let bw = r_i16(&map.data, eo + 4)?.max(0) as u16;
        let bh = r_i16(&map.data, eo + 6)?.max(0) as u16;
        let ox = r_i16(&map.data, eo + 8)?;
        let oy = r_i16(&map.data, eo + 10)?;
        let poff = r_u32(&map.data, eo + 16)? as usize;
        let n = (bw as usize) * (bh as usize);
        let alpha = if n > 0 && poff.checked_add(n).map_or(false, |e| e <= pix_slice.len()) {
            pix_slice[poff..poff + n].to_vec()
        } else {
            Vec::new()
        };
        glyphs.push(ExtractedGlyph {
            code,
            advance,
            width: bw,
            height: bh,
            origin_x: ox,
            origin_y: oy,
            alpha,
        });
    }

    Some(ExtractedFont {
        path: tag.path.clone(),
        ascent,
        descent,
        leading_height,
        glyphs,
    })
}
