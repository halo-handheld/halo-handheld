//! World-object persistence tracker & pixel-size LOD hysteresis state (0 pops, 0 LOD flickers).
//!
//! Tracks every world object by stable ID across frames:
//! - `0..1024`:    static & script-spawned scenery / cutscene placements (`pl_idx`)
//! - `1024..1152`: live animated machines & doors (`1024 + mach_idx`)
//! - `1152..1280`: live floor pickups (`1152 + pk_idx`)
//! - `1280..1312`: live vehicles (`1280 + veh_idx`)
//! - `1312..1344`: live characters / bipeds (`1312 + biped_idx`)

use pack_format::prop_pack::{PackPropLod, MAX_PROP_LODS};

pub const MAX_TRACKED_OBJS: usize = 1536;
const WORDS: usize = MAX_TRACKED_OBJS / 64; // 24 u64 words

pub const OBJ_BASE_SCENERY: usize = 0;
pub const OBJ_BASE_MACHINE: usize = 1024;
pub const OBJ_BASE_PICKUP: usize = 1152;
pub const OBJ_BASE_VEHICLE: usize = 1280;
pub const OBJ_BASE_BIPED: usize = 1312;

#[derive(Clone, Copy, Default)]
pub struct PersistFrameStats {
    pub obj_pops: u32,
    pub obj_skipped: u32,
    pub lod_flickers: u32,
    pub prop_tri_overrun: u32,
}

static mut PREV_VIS: [u64; WORDS] = [0; WORDS];
static mut PREV_DRAWN: [u64; WORDS] = [0; WORDS];
static mut CUR_VIS: [u64; WORDS] = [0; WORDS];
static mut CUR_DRAWN: [u64; WORDS] = [0; WORDS];
/// Persisted detail level per object (kept even while out of view; `0xFF` = uninitialized).
static mut OBJ_LOD: [u8; MAX_TRACKED_OBJS] = [0xFF; MAX_TRACKED_OBJS];
/// Cooldown ticks after a triangle-cap forced downgrade so budget fluctuations never cause LOD flicker.
static mut BUDGET_HOLD: [u8; MAX_TRACKED_OBJS] = [0; MAX_TRACKED_OBJS];
/// 30-frame sliding window bitmask of LOD level changes (bit 0 = changed this frame).
static mut LOD_CHANGE_BITS: [u32; MAX_TRACKED_OBJS] = [0; MAX_TRACKED_OBJS];
static mut PREV_CAM: [f32; 3] = [0.0; 3];
static mut PREV_BSP: u8 = 0xFF;
static mut HAS_PREV_FRAME: bool = false;
static mut FRAME_COUNTER: u32 = 0;
static mut FRAME_LOD_FLICKERS: u32 = 0;
static mut FRAME_PROP_TRI_OVERRUN: u32 = 0;

pub unsafe fn reset() {
    for w in 0..WORDS {
        PREV_VIS[w] = 0;
        PREV_DRAWN[w] = 0;
        CUR_VIS[w] = 0;
        CUR_DRAWN[w] = 0;
    }
    for i in 0..MAX_TRACKED_OBJS {
        OBJ_LOD[i] = 0xFF;
        BUDGET_HOLD[i] = 0;
        LOD_CHANGE_BITS[i] = 0;
    }
    PREV_BSP = 0xFF;
    HAS_PREV_FRAME = false;
    FRAME_COUNTER = 0;
    FRAME_LOD_FLICKERS = 0;
    FRAME_PROP_TRI_OVERRUN = 0;
}

#[inline]
pub unsafe fn frame_number() -> u32 {
    FRAME_COUNTER
}

pub unsafe fn begin_frame(cam_pos: [f32; 3], active_bsp: u8) {
    FRAME_COUNTER = FRAME_COUNTER.wrapping_add(1);
    let dx = cam_pos[0] - PREV_CAM[0];
    let dy = cam_pos[1] - PREV_CAM[1];
    let dz = cam_pos[2] - PREV_CAM[2];
    let cam_jump = !HAS_PREV_FRAME || active_bsp != PREV_BSP || (dx * dx + dy * dy + dz * dz) > 15.0 * 15.0;
    if cam_jump {
        for w in 0..WORDS {
            PREV_VIS[w] = 0;
            PREV_DRAWN[w] = 0;
        }
        for i in 0..MAX_TRACKED_OBJS {
            LOD_CHANGE_BITS[i] = 0;
        }
    }
    for w in 0..WORDS {
        CUR_VIS[w] = 0;
        CUR_DRAWN[w] = 0;
    }
    let mut i = 0usize;
    while i < MAX_TRACKED_OBJS {
        let bits = LOD_CHANGE_BITS[i];
        if bits != 0 {
            LOD_CHANGE_BITS[i] = (bits << 1) & 0x3FFF_FFFF;
        }
        if BUDGET_HOLD[i] > 0 {
            BUDGET_HOLD[i] -= 1;
        }
        i += 1;
    }
    PREV_CAM = cam_pos;
    PREV_BSP = active_bsp;
    HAS_PREV_FRAME = true;
    FRAME_LOD_FLICKERS = 0;
    FRAME_PROP_TRI_OVERRUN = 0;
}

#[inline]
pub unsafe fn mark_visible(obj_id: usize) {
    if obj_id < MAX_TRACKED_OBJS {
        CUR_VIS[obj_id >> 6] |= 1u64 << (obj_id & 63);
    }
}

/// True if this object has changed LOD fewer than 2 times in the last 30 frames (prevents LOD flicker!).
#[inline]
pub unsafe fn can_change_lod(obj_id: usize) -> bool {
    if obj_id < MAX_TRACKED_OBJS {
        LOD_CHANGE_BITS[obj_id].count_ones() < 2
    } else {
        true
    }
}

/// Choose detail level for a prop object from its on-screen size in PSP pixels with 1.1x upward hysteresis.
/// Persists the object's current level across frames even while out of view.
#[inline]
pub unsafe fn select_prop_lod(
    obj_id: usize,
    screen_px: f32,
    lods: &[PackPropLod; MAX_PROP_LODS],
    lod_count: u8,
) -> u8 {
    let max_l = (lod_count as usize).clamp(1, MAX_PROP_LODS) - 1;
    if max_l == 0 {
        return 0;
    }
    let prev = if obj_id < MAX_TRACKED_OBJS { OBJ_LOD[obj_id] } else { 0xFF };
    if prev == 0xFF || (prev as usize) > max_l {
        let mut l = 0usize;
        while l < max_l && screen_px < lods[l].min_px {
            l += 1;
        }
        return l as u8;
    }
    if !can_change_lod(obj_id) {
        return prev;
    }
    let mut l = prev as usize;
    while l < max_l && screen_px < lods[l].min_px {
        l += 1;
    }
    let held = obj_id < MAX_TRACKED_OBJS && BUDGET_HOLD[obj_id] > 0;
    if !held {
        while l > 0 && screen_px > lods[l - 1].min_px * 1.10 {
            l -= 1;
        }
    }
    l as u8
}

/// Choose detail level (`0` = full, `1` = simplified rigid) for a character or vehicle with 1.1x hysteresis.
#[inline]
pub unsafe fn select_shared_lod(obj_id: usize, screen_px: f32, lod1_min_px: f32, has_lod1: bool) -> u8 {
    if !has_lod1 || lod1_min_px <= 0.0 {
        return 0;
    }
    let prev = if obj_id < MAX_TRACKED_OBJS { OBJ_LOD[obj_id] } else { 0xFF };
    if prev == 0xFF || prev > 1 {
        return if screen_px < lod1_min_px { 1 } else { 0 };
    }
    if !can_change_lod(obj_id) {
        return prev;
    }
    if prev == 0 {
        if screen_px < lod1_min_px { 1 } else { 0 }
    } else {
        let held = obj_id < MAX_TRACKED_OBJS && BUDGET_HOLD[obj_id] > 0;
        if !held && screen_px > lod1_min_px * 1.10 { 0 } else { 1 }
    }
}

#[inline]
pub unsafe fn note_budget_downgrade(obj_id: usize) {
    if obj_id < MAX_TRACKED_OBJS {
        BUDGET_HOLD[obj_id] = 30;
    }
}

#[inline]
pub unsafe fn mark_drawn(obj_id: usize, lod: u8) {
    if obj_id < MAX_TRACKED_OBJS {
        CUR_DRAWN[obj_id >> 6] |= 1u64 << (obj_id & 63);
        let prev = OBJ_LOD[obj_id];
        if prev != 0xFF && prev != lod {
            let bits = (LOD_CHANGE_BITS[obj_id] | 1u32) & 0x3FFF_FFFF;
            LOD_CHANGE_BITS[obj_id] = bits;
            if bits.count_ones() > 2 {
                FRAME_LOD_FLICKERS += 1;
            }
        }
        OBJ_LOD[obj_id] = lod;
    }
}

#[inline]
pub unsafe fn add_prop_tri_overrun(overrun: u32) {
    FRAME_PROP_TRI_OVERRUN = FRAME_PROP_TRI_OVERRUN.saturating_add(overrun);
}

pub unsafe fn end_frame() -> PersistFrameStats {
    let mut pops = 0u32;
    let mut skipped = 0u32;
    for w in 0..WORDS {
        let both_vis = PREV_VIS[w] & CUR_VIS[w];
        let flipped = both_vis & (PREV_DRAWN[w] ^ CUR_DRAWN[w]);
        pops += flipped.count_ones();
        let vis_not_drawn = CUR_VIS[w] & !CUR_DRAWN[w];
        skipped += vis_not_drawn.count_ones();
        PREV_VIS[w] = CUR_VIS[w];
        PREV_DRAWN[w] = CUR_DRAWN[w];
    }
    PersistFrameStats {
        obj_pops: pops,
        obj_skipped: skipped,
        lod_flickers: FRAME_LOD_FLICKERS,
        prop_tri_overrun: FRAME_PROP_TRI_OVERRUN,
    }
}
