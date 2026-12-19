//! World-object persistence tracker & rock-solid pixel-size LOD hysteresis state.
//!
//! Tracks every world object by stable ID across frames:
//! - `0..1024`:    static & script-spawned scenery / cutscene placements (`pl_idx`)
//! - `1024..1152`: live animated machines & doors (`1024 + mach_idx`)
//! - `1152..1280`: live floor pickups (`1152 + pk_idx`)
//! - `1280..1312`: live vehicles (`1280 + veh_idx`)
//! - `1312..1344`: live characters / bipeds (`1312 + biped_idx`)
//!
//! Stability invariants:
//! - 1.35x upward hysteresis deadband prevents boundary pulsing while walking/turning.
//! - 90-tick (3.0 s) per-object dwell timer after ANY LOD transition eliminates 1-second thrashing.
//! - Tracks `lod_changes`, `lod_oscillations` (>1 change in 90 frames), `near_lod_downgrades`,
//!   and `near_billboards` for strict 8-pillar harness enforcement.

use pack_format::prop_pack::{PackPropLod, MAX_PROP_LODS};

pub const MAX_TRACKED_OBJS: usize = 1536;
const WORDS: usize = MAX_TRACKED_OBJS / 64; // 24 u64 words
/// Minimum ticks an object stays at its newly chosen LOD before changing again (3.0 s @ 30 Hz).
const LOD_DWELL_TICKS: u8 = 94;
/// Wide upward hysteresis (35%) so walking/camera bob never ping-pongs LOD boundaries.
const UPWARD_HYSTERESIS: f32 = 1.35;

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
    pub lod_changes: u32,
    pub lod_oscillations: u32,
    pub near_lod_downgrades: u32,
    pub near_billboards: u32,
}

static mut PREV_VIS: [u64; WORDS] = [0; WORDS];
static mut PREV_DRAWN: [u64; WORDS] = [0; WORDS];
static mut CUR_VIS: [u64; WORDS] = [0; WORDS];
static mut CUR_DRAWN: [u64; WORDS] = [0; WORDS];
/// Persisted detail level per object (kept even while out of view; `0xFF` = uninitialized).
static mut OBJ_LOD: [u8; MAX_TRACKED_OBJS] = [0xFF; MAX_TRACKED_OBJS];
/// Cooldown ticks after ANY LOD transition or budget downgrade so objects stay rock-solid.
static mut LOD_HOLD: [u8; MAX_TRACKED_OBJS] = [0; MAX_TRACKED_OBJS];
/// Frame number of the previous LOD transition (for 90-frame oscillation detection).
static mut LAST_LOD_CHANGE_FRAME: [u32; MAX_TRACKED_OBJS] = [0; MAX_TRACKED_OBJS];
/// Previous LOD transition direction (+1 = coarser, -1 = finer, 0 = none) so unidirectional L2->L1->L0 approach is not miscounted as oscillation.
static mut LAST_LOD_DIR: [i8; MAX_TRACKED_OBJS] = [0; MAX_TRACKED_OBJS];
/// 30-frame sliding window bitmask of LOD level changes (bit 0 = changed this frame).
static mut LOD_CHANGE_BITS: [u32; MAX_TRACKED_OBJS] = [0; MAX_TRACKED_OBJS];
static mut PREV_CAM: [f32; 3] = [0.0; 3];
static mut PREV_BSP: u8 = 0xFF;
static mut HAS_PREV_FRAME: bool = false;
static mut FRAME_COUNTER: u32 = 0;
static mut FRAME_LOD_FLICKERS: u32 = 0;
static mut FRAME_LOD_CHANGES: u32 = 0;
static mut FRAME_LOD_OSCILLATIONS: u32 = 0;
static mut FRAME_NEAR_LOD_DOWNGRADES: u32 = 0;
static mut FRAME_NEAR_BILLBOARDS: u32 = 0;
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
        LOD_HOLD[i] = 0;
        LAST_LOD_CHANGE_FRAME[i] = 0;
        LAST_LOD_DIR[i] = 0;
        LOD_CHANGE_BITS[i] = 0;
    }
    PREV_BSP = 0xFF;
    HAS_PREV_FRAME = false;
    FRAME_COUNTER = 0;
    FRAME_LOD_FLICKERS = 0;
    FRAME_LOD_CHANGES = 0;
    FRAME_LOD_OSCILLATIONS = 0;
    FRAME_NEAR_LOD_DOWNGRADES = 0;
    FRAME_NEAR_BILLBOARDS = 0;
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
    // Any > 6 wu single-tick camera jump (180 wu/s) is a cutscene cut, checkpoint revert, or teleporter;
    // reset cached LOD & dwell so nearby objects at the new camera position immediately start at crisp LOD0.
    let cam_jump = !HAS_PREV_FRAME || active_bsp != PREV_BSP || (dx * dx + dy * dy + dz * dz) > 6.0 * 6.0;
    if cam_jump {
        for w in 0..WORDS {
            PREV_VIS[w] = 0;
            PREV_DRAWN[w] = 0;
        }
        for i in 0..MAX_TRACKED_OBJS {
            OBJ_LOD[i] = 0xFF;
            LOD_CHANGE_BITS[i] = 0;
            LOD_HOLD[i] = 0;
            LAST_LOD_CHANGE_FRAME[i] = 0;
            LAST_LOD_DIR[i] = 0;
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
        if LOD_HOLD[i] > 0 {
            LOD_HOLD[i] -= 1;
        }
        i += 1;
    }
    PREV_CAM = cam_pos;
    PREV_BSP = active_bsp;
    HAS_PREV_FRAME = true;
    FRAME_LOD_FLICKERS = 0;
    FRAME_LOD_CHANGES = 0;
    FRAME_LOD_OSCILLATIONS = 0;
    FRAME_NEAR_LOD_DOWNGRADES = 0;
    FRAME_NEAR_BILLBOARDS = 0;
    FRAME_PROP_TRI_OVERRUN = 0;
}

#[inline]
pub unsafe fn mark_visible(obj_id: usize) {
    if obj_id < MAX_TRACKED_OBJS {
        CUR_VIS[obj_id >> 6] |= 1u64 << (obj_id & 63);
    }
}

/// True if this object's 90-frame dwell timer has expired and it hasn't changed LOD recently.
#[inline]
pub unsafe fn can_change_lod(obj_id: usize) -> bool {
    if obj_id < MAX_TRACKED_OBJS {
        LOD_HOLD[obj_id] == 0 && LOD_CHANGE_BITS[obj_id].count_ones() == 0
    } else {
        true
    }
}

/// Choose detail level for a prop object from its on-screen size in PSP pixels with 1.35x upward hysteresis
/// and 90-frame dwell stability. Persists the object's current level across frames even while out of view.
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
    while l > 0 && screen_px > lods[l - 1].min_px * UPWARD_HYSTERESIS {
        l -= 1;
    }
    l as u8
}

/// Choose detail level (`0` = full, `1` = simplified rigid) for a character or vehicle with 1.35x hysteresis.
#[inline]
pub unsafe fn current_lod_or_zero(obj_id: usize) -> u8 {
    if obj_id < MAX_TRACKED_OBJS {
        let v = OBJ_LOD[obj_id];
        if v == 0xFF { 0 } else { v }
    } else {
        0
    }
}

#[inline]
pub unsafe fn select_shared_lod(obj_id: usize, screen_px: f32, lod1_min_px: f32, has_lod1: bool) -> u8 {
    if !has_lod1 || lod1_min_px <= 0.0 {
        return 0;
    }
    let eff_min = lod1_min_px.min(28.0);
    let prev = if obj_id < MAX_TRACKED_OBJS { OBJ_LOD[obj_id] } else { 0xFF };
    if prev == 0xFF || prev > 1 {
        return if screen_px < eff_min { 1 } else { 0 };
    }
    if !can_change_lod(obj_id) {
        return prev;
    }
    if prev == 0 {
        if screen_px < eff_min { 1 } else { 0 }
    } else {
        if screen_px > eff_min * UPWARD_HYSTERESIS { 0 } else { 1 }
    }
}

#[inline]
pub unsafe fn note_budget_downgrade(obj_id: usize) {
    if obj_id < MAX_TRACKED_OBJS {
        LOD_HOLD[obj_id] = LOD_DWELL_TICKS;
        LAST_LOD_DIR[obj_id] = 1;
    }
}

#[inline]
pub unsafe fn note_near_lod_downgrade() {
    FRAME_NEAR_LOD_DOWNGRADES = FRAME_NEAR_LOD_DOWNGRADES.saturating_add(1);
}

#[inline]
pub unsafe fn note_near_billboard() {
    FRAME_NEAR_BILLBOARDS = FRAME_NEAR_BILLBOARDS.saturating_add(1);
}

#[inline]
pub unsafe fn mark_drawn(obj_id: usize, lod: u8) {
    if obj_id < MAX_TRACKED_OBJS {
        CUR_DRAWN[obj_id >> 6] |= 1u64 << (obj_id & 63);
        let prev = OBJ_LOD[obj_id];
        if prev != 0xFF && prev != lod {
            FRAME_LOD_CHANGES = FRAME_LOD_CHANGES.saturating_add(1);
            let bits = (LOD_CHANGE_BITS[obj_id] | 1u32) & 0x3FFF_FFFF;
            LOD_CHANGE_BITS[obj_id] = bits;
            if bits.count_ones() > 2 {
                FRAME_LOD_FLICKERS += 1;
            }
            let dir: i8 = if lod > prev { 1 } else { -1 };
            let last_f = LAST_LOD_CHANGE_FRAME[obj_id];
            let last_d = LAST_LOD_DIR[obj_id];
            if last_f != 0 && last_d != 0 && dir != last_d && FRAME_COUNTER.saturating_sub(last_f) < 90 {
                FRAME_LOD_OSCILLATIONS = FRAME_LOD_OSCILLATIONS.saturating_add(1);
            }
            LAST_LOD_CHANGE_FRAME[obj_id] = FRAME_COUNTER;
            LAST_LOD_DIR[obj_id] = dir;
            LOD_HOLD[obj_id] = LOD_DWELL_TICKS;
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
        lod_changes: FRAME_LOD_CHANGES,
        lod_oscillations: FRAME_LOD_OSCILLATIONS,
        near_lod_downgrades: FRAME_NEAR_LOD_DOWNGRADES,
        near_billboards: FRAME_NEAR_BILLBOARDS,
    }
}
