//! Pure `#![no_std]` Xbox IMA ADPCM decoder and encoder (Phase 7.1, 7.2, 7.4).
//!
//! Shared directly between `halo-cook`, host unit tests, and `halo-psp` so the
//! cooked bank decoder and the PSP mixer produce bit-exact identical samples.
//!
//! Xbox IMA ADPCM block layout:
//! - Mono block: 36 bytes -> 65 `i16` samples
//!   - `[0..2]`: `i16` LE initial predictor (also sample 0)
//!   - `[2]`: `u8` initial step index (`0..=88`)
//!   - `[3]`: reserved (`0`)
//!   - `[4..36]`: 32 bytes = 64 4-bit nibbles (low nibble first, then high nibble)
//! - Stereo block: 72 bytes -> 65 stereo pairs (`[L, R]` interleaved = 130 `i16` samples)
//!   - `[0..4]`: Left header (`pred: i16`, `idx: u8`, `0`)
//!   - `[4..8]`: Right header (`pred: i16`, `idx: u8`, `0`)
//!   - `[8..72]`: 8 chunks of `[4 bytes Left (8 nibbles), 4 bytes Right (8 nibbles)]`

pub const XBOX_ADPCM_MONO_BLOCK_BYTES: usize = 36;
pub const XBOX_ADPCM_STEREO_BLOCK_BYTES: usize = 72;
pub const XBOX_ADPCM_BLOCK_SAMPLES: usize = 65;

const INDEX_TABLE: [i8; 16] = [
    -1, -1, -1, -1, 2, 4, 6, 8,
    -1, -1, -1, -1, 2, 4, 6, 8,
];

const STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31,
    34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143,
    157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658,
    724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024,
    3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899,
    15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

#[inline(always)]
fn step_decode(pred: &mut i32, idx: &mut i32, nib: u8) -> i16 {
    let step = unsafe { *STEP_TABLE.get_unchecked(*idx as usize) };
    let n = nib as i32;
    let diff = (step >> 3)
        + ((step >> 2) & -(n & 1))
        + ((step >> 1) & -((n >> 1) & 1))
        + (step & -((n >> 2) & 1));
    let sign_mask = -((n >> 3) & 1);
    let signed_diff = (diff ^ sign_mask) - sign_mask;
    let p = (*pred + signed_diff).clamp(-32768, 32767);
    *pred = p;
    *idx = (*idx + unsafe { *INDEX_TABLE.get_unchecked((n & 15) as usize) as i32 }).clamp(0, 88);
    p as i16
}

#[inline]
fn initial_step_index(s0: i16, s1: i16) -> i32 {
    let d = ((s1 as i32) - (s0 as i32)).abs();
    let mut best = 0i32;
    let mut i = 0usize;
    while i < STEP_TABLE.len() {
        if STEP_TABLE[i] <= d {
            best = i as i32;
        } else {
            break;
        }
        i += 1;
    }
    best.clamp(0, 88)
}

#[inline(always)]
fn step_encode(sample: i16, pred: &mut i32, idx: &mut i32) -> u8 {
    let step = STEP_TABLE[*idx as usize];
    let mut delta = (sample as i32) - *pred;
    let mut nib: u8 = 0;
    if delta < 0 {
        nib = 8;
        delta = -delta;
    }
    let mut diff = step >> 3;
    if delta >= step {
        nib |= 4;
        delta -= step;
        diff += step;
    }
    let half = step >> 1;
    if delta >= half {
        nib |= 2;
        delta -= half;
        diff += half;
    }
    let quarter = step >> 2;
    if delta >= quarter {
        nib |= 1;
        diff += quarter;
    }
    if (nib & 8) != 0 {
        *pred -= diff;
    } else {
        *pred += diff;
    }
    if *pred > 32767 {
        *pred = 32767;
    } else if *pred < -32768 {
        *pred = -32768;
    }
    *idx += INDEX_TABLE[nib as usize] as i32;
    if *idx < 0 {
        *idx = 0;
    } else if *idx > 88 {
        *idx = 88;
    }
    nib
}

/// Decode one 36-byte mono Xbox IMA ADPCM block into 65 `i16` samples.
#[inline]
pub fn decode_mono_block(block: &[u8; XBOX_ADPCM_MONO_BLOCK_BYTES], out: &mut [i16; XBOX_ADPCM_BLOCK_SAMPLES]) {
    let mut pred = i16::from_le_bytes([block[0], block[1]]) as i32;
    let mut idx = (block[2] as i32).clamp(0, 88);
    out[0] = pred as i16;
    let mut o = 1usize;
    let mut i = 4usize;
    while i < 36 {
        let b = block[i];
        out[o] = step_decode(&mut pred, &mut idx, b & 0x0F);
        out[o + 1] = step_decode(&mut pred, &mut idx, (b >> 4) & 0x0F);
        o += 2;
        i += 1;
    }
}

/// Decode one 72-byte stereo Xbox IMA ADPCM block into 65 left + 65 right `i16` samples.
#[inline]
pub fn decode_stereo_block(
    block: &[u8; XBOX_ADPCM_STEREO_BLOCK_BYTES],
    out_l: &mut [i16; XBOX_ADPCM_BLOCK_SAMPLES],
    out_r: &mut [i16; XBOX_ADPCM_BLOCK_SAMPLES],
) {
    let mut lp = i16::from_le_bytes([block[0], block[1]]) as i32;
    let mut li = (block[2] as i32).clamp(0, 88);
    let mut rp = i16::from_le_bytes([block[4], block[5]]) as i32;
    let mut ri = (block[6] as i32).clamp(0, 88);
    out_l[0] = lp as i16;
    out_r[0] = rp as i16;
    let mut o = 1usize;
    let mut chunk = 0usize;
    while chunk < 8 {
        let base = 8 + chunk * 8;
        let mut j = 0usize;
        while j < 4 {
            let bl = block[base + j];
            out_l[o + j * 2] = step_decode(&mut lp, &mut li, bl & 0x0F);
            out_l[o + j * 2 + 1] = step_decode(&mut lp, &mut li, (bl >> 4) & 0x0F);
            let br = block[base + 4 + j];
            out_r[o + j * 2] = step_decode(&mut rp, &mut ri, br & 0x0F);
            out_r[o + j * 2 + 1] = step_decode(&mut rp, &mut ri, (br >> 4) & 0x0F);
            j += 1;
        }
        o += 8;
        chunk += 1;
    }
}

/// Encode 65 mono `i16` samples into one 36-byte Xbox IMA ADPCM block.
/// Pass `state_idx` across consecutive blocks for smooth step continuity.
pub fn encode_mono_block(
    samples: &[i16; XBOX_ADPCM_BLOCK_SAMPLES],
    state_idx: &mut i32,
    out: &mut [u8; XBOX_ADPCM_MONO_BLOCK_BYTES],
) {
    let mut pred = samples[0] as i32;
    let mut idx = if *state_idx <= 0 { initial_step_index(samples[0], samples[1]) } else { (*state_idx).clamp(0, 88) };
    let p_bytes = (pred as i16).to_le_bytes();
    out[0] = p_bytes[0];
    out[1] = p_bytes[1];
    out[2] = idx as u8;
    out[3] = 0;
    let mut i = 0usize;
    while i < 32 {
        let s0 = samples[1 + i * 2];
        let s1 = samples[1 + i * 2 + 1];
        let n0 = step_encode(s0, &mut pred, &mut idx);
        let n1 = step_encode(s1, &mut pred, &mut idx);
        out[4 + i] = (n0 & 0x0F) | ((n1 & 0x0F) << 4);
        i += 1;
    }
    *state_idx = idx;
}

/// Encode 65 left + 65 right `i16` samples into one 72-byte stereo Xbox IMA ADPCM block.
pub fn encode_stereo_block(
    samples_l: &[i16; XBOX_ADPCM_BLOCK_SAMPLES],
    samples_r: &[i16; XBOX_ADPCM_BLOCK_SAMPLES],
    state_idx_l: &mut i32,
    state_idx_r: &mut i32,
    out: &mut [u8; XBOX_ADPCM_STEREO_BLOCK_BYTES],
) {
    let mut lp = samples_l[0] as i32;
    let mut li = if *state_idx_l <= 0 { initial_step_index(samples_l[0], samples_l[1]) } else { (*state_idx_l).clamp(0, 88) };
    let mut rp = samples_r[0] as i32;
    let mut ri = if *state_idx_r <= 0 { initial_step_index(samples_r[0], samples_r[1]) } else { (*state_idx_r).clamp(0, 88) };
    let lb = (lp as i16).to_le_bytes();
    let rb = (rp as i16).to_le_bytes();
    out[0] = lb[0];
    out[1] = lb[1];
    out[2] = li as u8;
    out[3] = 0;
    out[4] = rb[0];
    out[5] = rb[1];
    out[6] = ri as u8;
    out[7] = 0;
    let mut chunk = 0usize;
    while chunk < 8 {
        let base = 8 + chunk * 8;
        let sample_base = 1 + chunk * 8;
        let mut j = 0usize;
        while j < 4 {
            let nl0 = step_encode(samples_l[sample_base + j * 2], &mut lp, &mut li);
            let nl1 = step_encode(samples_l[sample_base + j * 2 + 1], &mut lp, &mut li);
            out[base + j] = (nl0 & 0x0F) | ((nl1 & 0x0F) << 4);
            let nr0 = step_encode(samples_r[sample_base + j * 2], &mut rp, &mut ri);
            let nr1 = step_encode(samples_r[sample_base + j * 2 + 1], &mut rp, &mut ri);
            out[base + 4 + j] = (nr0 & 0x0F) | ((nr1 & 0x0F) << 4);
            j += 1;
        }
        chunk += 1;
    }
    *state_idx_l = li;
    *state_idx_r = ri;
}


/// Fused bit-exact mono Xbox IMA ADPCM decode + Q15 stereo accumulation into `acc` (`[L0, R0, L1, R1, ...]`).
/// Identical sample-for-sample to `decode_mono_block` followed by `(s * gain_q15) >> 15`, with zero intermediate buffer writes.
#[inline]
pub fn decode_mix_mono_block_q15(
    block: &[u8; XBOX_ADPCM_MONO_BLOCK_BYTES],
    acc: &mut [i32],
    left_q15: i32,
    right_q15: i32,
) {
    debug_assert!(acc.len() >= XBOX_ADPCM_BLOCK_SAMPLES * 2);
    let mut pred = i16::from_le_bytes([block[0], block[1]]) as i32;
    let mut idx = (block[2] as i32).clamp(0, 88);
    unsafe {
        let mut dst = acc.as_mut_ptr();
        *dst += (pred * left_q15) >> 15;
        *dst.add(1) += (pred * right_q15) >> 15;
        dst = dst.add(2);
        let mut i = 4usize;
        while i < 36 {
            let b = *block.get_unchecked(i);
            let s0 = step_decode(&mut pred, &mut idx, b & 0x0F) as i32;
            *dst += (s0 * left_q15) >> 15;
            *dst.add(1) += (s0 * right_q15) >> 15;
            let s1 = step_decode(&mut pred, &mut idx, (b >> 4) & 0x0F) as i32;
            *dst.add(2) += (s1 * left_q15) >> 15;
            *dst.add(3) += (s1 * right_q15) >> 15;
            dst = dst.add(4);
            i += 1;
        }
    }
}
