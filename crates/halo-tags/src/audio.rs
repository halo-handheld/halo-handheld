//! Xbox Halo CE (v5) `snd!` sound tag extractor (Phase 7.1, 7.8, 7.9).

use crate::HaloMap;

#[derive(Clone, Debug)]
pub struct ExtractedSound {
    pub tag_name: String,
    pub halo_class: i16,
    /// `22050` or `44100`
    pub sample_rate: u32,
    /// `1` (mono) or `2` (stereo)
    pub channels: u8,
    /// `1` = Xbox IMA ADPCM (36 B/block mono, 72 B/block stereo)
    pub compression: i16,
    pub min_dist: f32,
    pub max_dist: f32,
    /// Raw Xbox IMA ADPCM bytes (either permutation 0 for SFX/dialogue, or all permutations chained for music).
    pub adpcm_data: Vec<u8>,
    pub permutation_count: usize,
    /// Retail `snd!` `+0x84` `longest_permutation_length` in milliseconds (exact OpenCE `game_sound.c:542` duration!).
    pub longest_permutation_ms: u32,
}

fn r_u32(buf: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

fn r_i16(buf: &[u8], off: usize) -> Option<i16> {
    let b: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(i16::from_le_bytes(b))
}

fn r_f32(buf: &[u8], off: usize) -> Option<f32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(f32::from_le_bytes(b))
}

/// Extract a single `snd!` tag by exact or substring match (case-insensitive).
/// When `chain_all_perms` is `true` (music loops), concatenates every permutation's ADPCM blocks.
pub fn extract_sound_by_name(
    map: &HaloMap,
    query: &str,
    chain_all_perms: bool,
) -> Option<ExtractedSound> {
    let q_low = query.to_ascii_lowercase();
    // Prefer exact match, else first substring match
    let tag = map
        .tags
        .iter()
        .find(|t| t.class == *b"!dns" && t.path.eq_ignore_ascii_case(&q_low))
        .or_else(|| {
            map.tags
                .iter()
                .find(|t| t.class == *b"!dns" && t.path.to_ascii_lowercase().contains(&q_low))
        })?;

    if tag.data_va < map.magic_delta {
        return None;
    }
    let doff = (tag.data_va - map.magic_delta) as usize;
    if doff + 0xA4 > map.data.len() {
        return None;
    }

    let halo_class = r_i16(&map.data, doff + 0x04)?;
    let sr_enum = r_i16(&map.data, doff + 0x06)?;
    let sample_rate: u32 = if sr_enum == 1 { 44_100 } else { 22_050 };
    let min_dist = r_f32(&map.data, doff + 0x08).unwrap_or(0.0);
    let max_dist = r_f32(&map.data, doff + 0x0C).unwrap_or(0.0);
    let enc_enum = r_i16(&map.data, doff + 0x6C).unwrap_or(0);
    let channels: u8 = if enc_enum == 1 { 2 } else { 1 };
    let compression = r_i16(&map.data, doff + 0x6E).unwrap_or(1);
    let longest_permutation_ms = r_u32(&map.data, doff + 0x84).unwrap_or(0);

    let pr_cnt = r_u32(&map.data, doff + 0x98)? as usize;
    let pr_va = r_u32(&map.data, doff + 0x9C)?;
    if pr_cnt == 0 || pr_va < map.magic_delta {
        return None;
    }
    let pr_off = (pr_va - map.magic_delta) as usize;
    if pr_off + 72 > map.data.len() {
        return None;
    }

    let pm_cnt = r_u32(&map.data, pr_off + 0x3C)? as usize;
    let pm_va = r_u32(&map.data, pr_off + 0x40)?;
    if pm_cnt == 0 || pm_va < map.magic_delta {
        return None;
    }
    let pm_base = (pm_va - map.magic_delta) as usize;

    let block_align: usize = if channels == 2 { 72 } else { 36 };
    let count = if chain_all_perms { pm_cnt } else { 1 };
    let mut adpcm_data = Vec::new();

    for pi in 0..count {
        let pm_off = pm_base + pi * 124;
        if pm_off + 0x54 > map.data.len() {
            break;
        }
        let sz = r_u32(&map.data, pm_off + 0x40).unwrap_or(0) as usize;
        let foff = r_u32(&map.data, pm_off + 0x48).unwrap_or(0) as usize;
        if sz == 0 || foff.checked_add(sz).map_or(true, |e| e > map.data.len()) {
            continue;
        }
        let aligned_sz = (sz / block_align) * block_align;
        if aligned_sz > 0 {
            adpcm_data.extend_from_slice(&map.data[foff..foff + aligned_sz]);
        }
    }

    if adpcm_data.is_empty() {
        return None;
    }

    Some(ExtractedSound {
        tag_name: tag.path.clone(),
        halo_class,
        sample_rate,
        channels,
        compression,
        min_dist,
        max_dist,
        adpcm_data,
        permutation_count: pm_cnt,
        longest_permutation_ms,
    })
}

/// Check whether the `.map` contains dialogue subtitle `ustr` tags (Step 7.10).
pub fn has_dialogue_subtitles(map: &HaloMap) -> bool {
    map.tags.iter().any(|t| {
        if t.class != *b"rtsu" {
            return false;
        }
        let low = t.path.to_ascii_lowercase();
        low.contains("subtitle") || low.contains("dialog")
    })
}

/// Extract all permutations whose name contains `perm_filter` (case-insensitive) chained in order.
/// Used for `ui.map`'s `sound\music\title1\loops` which packs `bat1_end_title`, `halo_orig_title`,
/// and `spooky6_tile` inside one `snd!` tag.
pub fn extract_sound_chain_by_perm_name(
    map: &HaloMap,
    query: &str,
    perm_filter: &str,
) -> Option<ExtractedSound> {
    let q_low = query.to_ascii_lowercase();
    let f_low = perm_filter.to_ascii_lowercase();
    let tag = map
        .tags
        .iter()
        .find(|t| t.class == *b"!dns" && t.path.eq_ignore_ascii_case(&q_low))?;
    if tag.data_va < map.magic_delta {
        return None;
    }
    let doff = (tag.data_va - map.magic_delta) as usize;
    if doff + 0xA4 > map.data.len() {
        return None;
    }
    let halo_class = r_i16(&map.data, doff + 0x04)?;
    let sr_enum = r_i16(&map.data, doff + 0x06)?;
    let sample_rate: u32 = if sr_enum == 1 { 44_100 } else { 22_050 };
    let min_dist = r_f32(&map.data, doff + 0x08).unwrap_or(0.0);
    let max_dist = r_f32(&map.data, doff + 0x0C).unwrap_or(0.0);
    let enc_enum = r_i16(&map.data, doff + 0x6C).unwrap_or(0);
    let channels: u8 = if enc_enum == 1 { 2 } else { 1 };
    let compression = r_i16(&map.data, doff + 0x6E).unwrap_or(1);
    let longest_permutation_ms = r_u32(&map.data, doff + 0x84).unwrap_or(0);

    let pr_cnt = r_u32(&map.data, doff + 0x98)? as usize;
    let pr_va = r_u32(&map.data, doff + 0x9C)?;
    if pr_cnt == 0 || pr_va < map.magic_delta {
        return None;
    }
    let pr_off = (pr_va - map.magic_delta) as usize;
    let pm_cnt = r_u32(&map.data, pr_off + 0x3C)? as usize;
    let pm_va = r_u32(&map.data, pr_off + 0x40)?;
    if pm_cnt == 0 || pm_va < map.magic_delta {
        return None;
    }
    let pm_base = (pm_va - map.magic_delta) as usize;
    let block_align: usize = if channels == 2 { 72 } else { 36 };
    let mut adpcm_data = Vec::new();
    let mut matched = 0usize;

    for pi in 0..pm_cnt {
        let pm_off = pm_base + pi * 124;
        if pm_off + 0x54 > map.data.len() {
            break;
        }
        let name_bytes = &map.data[pm_off..pm_off + 32];
        let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(32);
        let pname = String::from_utf8_lossy(&name_bytes[..end]).to_ascii_lowercase();
        if !pname.contains(&f_low) {
            continue;
        }
        let sz = r_u32(&map.data, pm_off + 0x40).unwrap_or(0) as usize;
        let foff = r_u32(&map.data, pm_off + 0x48).unwrap_or(0) as usize;
        if sz == 0 || foff.checked_add(sz).map_or(true, |e| e > map.data.len()) {
            continue;
        }
        let aligned_sz = (sz / block_align) * block_align;
        if aligned_sz > 0 {
            adpcm_data.extend_from_slice(&map.data[foff..foff + aligned_sz]);
            matched += 1;
        }
    }
    if adpcm_data.is_empty() {
        return None;
    }
    Some(ExtractedSound {
        tag_name: tag.path.clone(),
        halo_class,
        sample_rate,
        channels,
        compression,
        min_dist,
        max_dist,
        adpcm_data,
        permutation_count: matched,
        longest_permutation_ms,
    })
}
