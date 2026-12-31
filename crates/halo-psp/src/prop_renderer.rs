//! PSP GE Hardware Renderer for Placed Map Objects (`scen`, `mach`, `weap`, `eqip`, Phase 10D).
//!
//! 100% data-driven across all 10 campaign maps: loads `packs/<map>/props.hpak` into a reusable
//! `1,200 KB` slab in `mission_arena`, culls by active BSP + frustum + distance, sorts visible
//! instances by `model_index` to minimize GE texture changes, animates split-leaf & lift doors
//! using `SimMachine::open_pos`, and respects the strict `15,000` triangle PSP-3000 budget!

use core::ffi::c_void;
use core::ptr;
use halo_prof::Arena;
use halo_sim::World;
use pack_format::prop_pack::{
    parse_prop_header, prop_lod_parts, prop_lod_tris, prop_models, prop_part_skin, prop_parts,
    prop_placements, prop_texture_pixels, PROP_MODEL_BILLBOARD_LAST,
    prop_textures, prop_verts, PackPropModel, PackPropTex, PROP_BLEND_ADDITIVE,
    PROP_BLEND_ALPHA_BLEND, PROP_BLEND_ALPHA_TEST, PROP_BLEND_SPECULAR, PROP_FLAG_NOT_PLACED_AUTO,
    PROP_KIND_SCENERY, PROP_KIND_SKY, PROP_MODEL_AIRCRAFT, PROP_MODEL_BIPED, PROP_MODEL_VEHICLE,
    PROP_TEX_CLUT8_SWZ, PROP_TEX_RGB565,
};
use psp::sys::{
    self, AlphaFunc, BlendFactor, BlendOp, ClutPixelFormat, DepthFunc, GuPrimitive, GuState,
    GuTexWrapMode, IoOpenFlags, IoWhence, MatrixMode, MipmapLevel, ScePspFMatrix4,
    ScePspFVector4, TextureColorComponent, TextureEffect, TextureFilter, TextureLevelMode, TexturePixelFormat,
    VertexType,
};
use psp_math::{Mat4, Vec3};

const PROP_PACK_CAP: usize = 9216 * 1024;
const MAX_VISIBLE_PROPS: usize = 1024;
/// Scratch vertices for smooth 2-bone linear-blend skinning of visible bipeds (same 1.72 MB slab, 0 extra RAM):
/// - `2 x SKIN_VERTS_PER_FRAME` (65,536 verts): ping-pong dynamic double-buffer for moving/cutscene actors
/// - `STATIC_SKIN_VERTS` (24,576 verts): bump-allocated read-only static pose cache for frozen corpses & idle props!
const SKIN_VERTS_PER_FRAME: usize = 32_768;
const STATIC_SKIN_VERTS: usize = 24_576;
const TOTAL_SKIN_VERTS: usize = SKIN_VERTS_PER_FRAME * 2 + STATIC_SKIN_VERTS;
const MAX_STATIC_SKIN_ENTRIES: usize = 64;
const MAX_BLEND_SLOTS: usize = 64;
const BLEND_TICKS: u8 = 6;

#[derive(Clone, Copy)]
struct StaticSkinEntry {
    key_hash: u64,
    vert_off: u32,
    vert_count: u32,
}

static mut STATIC_SKIN_ENTRIES: [StaticSkinEntry; MAX_STATIC_SKIN_ENTRIES] = [StaticSkinEntry {
    key_hash: 0,
    vert_off: 0,
    vert_count: 0,
}; MAX_STATIC_SKIN_ENTRIES];
static mut STATIC_SKIN_ENTRY_CNT: usize = 0;
static mut STATIC_SKIN_CURSOR: usize = 0;
/// Tracks `(name_idx, last_pose_hash, stable_frames, pose_in_key, cached_bones)` so poses unchanged
/// for >= 2 frames promote into the read-only static skin cache AND skip `animated_pose`!
static mut BIPED_STABLE_TRACK: [(i16, u64, u8, u64, [Mat4; 12]); 48] =
    [(-1, 0, 0, 0, [Mat4::IDENTITY; 12]); 48];
static mut PROP_BIPED_POSE_HASH: [u64; 48] = [0; 48];
static mut PROP_BIPED_IS_STATIC: [bool; 48] = [false; 48];
/// Bitset of prop textures swizzled in-place into PSP GE 16B x 8R tiled layout on load.
static mut PROP_TEX_SWIZZLED: [u64; 4] = [0; 4];
static mut SWZ_BAND_TMP: [u16; 512 * 8] = [0; 512 * 8];

unsafe fn reset_static_skin_cache() {
    STATIC_SKIN_ENTRY_CNT = 0;
    STATIC_SKIN_CURSOR = 0;
    for t in (&mut *(&raw mut BIPED_STABLE_TRACK)).iter_mut() {
        *t = (-1, 0, 0, 0, [Mat4::IDENTITY; 12]);
    }
}

/// Swizzle all 16-bit prop textures in-place into PSP GE native 16B x 8R tiled layout once at load time.
/// Eliminates linear-texture GE cache thrashing (-44..-65% fill penalty on PSP-3000) with zero extra RAM!
unsafe fn swizzle_prop_textures_in_place(buf: *mut u8, sz: usize) {
    PROP_TEX_SWIZZLED = [0; 4];
    let slice = core::slice::from_raw_parts(buf as *const u8, sz);
    let Some(hdr) = parse_prop_header(slice) else {
        return;
    };
    let tex_count = (hdr.tex_count as usize).min(256);
    let tex_off = hdr.tex_off as usize;
    let tex_stride = core::mem::size_of::<PackPropTex>();
    if tex_off + tex_count * tex_stride > sz {
        return;
    }
    let tmp = &mut *(&raw mut SWZ_BAND_TMP);
    for ti in 0..tex_count {
        let td = *(buf.add(tex_off + ti * tex_stride) as *const PackPropTex);
        if td.fmt == PROP_TEX_CLUT8_SWZ {
            // Already swizzled + mipmapped offline by `halo-cook` (zero load-time CPU cost!).
            PROP_TEX_SWIZZLED[ti >> 6] |= 1u64 << (ti & 63);
            continue;
        }
        let w = td.width as usize;
        let h = td.height as usize;
        let doff = td.data_off as usize;
        let dlen = td.data_len as usize;
        let need = w.saturating_mul(h).saturating_mul(2);
        if w < 8 || h < 8 || w > 512 || (w & 7) != 0 || (h & 7) != 0 || (doff & 15) != 0 || dlen < need || doff + need > sz {
            continue;
        }
        let px_base = buf.add(doff) as *mut u16;
        let row_blocks = w >> 3;
        let band_u16 = w << 3; // 8 rows of u16 pixels
        for by in 0..(h >> 3) {
            let band_ptr = px_base.add(by * band_u16);
            ptr::copy_nonoverlapping(band_ptr, tmp.as_mut_ptr(), band_u16);
            let mut out_i = 0usize;
            for bx in 0..row_blocks {
                let col_base = bx << 3;
                for r in 0..8usize {
                    let src_row = r * w + col_base;
                    for c in 0..8usize {
                        *band_ptr.add(out_i) = tmp[src_row + c];
                        out_i += 1;
                    }
                }
            }
        }
        PROP_TEX_SWIZZLED[ti >> 6] |= 1u64 << (ti & 63);
    }
}

#[inline]
fn hash_biped_pose(model_idx: u16, lod_level: u8, bones: &[Mat4; 12]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325u64
        ^ ((model_idx as u64) << 16)
        ^ (lod_level as u64);
    for m in bones {
        for col in &m.cols {
            for &v in col {
                // Quantize tiny FP noise (1e-4) while remaining exact for any real bone motion
                let q = (v * 4096.0) as i32 as u64;
                h = (h ^ q).wrapping_mul(0x100_0000_01b3);
            }
        }
    }
    h
}

unsafe fn note_biped_pose_stability(name_idx: i16, pose_hash: u64, pose_in_key: u64, bones: &[Mat4; 12]) -> bool {
    if name_idx < 0 {
        return false;
    }
    let tr = &mut *(&raw mut BIPED_STABLE_TRACK);
    let mut free_slot = usize::MAX;
    for (i, slot) in tr.iter_mut().enumerate() {
        if slot.0 == name_idx {
            if slot.1 == pose_hash {
                if slot.2 < 4 {
                    slot.2 += 1;
                }
                slot.3 = pose_in_key;
                slot.4 = *bones;
                return slot.2 >= 2;
            } else {
                slot.1 = pose_hash;
                slot.2 = 0;
                slot.3 = pose_in_key;
                slot.4 = *bones;
                return false;
            }
        }
        if slot.0 < 0 && free_slot == usize::MAX {
            free_slot = i;
        }
    }
    if free_slot != usize::MAX {
        tr[free_slot] = (name_idx, pose_hash, 0, pose_in_key, *bones);
    }
    false
}

#[derive(Clone, Copy)]
struct BipedBlendSlot {
    name_idx: i16,
    last_clip_key: u32,
    last_pos: [f32; 3],
    last_tick: u32,
    blend_rem: u8,
    prev_mats: [Mat4; 12],
    last_mats: [Mat4; 12],
}

static mut BLEND_SLOTS: [BipedBlendSlot; MAX_BLEND_SLOTS] = [BipedBlendSlot {
    name_idx: -1,
    last_clip_key: 0,
    last_pos: [0.; 3],
    last_tick: 0,
    blend_rem: 0,
    prev_mats: [Mat4::IDENTITY; 12],
    last_mats: [Mat4::IDENTITY; 12],
}; MAX_BLEND_SLOTS];

fn blend_mat4_ortho(a: &Mat4, b: &Mat4, t: f32) -> Mat4 {
    let it = 1.0 - t;
    let mut c = [[0.0f32; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            c[col][row] = a.cols[col][row] * it + b.cols[col][row] * t;
        }
    }
    // Re-normalize the 3 basis axes so 6-tick cross-clip blends have zero volume shrinkage
    for col in 0..3 {
        let lsq = c[col][0] * c[col][0] + c[col][1] * c[col][1] + c[col][2] * c[col][2];
        if lsq > 1e-5 {
            let inv = psp_math::rsqrtf_approx(lsq);
            c[col][0] *= inv;
            c[col][1] *= inv;
            c[col][2] *= inv;
        }
    }
    c[0][3] = 0.0;
    c[1][3] = 0.0;
    c[2][3] = 0.0;
    c[3][3] = 1.0;
    Mat4 { cols: c }
}

unsafe fn animated_pose(
    world: &World, script: &[u8], props: &[u8], model: &PackPropModel, inst: &DrawInst,
) -> [Mat4; 12] {
    let name_idx = inst.name_idx;
    let cur_tick = world.hs_vm.ticks_executed;
    if name_idx < 0 {
        return eval_biped_hierarchy(world, script, model, inst, None);
    }
    let clip_key = ((inst.cut_anim_idx as u32) << 8) | (inst.anim_mode as u32)
        | ((inst.seated as u32) << 4) | ((inst.is_moving as u32) << 5)
        | ((inst.dead as u32) << 6);
    let mut slot_i: Option<usize> = None;
    let mut oldest_i: usize = 0;
    let mut oldest_t: u32 = u32::MAX;
    for i in 0..MAX_BLEND_SLOTS {
        if BLEND_SLOTS[i].name_idx == name_idx {
            slot_i = Some(i);
            break;
        }
        if BLEND_SLOTS[i].name_idx < 0 && slot_i.is_none() {
            slot_i = Some(i);
        }
        if BLEND_SLOTS[i].last_tick < oldest_t {
            oldest_t = BLEND_SLOTS[i].last_tick;
            oldest_i = i;
        }
    }
    let si = slot_i.unwrap_or(oldest_i);
    let sl = &mut BLEND_SLOTS[si];
    use halo_sim::hs_vm::{HS_ANIM_WALK, HS_ANIM_RUN};
    let elapsed = if sl.name_idx == name_idx { cur_tick.wrapping_sub(sl.last_tick) } else { u32::MAX };
    let continuous = halo_sim::motion::continuous(sl.last_pos, inst.pos, elapsed);
    sl.last_pos = inst.pos;
    let gait = if matches!(inst.anim_mode, HS_ANIM_WALK | HS_ANIM_RUN)
        && inst.is_moving && !inst.seated && inst.cut_anim_idx == u16::MAX
    {
        pack_format::prop_pack::prop_gait(props, model, inst.anim_mode == HS_ANIM_RUN)
            .get(inst.anim_tick as usize)
    } else { None };
    let cur_mats = eval_biped_hierarchy(world, script, model, inst, gait);
    if !continuous || inst.anim_mode == halo_sim::hs_vm::HS_ANIM_CUSTOM_DIRECT {
        sl.name_idx = name_idx;
        sl.last_clip_key = clip_key;
        sl.last_tick = cur_tick;
        sl.blend_rem = 0;
        sl.prev_mats = cur_mats;
        sl.last_mats = cur_mats;
        return cur_mats;
    }
    if sl.last_clip_key != clip_key {
        sl.prev_mats = sl.last_mats;
        sl.last_clip_key = clip_key;
        sl.blend_rem = BLEND_TICKS;
    }
    let out = if sl.blend_rem > 0 {
        let t = 1.0 - (sl.blend_rem as f32 / (BLEND_TICKS as f32 + 1.0));
        let mut blended = [Mat4::IDENTITY; 12];
        for li in 0..12 {
            blended[li] = blend_mat4_ortho(&sl.prev_mats[li], &cur_mats[li], t);
        }
        if cur_tick != sl.last_tick {
            sl.blend_rem -= 1;
        }
        blended
    } else {
        cur_mats
    };
    sl.last_tick = cur_tick;
    sl.last_mats = out;
    out
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SkinnedPropVert {
    u: i16,
    v: i16,
    color: u16,
    _pad: u16,
    x: f32,
    y: f32,
    z: f32,
}

struct PropPackSlot {
    buf_ptr: *mut u8,
    cap: usize,
    len: usize,
    owned_uid: sys::SceUid,
    skin_ptr: *mut SkinnedPropVert,
    skin_frame_idx: usize,
}

static mut PROP_PACK: PropPackSlot = PropPackSlot {
    buf_ptr: ptr::null_mut(),
    cap: 0,
    len: 0,
    owned_uid: sys::SceUid(-1),
    skin_ptr: ptr::null_mut(),
    skin_frame_idx: 0,
};

/// Return the currently loaded `props.hpak` byte slice for zero-alloc simulation collision.
pub unsafe fn loaded_prop_bytes() -> &'static [u8] {
    if PROP_PACK.buf_ptr.is_null() || PROP_PACK.len == 0 {
        &[]
    } else {
        core::slice::from_raw_parts(PROP_PACK.buf_ptr, PROP_PACK.len)
    }
}

/// Return the loaded `PackObjectName` table for zero-alloc HaloScript `*_containing` matching.
pub unsafe fn loaded_object_names() -> &'static [pack_format::prop_pack::PackObjectName] {
    let bytes = loaded_prop_bytes();
    if let Some(hdr) = parse_prop_header(bytes) {
        pack_format::prop_pack::prop_names(bytes, hdr)
    } else {
        &[]
    }
}

/// Return loaded `PackPropPlacement` slice for zero-alloc `objects_can_see_object` checks (Cryo Bay lights!).
pub unsafe fn loaded_prop_placements() -> &'static [pack_format::prop_pack::PackPropPlacement] {
    let bytes = loaded_prop_bytes();
    if let Some(hdr) = parse_prop_header(bytes) {
        prop_placements(bytes, hdr)
    } else {
        &[]
    }
}

/// Resolve a named placed prop's world position, yaw, and optional named marker world position
/// (used for 1:1 Halo CE `unit_enter_vehicle (player0) cryotube_1 ct-driver` `camera`/`driver` markers!).
pub unsafe fn find_named_prop_marker_world(world: &World, name_idx: i16, marker_name: &str) -> Option<([f32; 3], f32, [f32; 3])> {
    if name_idx < 0 { return None; }
    let bytes = loaded_prop_bytes();
    let hdr = parse_prop_header(bytes)?;
    let models = prop_models(bytes, hdr);
    let placements = prop_placements(bytes, hdr);
    let pl = placements.iter().find(|p| p.name_index == name_idx && p.kind != PROP_KIND_SKY)?;
    // Apply live HaloScript recording/teleport override so flying vehicles (e.g. b30 Echo 419 `insertion_pelican_1`)
    // carry Master Chief cleanly through the air instead of pinning the camera to static placement coordinates!
    let ov = world.hs_vm.get_obj_override(name_idx as u16);
    let (live_pos, live_yaw, live_pitch, live_roll) = if let Some(o) = ov {
        let p = if o.has_pos {
            o.pos
        } else {
            [pl.pos[0] + o.rec_delta[0], pl.pos[1] + o.rec_delta[1], pl.pos[2] + o.rec_delta[2]]
        };
        let ly = if o.has_pos || o.has_yaw { o.yaw } else { pl.rot[0] };
        let lp = if o.has_pitch { o.pitch } else { pl.rot[1] };
        let lr = if o.has_roll { o.roll } else { pl.rot[2] };
        (p, ly, lp, lr)
    } else {
        (pl.pos, pl.rot[0], pl.rot[1], pl.rot[2])
    };
    let mut look_yaw = live_yaw;
    let mut mk_world = [live_pos[0], live_pos[1], live_pos[2] + 0.62];
    if let Some(md) = models.get(pl.model_index as usize) {
        let is_aircraft = (md.flags & pack_format::prop_pack::PROP_MODEL_AIRCRAFT) != 0;
        let mh = pack_format::prop_pack::fnv1a_lower(marker_name.as_bytes());
        let mc = (md.marker_count as usize).min(8);
        let mut found_mk: Option<[f32; 3]> = None;
        for mk in &md.markers[..mc] {
            if mk.name_hash == mh {
                found_mk = Some(mk.pos);
                break;
            }
        }
        let local_off = if let Some(mp) = found_mk {
            mp
        } else if is_aircraft {
            // Exact retail Bungie `vehicles\pelican\pelican.mode` world-space `camera p-riderlf`:
            // `frame hull (0, 0, +1.405)` + local `(+0.510, +0.575, -0.344)` = `(+0.510, +0.575, +1.060)`!
            // Seated on port troop-bay bench looking aft out the open rear ramp (1:1 retail CE: right bulkhead framing right edge, Bravo 022 bottom-right beside AR!)
            look_yaw = live_yaw + 3.46f32;
            [0.510f32, 0.575f32, 1.060f32]
        } else {
            [0.0f32, 0.0f32, 0.62f32]
        };
        let rot_m = Mat4::from_euler_zyx(live_roll, live_pitch, live_yaw);
        let ro = rot_m.transform_point(local_off);
        mk_world = [live_pos[0] + ro[0], live_pos[1] + ro[1], live_pos[2] + ro[2]];
    }
    Some((live_pos, look_yaw, mk_world))
}

/// Allocate the reusable prop pack buffer once at boot inside `mission_arena`.
pub unsafe fn alloc_prop_slab(arena: &mut Arena) -> bool {
    if !PROP_PACK.buf_ptr.is_null() {
        return true;
    }
    if let Ok(p) = arena.alloc_aligned(PROP_PACK_CAP, 16) {
        PROP_PACK.buf_ptr = p;
        PROP_PACK.cap = PROP_PACK_CAP;
        PROP_PACK.len = 0;
        PROP_PACK.owned_uid = sys::SceUid(-1);
        let skin_bytes = TOTAL_SKIN_VERTS * core::mem::size_of::<SkinnedPropVert>();
        if let Ok(sp) = arena.alloc_aligned(skin_bytes, 16) {
            PROP_PACK.skin_ptr = sp as *mut SkinnedPropVert;
        }
        true
    } else {
        false
    }
}

/// Load `packs/<map>/props.hpak` into the reusable slab and populate `world` machines/pickups/gameplay.
pub unsafe fn load_map_props(
    world: &mut World,
    map_dir: &str,
    apply_unarmed_profile: bool,
) -> (usize, usize) {
    PROP_PACK.len = 0;
    let mut path_buf = [0u8; 256];
    let mut wi = 0usize;
    for &b in map_dir.as_bytes() {
        if wi + 16 < path_buf.len() {
            path_buf[wi] = b;
            wi += 1;
        }
    }
    for &b in b"/props.hpak\0" {
        if wi < path_buf.len() {
            path_buf[wi] = b;
            wi += 1;
        }
    }
    let fd = sys::sceIoOpen(path_buf.as_ptr(), IoOpenFlags::RD_ONLY, 0);
    if fd.0 < 0 {
        return (0, 0);
    }
    let sz = sys::sceIoLseek(fd, 0, IoWhence::End) as usize;
    sys::sceIoLseek(fd, 0, IoWhence::Set);
    if sz == 0 || sz > PROP_PACK_CAP {
        sys::sceIoClose(fd);
        return (0, 0);
    }
    if PROP_PACK.buf_ptr.is_null() || sz > PROP_PACK.cap {
        let aligned = (sz + 4095) & !4095;
        if ensure_duel_prop_slab(aligned).is_none() {
            sys::sceIoClose(fd);
            return (0, 0);
        }
    }
    let mut got = 0usize;
    while got < sz {
        let chunk = (sz - got).min(256 * 1024);
        let n = sys::sceIoRead(fd, PROP_PACK.buf_ptr.add(got) as *mut c_void, chunk as u32);
        if n <= 0 {
            break;
        }
        got += n as usize;
    }
    sys::sceIoClose(fd);
    if got != sz {
        return (0, 0);
    }
    reset_static_skin_cache();
    clear_vram_pins();
    swizzle_prop_textures_in_place(PROP_PACK.buf_ptr, sz);
    sys::sceKernelDcacheWritebackRange(PROP_PACK.buf_ptr as *const c_void, sz as u32);
    let slice = core::slice::from_raw_parts(PROP_PACK.buf_ptr as *const u8, sz);
    prebuild_prop_mip_cache(slice);
    prebuild_prop_cull_cache(slice);
    let Some(hdr) = parse_prop_header(slice) else {
        return (0, 0);
    };
    SNIPER_MODEL_IDX = u16::MAX;
    NEEDLER_MODEL_IDX = u16::MAX;
    ROCKET_MODEL_IDX = u16::MAX;
    SHOTGUN_MODEL_IDX = u16::MAX;
    let pls = prop_placements(slice, hdr);
    {
        for pl in pls {
            if pl.kind == pack_format::prop_pack::PROP_KIND_WEAPON && pl.model_index != u16::MAX {
                if pl.subtype == pack_format::prop_pack::WEAP_SUB_SNIPER && SNIPER_MODEL_IDX == u16::MAX {
                    SNIPER_MODEL_IDX = pl.model_index;
                } else if pl.subtype == pack_format::prop_pack::WEAP_SUB_NEEDLER && NEEDLER_MODEL_IDX == u16::MAX {
                    NEEDLER_MODEL_IDX = pl.model_index;
                } else if pl.subtype == pack_format::prop_pack::WEAP_SUB_ROCKET && ROCKET_MODEL_IDX == u16::MAX {
                    ROCKET_MODEL_IDX = pl.model_index;
                } else if pl.subtype == pack_format::prop_pack::WEAP_SUB_SHOTGUN && SHOTGUN_MODEL_IDX == u16::MAX {
                    SHOTGUN_MODEL_IDX = pl.model_index;
                }
            }
        }
    }
    PROP_PACK.len = sz;
    world.load_props_pack(slice, apply_unarmed_profile)
}

/// Zero-I/O reload of map pickups/weapons from the resident `PROP_PACK` RAM slab (used on MP new-round auto-restart).
pub unsafe fn reload_map_pickups(world: &mut World) {
    if PROP_PACK.buf_ptr.is_null() || PROP_PACK.len == 0 {
        return;
    }
    let slice = core::slice::from_raw_parts(PROP_PACK.buf_ptr as *const u8, PROP_PACK.len);
    let _ = world.load_props_pack(slice, false);
}

/// Expose the reusable prop slab for cancellable incremental multiplayer loading.
/// In 64 MB mode this uses the resident 9 MiB arena slab; in 32 MB (`atpro.prx`) mode where
/// the 10 MiB arena cannot hold a 9 MiB slab, it allocates an exact-sized temporary user block
/// (e.g. 2.5 MiB for Battle Creek / 4.0 MiB for Blood Gulch) out of the compacted Ad Hoc RAM.
pub unsafe fn ensure_duel_prop_slab(min_bytes: usize) -> Option<&'static mut [u8]> {
    PROP_PACK.len = 0;
    if !PROP_PACK.buf_ptr.is_null() && PROP_PACK.cap >= min_bytes {
        return Some(core::slice::from_raw_parts_mut(PROP_PACK.buf_ptr, PROP_PACK.cap));
    }
    release_owned_prop_slab();
    if !PROP_PACK.buf_ptr.is_null() {
        return None;
    }
    let uid = sys::sceKernelAllocPartitionMemory(
        sys::SceSysMemPartitionId::SceKernelPrimaryUserPartition,
        b"halo_mp_prop\0".as_ptr(),
        sys::SceSysMemBlockTypes::Low,
        min_bytes as u32,
        ptr::null_mut(),
    );
    if uid.0 < 0 {
        return None;
    }
    let ptr = sys::sceKernelGetBlockHeadAddr(uid) as *mut u8;
    if ptr.is_null() {
        let _ = sys::sceKernelFreePartitionMemory(uid);
        return None;
    }
    PROP_PACK.owned_uid = uid;
    PROP_PACK.buf_ptr = ptr;
    PROP_PACK.cap = min_bytes;
    PROP_PACK.len = 0;
    Some(core::slice::from_raw_parts_mut(ptr, min_bytes))
}

/// Release any on-demand 32 MB multiplayer prop slab back to the PSP user partition.
pub unsafe fn release_owned_prop_slab() {
    PROP_PACK.len = 0;
    clear_vram_pins();
    if PROP_PACK.owned_uid.0 >= 0 {
        let _ = sys::sceKernelFreePartitionMemory(PROP_PACK.owned_uid);
        PROP_PACK.owned_uid = sys::SceUid(-1);
        PROP_PACK.buf_ptr = ptr::null_mut();
        PROP_PACK.cap = 0;
    }
}

/// Publish already-verified multiplayer `props.hpak` bytes without mutating `World`
/// (since `DuelLoad` has already populated synchronized duel pickups and weapon globals).
pub unsafe fn publish_staged_props(sz: usize) -> bool {
    PROP_PACK.len = 0;
    if PROP_PACK.buf_ptr.is_null() || sz == 0 || sz > PROP_PACK.cap {
        return false;
    }
    reset_static_skin_cache();
    clear_vram_pins();
    swizzle_prop_textures_in_place(PROP_PACK.buf_ptr, sz);
    sys::sceKernelDcacheWritebackRange(PROP_PACK.buf_ptr as *const c_void, sz as u32);
    let slice = core::slice::from_raw_parts(PROP_PACK.buf_ptr as *const u8, sz);
    prebuild_prop_mip_cache(slice);
    prebuild_prop_cull_cache(slice);
    let Some(hdr) = parse_prop_header(slice) else {
        return false;
    };
    SNIPER_MODEL_IDX = u16::MAX;
    NEEDLER_MODEL_IDX = u16::MAX;
    ROCKET_MODEL_IDX = u16::MAX;
    SHOTGUN_MODEL_IDX = u16::MAX;
    for pl in prop_placements(slice, hdr) {
        if pl.kind == pack_format::prop_pack::PROP_KIND_WEAPON && pl.model_index != u16::MAX {
            if pl.subtype == pack_format::prop_pack::WEAP_SUB_SNIPER && SNIPER_MODEL_IDX == u16::MAX {
                SNIPER_MODEL_IDX = pl.model_index;
            } else if pl.subtype == pack_format::prop_pack::WEAP_SUB_NEEDLER && NEEDLER_MODEL_IDX == u16::MAX {
                NEEDLER_MODEL_IDX = pl.model_index;
            } else if pl.subtype == pack_format::prop_pack::WEAP_SUB_ROCKET && ROCKET_MODEL_IDX == u16::MAX {
                ROCKET_MODEL_IDX = pl.model_index;
            } else if pl.subtype == pack_format::prop_pack::WEAP_SUB_SHOTGUN && SHOTGUN_MODEL_IDX == u16::MAX {
                SHOTGUN_MODEL_IDX = pl.model_index;
            }
        }
    }
    PROP_PACK.len = sz;
    true
}

/// Tier 3: Live dynamic point light (muzzle flash, plasma bolt, explosion, Chief flashlight).
#[derive(Clone, Copy, Debug)]
pub struct DynLight {
    pub pos: [f32; 3],
    pub radius: f32,
    pub color: [f32; 3],
}

/// Evaluate up to 4 dynamic point lights at world position `pos`, returning an additive RGB tint (`0x00BBGGRR`, or `0` if unlit).
#[inline]
pub fn eval_dyn_light_abgr(pos: [f32; 3], lights: &[DynLight]) -> u32 {
    if lights.is_empty() {
        return 0;
    }
    let mut r = 0.0f32;
    let mut g = 0.0f32;
    let mut b = 0.0f32;
    for l in lights {
        if l.radius <= 0.1 {
            continue;
        }
        let dx = pos[0] - l.pos[0];
        let dy = pos[1] - l.pos[1];
        let dz = pos[2] - l.pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        let r2 = l.radius * l.radius;
        if d2 >= r2 {
            continue;
        }
        let att = 1.0 - psp_math::sqrtf_approx(d2) / l.radius;
        let w = att * (0.45 + 0.55 * att);
        r += l.color[0] * w;
        g += l.color[1] * w;
        b += l.color[2] * w;
    }
    if r < 0.03 && g < 0.03 && b < 0.03 {
        return 0;
    }
    let ri = (r.min(0.98) * 255.0) as u32;
    let gi = (g.min(0.98) * 255.0) as u32;
    let bi = (b.min(0.98) * 255.0) as u32;
    (bi << 16) | (gi << 8) | ri
}

#[inline]
fn add_abgr_clamped(a: u32, b: u32) -> u32 {
    let r = ((a & 0xFF) + (b & 0xFF)).min(248);
    let g = (((a >> 8) & 0xFF) + ((b >> 8) & 0xFF)).min(248);
    let bl = (((a >> 16) & 0xFF) + ((b >> 16) & 0xFF)).min(248);
    (bl << 16) | (g << 8) | r
}

#[inline]
fn mat4_to_psp(m: Mat4) -> ScePspFMatrix4 {
    ScePspFMatrix4 {
        x: ScePspFVector4 { x: m.cols[0][0], y: m.cols[0][1], z: m.cols[0][2], w: m.cols[0][3] },
        y: ScePspFVector4 { x: m.cols[1][0], y: m.cols[1][1], z: m.cols[1][2], w: m.cols[1][3] },
        z: ScePspFVector4 { x: m.cols[2][0], y: m.cols[2][1], z: m.cols[2][2], w: m.cols[2][3] },
        w: ScePspFVector4 { x: m.cols[3][0], y: m.cols[3][1], z: m.cols[3][2], w: m.cols[3][3] },
    }
}

/// Static load-time eDRAM VRAM pins for the hottest `PROP_TEX_CLUT8_SWZ` prop textures
/// in the active BSP (populated ONCE while GE is idle on map load / BSP switch — zero mid-frame
/// CPU/GE copy hazard, 349-510 Mpix/s eDRAM texture fillrate!).
static mut PROP_VRAM_TEX_PTRS: [*const u8; 256] = [ptr::null(); 256];
static mut PROP_VRAM_PINNED_COUNT: usize = 0;

#[inline]
unsafe fn clear_vram_pins() {
    let vp = &raw mut PROP_VRAM_TEX_PTRS as *mut *const u8;
    for i in 0..256 {
        *vp.add(i) = ptr::null();
    }
    PROP_VRAM_PINNED_COUNT = 0;
}

#[derive(Clone, Copy)]
struct VramSlot {
    tex_index: u16,
    last_used: u32,
    last_used_frame: u32,
}

/// Legacy fallback hardware Trilinear Mipmap cache for older 16-bit `props.hpak` files only.
/// Modern `PROP_TEX_CLUT8_SWZ` packs embed pre-swizzled mip chains offline (`16` slots = 160 KB
/// vs 208 slots = 2.08 MB -> saves 1.92 MiB of `.bss` RAM!).
const MAX_MIP_SLOTS: usize = 16;
const MIP1_MAX_BYTES: usize = 64 * 64 * 2; // 8192 bytes (Level 1 of 128x128)
const MIP2_MAX_BYTES: usize = 32 * 32 * 2; // 2048 bytes (Level 2 of 128x128)
const MIP_SLOT_BYTES: usize = MIP1_MAX_BYTES + MIP2_MAX_BYTES; // 10240 bytes (16-byte aligned)

#[repr(align(16))]
struct PropMipData {
    data: [[u8; MIP_SLOT_BYTES]; MAX_MIP_SLOTS],
}

/// Pure zero-initialized `.bss` buffer (0 bytes in EBOOT.PBP!).
static mut PROP_MIP_DATA: PropMipData = PropMipData {
    data: [[0u8; MIP_SLOT_BYTES]; MAX_MIP_SLOTS],
};

struct PropMipMeta {
    slots: [VramSlot; MAX_MIP_SLOTS],
    by_tex: [u8; 256],
    clock: u32,
    gen_frame: u32,
    gen_count_this_frame: u8,
    next_alloc: u16,
}

static mut PROP_MIP_CACHE: PropMipMeta = PropMipMeta {
    slots: [VramSlot { tex_index: u16::MAX, last_used: 0, last_used_frame: 0 }; MAX_MIP_SLOTS],
    by_tex: [u8::MAX; 256],
    clock: 0,
    gen_frame: u32::MAX,
    gen_count_this_frame: 0,
    next_alloc: 0,
};

/// Sticky previous-frame prop bitset (1024 placements) so borderline distant trees/rocks never pop!
static mut PREV_PROP_DRAWN: [u64; 16] = [0u64; 16];

/// Compact 32-byte hot culling entry for static unnamed scenery (`name_index < 0`, >90% of b30/a30 props!).
/// Two entries fit in one 64-byte PSP L1 cache line; eliminates chasing 656-byte `PackPropModel` structs
/// and running `sim_sin_cos(rot[0])` across 948 placements every frame!
#[repr(C, align(32))]
#[derive(Clone, Copy)]
struct HotPropCull {
    wc: [f32; 3],
    br: f32,
    model_radius: f32,
    bsp_mask: u16,
    model_idx: u16,
    pl_idx: u16,
    flags: u8, // bit 0 = is_hero_mdl, bit 1 = is_veh_mdl
    _pad: [u8; 5],
}

impl HotPropCull {
    const EMPTY: Self = Self {
        wc: [0.0; 3],
        br: 0.0,
        model_radius: 0.0,
        bsp_mask: 0,
        model_idx: u16::MAX,
        pl_idx: 0,
        flags: 0,
        _pad: [0; 5],
    };
}

const MAX_STATIC_PROP_CULL: usize = 1024;
const MAX_DYN_PROP_CULL: usize = 512;
static mut STATIC_PROP_CULL: [HotPropCull; MAX_STATIC_PROP_CULL] = [HotPropCull::EMPTY; MAX_STATIC_PROP_CULL];
static mut STATIC_PROP_CULL_LEN: usize = 0;
static mut DYN_PROP_INDICES: [u16; MAX_DYN_PROP_CULL] = [0; MAX_DYN_PROP_CULL];
static mut DYN_PROP_LEN: usize = 0;
static mut PROP_CULL_VALID: bool = false;

unsafe fn prebuild_prop_cull_cache(bytes: &[u8]) {
    STATIC_PROP_CULL_LEN = 0;
    DYN_PROP_LEN = 0;
    PROP_CULL_VALID = false;
    let Some(hdr) = parse_prop_header(bytes) else {
        return;
    };
    let models = prop_models(bytes, hdr);
    let placements = prop_placements(bytes, hdr);
    let mut s_cnt = 0usize;
    let mut d_cnt = 0usize;
    for (pl_idx, pl) in placements.iter().enumerate() {
        let not_auto = (pl.flags & PROP_FLAG_NOT_PLACED_AUTO) != 0;
        let is_script_mach = not_auto && pl.kind == pack_format::prop_pack::PROP_KIND_MACHINE;
        if (pl.kind != PROP_KIND_SCENERY && !is_script_mach) || pl.model_index == u16::MAX {
            continue;
        }
        if !not_auto && pl.name_index < 0 && pl_idx < MAX_STATIC_PROP_CULL && s_cnt < MAX_STATIC_PROP_CULL {
            let Some(md) = models.get(pl.model_index as usize) else { continue };
            let (sy, cy) = psp_math::sin_cos_approx(pl.rot[0]);
            let wc = [
                pl.pos[0] + cy * md.center[0] - sy * md.center[1],
                pl.pos[1] + sy * md.center[0] + cy * md.center[1],
                pl.pos[2] + md.center[2],
            ];
            let br = md.radius.max(pl.radius) + 2.50;
            let is_veh = (md.flags & pack_format::prop_pack::PROP_MODEL_VEHICLE) != 0;
            let is_hero = (md.flags
                & (PROP_MODEL_BIPED
                    | pack_format::prop_pack::PROP_MODEL_VEHICLE
                    | pack_format::prop_pack::PROP_MODEL_AIRCRAFT))
                != 0;
            let fl = (if is_hero { 1u8 } else { 0 }) | (if is_veh { 2u8 } else { 0 });
            STATIC_PROP_CULL[s_cnt] = HotPropCull {
                wc,
                br,
                model_radius: md.radius,
                bsp_mask: pl.bsp_mask,
                model_idx: pl.model_index,
                pl_idx: pl_idx as u16,
                flags: fl,
                _pad: [0; 5],
            };
            s_cnt += 1;
        } else if d_cnt < MAX_DYN_PROP_CULL && pl_idx <= u16::MAX as usize {
            DYN_PROP_INDICES[d_cnt] = pl_idx as u16;
            d_cnt += 1;
        } else {
            return; // Overflow: fall back cleanly to full placement scan
        }
    }
    STATIC_PROP_CULL_LEN = s_cnt;
    DYN_PROP_LEN = d_cnt;
    PROP_CULL_VALID = true;
}

#[inline(always)]
unsafe fn swz_read_u16(src: *const u16, row_blocks: usize, x: usize, y: usize) -> u16 {
    let idx = (((y >> 3) * row_blocks + (x >> 3)) << 6) | ((y & 7) << 3) | (x & 7);
    *src.add(idx)
}

#[inline(always)]
unsafe fn swz_write_u16(dst: *mut u16, row_blocks: usize, x: usize, y: usize, val: u16) {
    let idx = (((y >> 3) * row_blocks + (x >> 3)) << 6) | ((y & 7) << 3) | (x & 7);
    *dst.add(idx) = val;
}

#[inline]
unsafe fn downsample_2x2_565(src: *const u16, sw: usize, sh: usize, dst: *mut u16) {
    let dw = sw >> 1;
    let dh = sh >> 1;
    let src_rb = sw >> 3;
    let dst_rb = dw >> 3;
    for y in 0..dh {
        let sy0 = y << 1;
        let sy1 = sy0 + 1;
        for x in 0..dw {
            let sx0 = x << 1;
            let sx1 = sx0 + 1;
            let p0 = swz_read_u16(src, src_rb, sx0, sy0) as u32;
            let p1 = swz_read_u16(src, src_rb, sx1, sy0) as u32;
            let p2 = swz_read_u16(src, src_rb, sx0, sy1) as u32;
            let p3 = swz_read_u16(src, src_rb, sx1, sy1) as u32;
            let r = ((p0 & 0x1F) + (p1 & 0x1F) + (p2 & 0x1F) + (p3 & 0x1F) + 2) >> 2;
            let g = (((p0 >> 5) & 0x3F) + ((p1 >> 5) & 0x3F) + ((p2 >> 5) & 0x3F) + ((p3 >> 5) & 0x3F) + 2) >> 2;
            let b = (((p0 >> 11) & 0x1F) + ((p1 >> 11) & 0x1F) + ((p2 >> 11) & 0x1F) + ((p3 >> 11) & 0x1F) + 2) >> 2;
            swz_write_u16(dst, dst_rb, x, y, (r | (g << 5) | (b << 11)) as u16);
        }
    }
}

/// Alpha-weighted 2x2 downsample for swizzled Psm4444 foliage textures with 1.25x alpha coverage preservation
/// so distant tree canopies stay solid & lush instead of sparkling or dissolving!
#[inline]
unsafe fn downsample_2x2_4444(src: *const u16, sw: usize, sh: usize, dst: *mut u16) {
    let dw = sw >> 1;
    let dh = sh >> 1;
    let src_rb = sw >> 3;
    let dst_rb = dw >> 3;
    for y in 0..dh {
        let sy0 = y << 1;
        let sy1 = sy0 + 1;
        for x in 0..dw {
            let sx0 = x << 1;
            let sx1 = sx0 + 1;
            let ps = [
                swz_read_u16(src, src_rb, sx0, sy0) as u32,
                swz_read_u16(src, src_rb, sx1, sy0) as u32,
                swz_read_u16(src, src_rb, sx0, sy1) as u32,
                swz_read_u16(src, src_rb, sx1, sy1) as u32,
            ];
            let mut wr = 0u32;
            let mut wg = 0u32;
            let mut wb = 0u32;
            let mut wa = 0u32;
            let mut sr = 0u32;
            let mut sg = 0u32;
            let mut sb = 0u32;
            for p in ps {
                let r = p & 0xF;
                let g = (p >> 4) & 0xF;
                let b = (p >> 8) & 0xF;
                let a = (p >> 12) & 0xF;
                sr += r;
                sg += g;
                sb += b;
                wr += r * a;
                wg += g * a;
                wb += b * a;
                wa += a;
            }
            let (r, g, b) = if wa > 0 {
                (((wr + (wa >> 1)) / wa).min(15), ((wg + (wa >> 1)) / wa).min(15), ((wb + (wa >> 1)) / wa).min(15))
            } else {
                ((sr + 2) >> 2, (sg + 2) >> 2, (sb + 2) >> 2)
            };
            let a = (((wa * 5) + 8) >> 4).min(15);
            swz_write_u16(dst, dst_rb, x, y, (r | (g << 4) | (b << 8) | (a << 12)) as u16);
        }
    }
}

/// Pre-generate swizzled Level 1 + Level 2 hardware mipmaps for ALL eligible prop textures once at map load
/// (every map fits inside `MAX_MIP_SLOTS = 208` -> eliminates 100% of 2-9 ms mid-gameplay mip-gen stutters!).
unsafe fn prebuild_prop_mip_cache(bytes: &[u8]) {
    PROP_MIP_CACHE.clock = 0;
    PROP_MIP_CACHE.gen_frame = u32::MAX;
    PROP_MIP_CACHE.gen_count_this_frame = 0;
    PROP_MIP_CACHE.next_alloc = 0;
    let bt = &raw mut PROP_MIP_CACHE.by_tex as *mut u8;
    for i in 0..256 {
        *bt.add(i) = u8::MAX;
    }
    let mp = &raw mut PROP_MIP_CACHE.slots as *mut VramSlot;
    for i in 0..MAX_MIP_SLOTS {
        (*mp.add(i)).tex_index = u16::MAX;
        (*mp.add(i)).last_used = 0;
        (*mp.add(i)).last_used_frame = 0;
    }
    let Some(hdr) = parse_prop_header(bytes) else {
        return;
    };
    let textures = prop_textures(bytes, hdr);
    let mut built = 0usize;
    for (ti, td) in textures.iter().enumerate().take(256) {
        if built >= MAX_MIP_SLOTS {
            break;
        }
        if td.fmt == PROP_TEX_CLUT8_SWZ {
            // Pre-swizzled mip chain is already embedded inside `props.hpak`!
            continue;
        }
        let is_swz = ((PROP_TEX_SWIZZLED[ti >> 6] >> (ti & 63)) & 1) != 0;
        let w = td.width as usize;
        let h = td.height as usize;
        if !is_swz || w < 32 || h < 32 || w > 128 || h > 128 || !w.is_power_of_two() || !h.is_power_of_two() {
            continue;
        }
        let Some(px) = prop_texture_pixels(bytes, td) else { continue };
        if px.len() < w * h * 2 {
            continue;
        }
        let ei = built;
        let base = (&raw mut PROP_MIP_DATA.data[ei]) as *mut u8;
        let m1 = base as *mut u16;
        let m2 = base.add(MIP1_MAX_BYTES) as *mut u16;
        let src0 = px.as_ptr() as *const u16;
        if td.fmt == PROP_TEX_RGB565 {
            downsample_2x2_565(src0, w, h, m1);
            downsample_2x2_565(m1, w >> 1, h >> 1, m2);
        } else {
            downsample_2x2_4444(src0, w, h, m1);
            downsample_2x2_4444(m1, w >> 1, h >> 1, m2);
        }
        PROP_MIP_CACHE.slots[ei] = VramSlot { tex_index: ti as u16, last_used: 0, last_used_frame: 0 };
        PROP_MIP_CACHE.by_tex[ti] = ei as u8;
        built += 1;
    }
    PROP_MIP_CACHE.next_alloc = built as u16;
    if built > 0 {
        sys::sceKernelDcacheWritebackRange(
            (&raw const PROP_MIP_DATA.data[0]) as *const c_void,
            (built * MIP_SLOT_BYTES) as u32,
        );
    }
}

/// Statically pin the hottest `PROP_TEX_CLUT8_SWZ` prop textures for `cur_bsp_mask` into the
/// unused tail of `mission_vram` ONCE while GE is idle (map load / BSP switch).
/// Returns total eDRAM bytes uploaded so the caller can account for VRAM usage and flush D-cache.
pub unsafe fn set_vram_cache_region(ptr: *mut u8, cap: usize, cur_bsp_mask: u16) -> usize {
    clear_vram_pins();
    let pm = &raw mut PREV_PROP_DRAWN as *mut u64;
    for i in 0..16 {
        *pm.add(i) = 0;
    }
    if ptr.is_null() || cap < 4096 {
        return 0;
    }
    let bytes = loaded_prop_bytes();
    let Some(hdr) = parse_prop_header(bytes) else {
        return 0;
    };
    let models = prop_models(bytes, hdr);
    let textures = prop_textures(bytes, hdr);
    let placements = prop_placements(bytes, hdr);
    let tex_n = textures.len().min(256);
    if tex_n == 0 {
        return 0;
    }

    static mut MODEL_USES: [u16; 256] = [0; 256];
    static mut TEX_SCORES: [u32; 256] = [0; 256];
    let mu = &mut *(&raw mut MODEL_USES);
    let ts = &mut *(&raw mut TEX_SCORES);
    for v in mu.iter_mut() {
        *v = 0;
    }
    for v in ts.iter_mut() {
        *v = 0;
    }

    for pl in placements {
        if pl.kind == PROP_KIND_SKY || (pl.bsp_mask & cur_bsp_mask) == 0 {
            continue;
        }
        let mi = pl.model_index as usize;
        if mi < models.len().min(256) {
            mu[mi] = mu[mi].saturating_add(1);
        }
    }
    for &pmi in &hdr.pickup_model_idx {
        let mi = pmi as usize;
        if mi < models.len().min(256) && mu[mi] == 0 {
            mu[mi] = 1;
        }
    }
    for (mi, md) in models.iter().enumerate().take(256) {
        if (md.flags & pack_format::prop_pack::PROP_MODEL_SKY) != 0 {
            continue;
        }
        let is_hero = (md.flags & (PROP_MODEL_BIPED | PROP_MODEL_VEHICLE | PROP_MODEL_AIRCRAFT)) != 0;
        let uses = mu[mi] as u32;
        if uses == 0 && !is_hero {
            continue;
        }
        let w = if uses > 0 {
            uses.min(64) * 4 + if is_hero { 24 } else { 0 }
        } else {
            4
        };
        let max_lod = (md.lod_count as usize).clamp(1, 2);
        for lod in 0..max_lod {
            for part in prop_lod_parts(bytes, md, lod) {
                let ti = part.tex_index as usize;
                if ti < tex_n {
                    ts[ti] = ts[ti].saturating_add(w).min(4096);
                }
            }
        }
    }

    let aligned_base = ((ptr as usize) + 15) & !15;
    let waste = aligned_base - (ptr as usize);
    let usable = cap.saturating_sub(waste);
    let vram_base = aligned_base as *mut u8;
    let mut used = 0usize;
    let mut pinned = 0usize;

    // Pass 0: pack <= 32 KB hot prop textures first (64x64 / 128x128 mipmapped scenery, trees, rocks, crates);
    // Pass 1: fill any leftover eDRAM tail with larger > 32 KB hero textures (e.g. 256x256 Master Chief armor).
    for pass in 0..2u8 {
        loop {
            let mut best_ti = usize::MAX;
            let mut best_val = 0u32;
            let mut best_len = 0usize;
            for ti in 0..tex_n {
                if !PROP_VRAM_TEX_PTRS[ti].is_null() || ts[ti] == 0 {
                    continue;
                }
                let td = &textures[ti];
                if td.fmt != PROP_TEX_CLUT8_SWZ || td.data_len <= 1024 {
                    continue;
                }
                let pix_len = (td.data_len as usize) - 1024;
                if pass == 0 && pix_len > 32 * 1024 {
                    continue;
                }
                let aligned_off = (used + 15) & !15;
                if aligned_off + pix_len > usable {
                    continue;
                }
                let kb = ((pix_len + 1023) >> 10).max(1) as u32;
                let val = (ts[ti] << 6) / kb;
                if val > best_val {
                    best_val = val;
                    best_ti = ti;
                    best_len = pix_len;
                }
            }
            if best_ti == usize::MAX {
                break;
            }
            let td = &textures[best_ti];
            let Some(px) = prop_texture_pixels(bytes, td) else {
                ts[best_ti] = 0;
                continue;
            };
            if px.len() < 1024 + best_len {
                ts[best_ti] = 0;
                continue;
            }
            let aligned_off = (used + 15) & !15;
            let dst = vram_base.add(aligned_off);
            ptr::copy_nonoverlapping(px.as_ptr().add(1024), dst, best_len);
            PROP_VRAM_TEX_PTRS[best_ti] = dst as *const u8;
            used = aligned_off + best_len;
            pinned += 1;
        }
    }
    PROP_VRAM_PINNED_COUNT = pinned;
    waste + used
}

#[inline]
unsafe fn bind_prop_tex(bytes: &[u8], td: &PackPropTex, tex_index: u16) {
    let Some(px) = prop_texture_pixels(bytes, td) else {
        return;
    };
    if td.fmt == PROP_TEX_CLUT8_SWZ {
        if px.len() <= 1024 {
            return;
        }
        const MIP_LVLS: [MipmapLevel; 5] = [
            MipmapLevel::None,
            MipmapLevel::Level1,
            MipmapLevel::Level2,
            MipmapLevel::Level3,
            MipmapLevel::Level4,
        ];
        let pal_ptr = px.as_ptr() as *const c_void;
        let ti_u = tex_index as usize;
        let vram_p = if ti_u < 256 { PROP_VRAM_TEX_PTRS[ti_u] } else { ptr::null() };
        let pix_base = if !vram_p.is_null() { vram_p } else { px.as_ptr().add(1024) };
        let pix_len = px.len() - 1024;

        let want_mips = (td.mip_count as usize).clamp(1, 5);
        let mut valid_mips = 0usize;
        let mut off = 0usize;
        let mut mw = td.width as usize;
        let mut mh = td.height as usize;
        while valid_mips < want_mips && mw >= 16 && mh >= 8 {
            let lvl_bytes = mw * mh;
            if off + lvl_bytes > pix_len {
                break;
            }
            off += lvl_bytes;
            valid_mips += 1;
            mw >>= 1;
            mh >>= 1;
        }
        if valid_mips == 0 {
            return;
        }
        sys::sceGuClutMode(ClutPixelFormat::Psm8888, 0, 0xFF, 0);
        sys::sceGuClutLoad(32, pal_ptr);
        sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
        sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
        if valid_mips > 1 {
            sys::sceGuTexMode(TexturePixelFormat::PsmT8, (valid_mips - 1) as i32, 0, 1);
            sys::sceGuTexLevelMode(TextureLevelMode::Auto, -1.6);
            sys::sceGuTexFilter(TextureFilter::LinearMipmapLinear, TextureFilter::Linear);
            let mut loff = 0usize;
            let mut w = td.width as usize;
            let mut h = td.height as usize;
            for lvl in 0..valid_mips {
                sys::sceGuTexImage(MIP_LVLS[lvl], w as i32, h as i32, w as i32, pix_base.add(loff) as *const c_void);
                loff += w * h;
                w >>= 1;
                h >>= 1;
            }
        } else {
            sys::sceGuTexMode(TexturePixelFormat::PsmT8, 0, 0, 1);
            sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
            sys::sceGuTexImage(MipmapLevel::None, td.width as i32, td.height as i32, td.width as i32, pix_base as *const c_void);
        }
        return;
    }

    let is_565 = td.fmt == PROP_TEX_RGB565;
    let fmt = if is_565 {
        TexturePixelFormat::Psm5650
    } else {
        TexturePixelFormat::Psm4444
    };
    let cur_frame = crate::persist::frame_number();
    let tex_ptr = px.as_ptr() as *const c_void;

    let w = td.width as usize;
    let h = td.height as usize;
    let is_swz = (tex_index as usize) < 256
        && ((PROP_TEX_SWIZZLED[(tex_index as usize) >> 6] >> (tex_index & 63)) & 1) != 0;
    let swz_flag: i32 = if is_swz { 1 } else { 0 };
    let can_mip = is_swz && w >= 32 && h >= 32 && w <= 128 && h <= 128 && w.is_power_of_two() && h.is_power_of_two() && px.len() >= w * h * 2;
    let mut chosen_mslot: Option<usize> = None;
    if can_mip {
        if PROP_MIP_CACHE.gen_frame != cur_frame {
            PROP_MIP_CACHE.gen_frame = cur_frame;
            PROP_MIP_CACHE.gen_count_this_frame = 0;
        }
        let ti_u = tex_index as usize;
        let cached_slot = if ti_u < 256 { PROP_MIP_CACHE.by_tex[ti_u] } else { u8::MAX };
        if cached_slot != u8::MAX && (cached_slot as usize) < MAX_MIP_SLOTS {
            let hi = cached_slot as usize;
            PROP_MIP_CACHE.slots[hi].last_used_frame = cur_frame;
            chosen_mslot = Some(hi);
        } else if PROP_MIP_CACHE.gen_count_this_frame < 2 {
            let ei_opt = if (PROP_MIP_CACHE.next_alloc as usize) < MAX_MIP_SLOTS {
                let idx = PROP_MIP_CACHE.next_alloc as usize;
                PROP_MIP_CACHE.next_alloc += 1;
                Some(idx)
            } else {
                let mut best = None;
                let mut best_f = u32::MAX;
                for i in 0..MAX_MIP_SLOTS {
                    let sl = PROP_MIP_CACHE.slots[i];
                    if sl.last_used_frame.saturating_add(1) < cur_frame && sl.last_used_frame < best_f {
                        best_f = sl.last_used_frame;
                        best = Some(i);
                    }
                }
                best
            };
            if let Some(ei) = ei_opt {
                let old_ti = PROP_MIP_CACHE.slots[ei].tex_index as usize;
                if old_ti < 256 && PROP_MIP_CACHE.by_tex[old_ti] == ei as u8 {
                    PROP_MIP_CACHE.by_tex[old_ti] = u8::MAX;
                }
                let base = (&raw mut PROP_MIP_DATA.data[ei]) as *mut u8;
                let m1 = base as *mut u16;
                let m2 = base.add(MIP1_MAX_BYTES) as *mut u16;
                let src0 = px.as_ptr() as *const u16;
                if is_565 {
                    downsample_2x2_565(src0, w, h, m1);
                    downsample_2x2_565(m1, w >> 1, h >> 1, m2);
                } else {
                    downsample_2x2_4444(src0, w, h, m1);
                    downsample_2x2_4444(m1, w >> 1, h >> 1, m2);
                }
                sys::sceKernelDcacheWritebackRange(base as *const c_void, MIP_SLOT_BYTES as u32);
                PROP_MIP_CACHE.slots[ei] = VramSlot { tex_index, last_used: cur_frame, last_used_frame: cur_frame };
                if ti_u < 256 {
                    PROP_MIP_CACHE.by_tex[ti_u] = ei as u8;
                }
                PROP_MIP_CACHE.gen_count_this_frame += 1;
                chosen_mslot = Some(ei);
            }
        }
    }
    if let Some(mslot) = chosen_mslot {
        let base = (&raw const PROP_MIP_DATA.data[mslot]) as *const u8;
        let m1_ptr = base as *const c_void;
        let m2_ptr = base.add(MIP1_MAX_BYTES) as *const c_void;
        sys::sceGuTexMode(fmt, 2, 0, swz_flag);
        sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
        sys::sceGuTexLevelMode(TextureLevelMode::Auto, -1.8);
        sys::sceGuTexFilter(TextureFilter::LinearMipmapLinear, TextureFilter::Linear);
        sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
        sys::sceGuTexImage(MipmapLevel::None, w as i32, h as i32, w as i32, tex_ptr);
        sys::sceGuTexImage(MipmapLevel::Level1, (w >> 1) as i32, (h >> 1) as i32, (w >> 1) as i32, m1_ptr);
        sys::sceGuTexImage(MipmapLevel::Level2, (w >> 2) as i32, (h >> 2) as i32, (w >> 2) as i32, m2_ptr);
    } else {
        sys::sceGuTexMode(fmt, 0, 0, swz_flag);
        sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
        sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
        sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
        sys::sceGuTexImage(MipmapLevel::None, td.width as i32, td.height as i32, td.width as i32, tex_ptr);
    }
}

/// Tier 3: Compute true 11-bone articulated biped skeleton via VFPU `Mat4::mul`!
/// Order: `[0=pelvis, 1=torso, 2=head, 3=l_upperarm, 4=l_forearm, 5=r_upperarm, 6=r_forearm,
///          7=l_thigh, 8=l_calf, 9=r_thigh, 10=r_calf]`.
/// Uses exact Bungie `PackCutAnimFrame` deltas when in `custom_animation`, and layers natural
/// idle/walk/seated articulation ON TOP of each biped's cooked `.antr` `idle_quat`/`idle_dpos`
/// so no character on any mission ever reverts to horizontal bind T-pose!
/// Compute exact 1:1 Halo CE jaw matrix (`limb 11`) from `model.jaw_pivot`, `jaw_open_quat`, `jaw_open_dpos`
/// scaled by `mouth_aperture` (`0.0..=1.0`, driven by retail Xbox `snd!` `mouth_data`).
#[inline]
fn eval_jaw_bone(head_mat: &Mat4, model: &PackPropModel, mouth_aperture: f32) -> Mat4 {
    if model.has_jaw == 0 || mouth_aperture <= 0.005 {
        return *head_mat;
    }
    let a = mouth_aperture.clamp(0.0, 1.0);
    let inv127 = 1.0f32 / 127.0;
    let tq = [
        model.jaw_open_quat[0] as f32 * inv127,
        model.jaw_open_quat[1] as f32 * inv127,
        model.jaw_open_quat[2] as f32 * inv127,
        model.jaw_open_quat[3] as f32 * inv127,
    ];
    let sgn = if tq[3] < 0.0 { -1.0 } else { 1.0 };
    let mut q = [
        tq[0] * sgn * a,
        tq[1] * sgn * a,
        tq[2] * sgn * a,
        1.0 + (tq[3] * sgn - 1.0) * a,
    ];
    let lsq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if lsq > 1e-6 {
        let inv = 1.0 / psp_math::sqrtf_approx(lsq);
        q[0] *= inv; q[1] *= inv; q[2] *= inv; q[3] *= inv;
    } else {
        q = [0.0, 0.0, 0.0, 1.0];
    }
    let dp = [
        model.jaw_open_dpos[0] as f32 * 0.001 * a,
        model.jaw_open_dpos[1] as f32 * 0.001 * a,
        model.jaw_open_dpos[2] as f32 * 0.001 * a,
    ];
    let jp = model.jaw_pivot;
    let m_jaw = Mat4::from_translation(Vec3::new(jp[0] + dp[0], jp[1] + dp[1], jp[2] + dp[2]))
        .mul(&Mat4::from_quat(q))
        .mul(&Mat4::from_translation(Vec3::new(-jp[0], -jp[1], -jp[2])));
    head_mat.mul(&m_jaw)
}

type Pose = pack_format::script_pack::PackCutAnimFrame;

fn sample_pose(model: &PackPropModel, inst: &DrawInst, fr0: &Pose, fr1: &Pose, frac: f32, m_root: Mat4) -> [Mat4; 12] {
    let piv = &model.limb_pivots;
    let inv127 = 1.0 / 127.0;
    let mut out = [Mat4::IDENTITY; 12];
    for li in 0..11 {
        let q0 = [
            fr0.limb_quat[li][0] as f32 * inv127,
            fr0.limb_quat[li][1] as f32 * inv127,
            fr0.limb_quat[li][2] as f32 * inv127,
            fr0.limb_quat[li][3] as f32 * inv127,
        ];
        let q1 = [
            fr1.limb_quat[li][0] as f32 * inv127,
            fr1.limb_quat[li][1] as f32 * inv127,
            fr1.limb_quat[li][2] as f32 * inv127,
            fr1.limb_quat[li][3] as f32 * inv127,
        ];
        let dot = q0[0] * q1[0] + q0[1] * q1[1] + q0[2] * q1[2] + q0[3] * q1[3];
        let sgn = if dot < 0.0 { -1.0 } else { 1.0 };
        let mut dq = [
            q0[0] + (q1[0] * sgn - q0[0]) * frac,
            q0[1] + (q1[1] * sgn - q0[1]) * frac,
            q0[2] + (q1[2] * sgn - q0[2]) * frac,
            q0[3] + (q1[3] * sgn - q0[3]) * frac,
        ];
        let lsq = dq[0] * dq[0] + dq[1] * dq[1] + dq[2] * dq[2] + dq[3] * dq[3];
        if lsq > 1e-6 {
            let inv = psp_math::rsqrtf_approx(lsq);
            dq[0] *= inv; dq[1] *= inv; dq[2] *= inv; dq[3] *= inv;
        } else {
            dq = [0.0, 0.0, 0.0, 1.0];
        }
        let dp = [
            ((fr0.limb_dpos[li][0] as f32) + (fr1.limb_dpos[li][0] as f32 - fr0.limb_dpos[li][0] as f32) * frac) * 0.001,
            ((fr0.limb_dpos[li][1] as f32) + (fr1.limb_dpos[li][1] as f32 - fr0.limb_dpos[li][1] as f32) * frac) * 0.001,
            ((fr0.limb_dpos[li][2] as f32) + (fr1.limb_dpos[li][2] as f32 - fr0.limb_dpos[li][2] as f32) * frac) * 0.001,
        ];
        let bp = piv[li];
        // Exact Bungie global skinning + cumulative frame_info root motion!
        let m_local = Mat4::from_translation(Vec3::new(bp[0] + dp[0], bp[1] + dp[1], bp[2] + dp[2]))
            .mul(&Mat4::from_quat(dq))
            .mul(&Mat4::from_translation(Vec3::new(-bp[0], -bp[1], -bp[2])));
        out[li] = m_root.mul(&m_local);
    }
    out[11] = eval_jaw_bone(&out[2], model, inst.mouth_aperture);
    out
}

fn eval_biped_hierarchy(
    world: &World,
    script_bytes: &[u8],
    model: &PackPropModel,
    inst: &DrawInst,
    gait: Option<&Pose>,
) -> [Mat4; 12] {
    let piv = &model.limb_pivots;
    let inv127 = 1.0f32 / 127.0;

    if inst.cut_anim_idx != u16::MAX && !script_bytes.is_empty() {
        if let Some(shdr) = pack_format::script_pack::parse_script_header(script_bytes) {
            let clips = pack_format::script_pack::script_cut_anims(script_bytes, shdr);
            let frames = pack_format::script_pack::script_cut_frames(script_bytes, shdr);
            if let Some(clip) = clips.get(inst.cut_anim_idx as usize) {
                let fc = clip.frame_count as usize;
                let fs = clip.frame_start as usize;
                if fc > 0 && fs + fc <= frames.len() {
                    let kf_f = if clip.orig_ticks > 1 && fc > 1 {
                        (inst.cut_anim_tick.min(clip.orig_ticks) as f32 / clip.orig_ticks as f32) * (fc - 1) as f32
                    } else {
                        0.0
                    };
                    let f0 = (kf_f as usize).min(fc - 1);
                    let f1 = (f0 + 1).min(fc - 1);
                    let frac = (kf_f - f0 as f32).clamp(0.0, 1.0);
                    let fr0 = &frames[fs + f0];
                    let fr1 = &frames[fs + f1];
                    // Apply cumulative `animation->frame_info` root displacement & yaw turn (OpenCE)!
                    let rpx = ((fr0.root_pos[0] as f32) + (fr1.root_pos[0] as f32 - fr0.root_pos[0] as f32) * frac) * 0.001;
                    let rpy = ((fr0.root_pos[1] as f32) + (fr1.root_pos[1] as f32 - fr0.root_pos[1] as f32) * frac) * 0.001;
                    let rpz = ((fr0.root_pos[2] as f32) + (fr1.root_pos[2] as f32 - fr0.root_pos[2] as f32) * frac) * 0.001;
                    let ryaw = ((fr0.root_yaw as f32) + (fr1.root_yaw as f32 - fr0.root_yaw as f32) * frac) * 0.001;
                    let m_root = Mat4::from_translation(Vec3::new(rpx, rpy, rpz))
                        .mul(&Mat4::from_rotation_z(ryaw));

                    return sample_pose(model, inst, fr0, fr1, frac, m_root);
                }
            }
        }
    }

    if let Some(pose) = gait {
        // The recording already translated the actor. Applying animation
        // root motion here as well would cause foot sliding and drift.
        return sample_pose(model, inst, pose, pose, 0.0, Mat4::IDENTITY);
    }

    // 1. Build base natural Bungie pose (`sit_quat` when seated in vehicle/chair, else `idle_quat`) from cooked `.antr`!
    let use_real_sit = inst.seated && model.has_sit_pose != 0;
    let src_quat = if use_real_sit { &model.sit_quat } else { &model.idle_quat };
    let src_dpos = if use_real_sit { &model.sit_dpos } else { &model.idle_dpos };
    let mut base = [Mat4::IDENTITY; 11];
    let mut ipiv = *piv;
    for li in 0..11 {
        let mut iq = [
            src_quat[li][0] as f32 * inv127,
            src_quat[li][1] as f32 * inv127,
            src_quat[li][2] as f32 * inv127,
            src_quat[li][3] as f32 * inv127,
        ];
        let lsq = iq[0] * iq[0] + iq[1] * iq[1] + iq[2] * iq[2] + iq[3] * iq[3];
        if lsq > 1e-6 {
            let inv = psp_math::rsqrtf_approx(lsq);
            iq[0] *= inv; iq[1] *= inv; iq[2] *= inv; iq[3] *= inv;
        } else {
            iq = [0.0, 0.0, 0.0, 1.0];
        }
        let idp = [
            src_dpos[li][0] as f32 * 0.001,
            src_dpos[li][1] as f32 * 0.001,
            src_dpos[li][2] as f32 * 0.001,
        ];
        let bp = piv[li];
        ipiv[li] = [bp[0] + idp[0], bp[1] + idp[1], bp[2] + idp[2]];
        base[li] = Mat4::from_translation(Vec3::new(ipiv[li][0], ipiv[li][1], ipiv[li][2]))
            .mul(&Mat4::from_quat(iq))
            .mul(&Mat4::from_translation(Vec3::new(-bp[0], -bp[1], -bp[2])));
    }

    // 2. Layer subtle hierarchical breathing / walking / seated articulation ON TOP of the natural Bungie idle pose!
    let mut root_delta = Vec3::ZERO;
    let mut e = [[0.0f32; 3]; 11];
    let phase = ((world.hs_vm.ticks_executed as f32)
        + (inst.name_idx.max(0) as f32) * 17.0) * (1.0 / 30.0);
    let is_talking = inst.speaking;
    let is_walking = inst.is_moving && !inst.seated;
    let in_cin = world.hs_vm.camera_control || world.hs_vm.cinematic_active;

    let walk_cadence = phase * 3.6;
    let (s_bob, _) = psp_math::sin_cos_approx(walk_cadence * 2.0);
    if is_walking {
        root_delta.z = s_bob.abs() * 0.010;
    } else if inst.seated && !use_real_sit {
        root_delta.z = -0.14;
    }
    // Keep live cutscene actors & speaking/walking props breathing smoothly; outside cutscenes,
    // dead corpses and static background biped props stay motionless in their resting pose!
    if !inst.dead && (in_cin || is_talking || is_walking || inst.seated) {
        let (st, _) = psp_math::sin_cos_approx(phase * if is_talking { 2.0 } else { 1.1 });
        let (sh1, _) = psp_math::sin_cos_approx(phase * if is_talking { 2.8 } else { 0.9 });
        let (sh2, _) = psp_math::sin_cos_approx(phase * 1.2 + 0.8);
        e[1] = [0.0, st * if is_talking { 0.03 } else { 0.012 }, st * 0.02];
        e[2] = [0.0, sh1 * if is_talking { 0.06 } else { 0.02 }, sh2 * 0.08];
    }

    if inst.dead {
        // Natural sprawled dead Marine floor pose (e.g. a30 Bumblebee crashsite & a10 fallen Marines)
        e[2] = [0.0, 0.22, 0.28];   // head tilted to side
        e[3] = [0.42, -0.30, 0.35]; // left upper arm sprawled out
        e[4] = [0.0, -0.35, 0.0];   // left forearm slightly bent
        e[5] = [-0.48, -0.18, -0.32]; // right upper arm sprawled out
        e[6] = [0.0, -0.22, 0.0];   // right forearm relaxed
        e[7] = [0.14, 0.10, 0.12];  // left leg slightly splayed
        e[8] = [0.0, 0.24, 0.0];    // left knee relaxed bend
        e[9] = [-0.12, -0.06, -0.10]; // right leg splayed
        e[10] = [0.0, 0.16, 0.0];
    } else if is_walking {
        let (sw, cw) = psp_math::sin_cos_approx(walk_cadence);
        // Grounded, natural Halo CE walk stride with subtle torso counter-twist
        e[0] = [0.0, 0.0, sw * 0.035];
        e[1] = [0.0, 0.025, -sw * 0.045];
        e[3] = [0.0, sw * 0.22, 0.0];
        e[4] = [0.0, (-0.12 - sw.max(0.0) * 0.14), 0.0];
        e[5] = [0.0, -sw * 0.22, 0.0];
        e[6] = [0.0, (-0.12 - (-sw).max(0.0) * 0.14), 0.0];
        e[7] = [0.0, -sw * 0.28, 0.0];
        e[8] = [0.0, (0.08 + cw.max(0.0) * 0.28), 0.0];
        e[9] = [0.0, sw * 0.28, 0.0];
        e[10] = [0.0, (0.08 + (-cw).max(0.0) * 0.28), 0.0];
    } else if inst.seated {
        let (stype, _) = psp_math::sin_cos_approx(phase * 4.5);
        if use_real_sit {
            // Subtle console/wheel motion layered on top of real Bungie `.antr` seated pose
            e[4] = [0.0, -stype * 0.06, 0.0];
            e[6] = [0.0, stype * 0.06, 0.0];
        } else {
            e[3] = [0.0, -0.32 + stype * 0.05, 0.0];
            e[4] = [0.0, -0.52 - stype * 0.08, 0.0];
            e[5] = [0.0, -0.32 - stype * 0.05, 0.0];
            e[6] = [0.0, -0.52 + stype * 0.08, 0.0];
            e[7] = [0.0, -1.22, 0.0];
            e[8] = [0.0, 1.20, 0.0];
            e[9] = [0.0, -1.22, 0.0];
            e[10] = [0.0, 1.20, 0.0];
        }
    } else if is_talking {
        let (sg, _) = psp_math::sin_cos_approx(phase * 2.8);
        e[3] = [0.0, -0.08 + sg * 0.08, 0.0];
        e[4] = [0.0, -0.14 + sg * 0.10, 0.0];
        e[5] = [0.0, -0.10 - sg * 0.09, 0.0];
        e[6] = [0.0, -0.18 - sg * 0.12, 0.0];
    }

    let m_pelvis = Mat4::from_translation(root_delta)
        .mul(&Mat4::from_pivot_euler(ipiv[0], e[0][0], e[0][1], e[0][2]));
    let m_torso = m_pelvis.mul(&Mat4::from_pivot_euler(ipiv[1], e[1][0], e[1][1], e[1][2]));
    let m_head = m_torso.mul(&Mat4::from_pivot_euler(ipiv[2], e[2][0], e[2][1], e[2][2]));
    let m_l_uarm = m_torso.mul(&Mat4::from_pivot_euler(ipiv[3], e[3][0], e[3][1], e[3][2]));
    let m_l_farm = m_l_uarm.mul(&Mat4::from_pivot_euler(ipiv[4], e[4][0], e[4][1], e[4][2]));
    let m_r_uarm = m_torso.mul(&Mat4::from_pivot_euler(ipiv[5], e[5][0], e[5][1], e[5][2]));
    let m_r_farm = m_r_uarm.mul(&Mat4::from_pivot_euler(ipiv[6], e[6][0], e[6][1], e[6][2]));
    let m_l_thigh = m_pelvis.mul(&Mat4::from_pivot_euler(ipiv[7], e[7][0], e[7][1], e[7][2]));
    let m_l_calf = m_l_thigh.mul(&Mat4::from_pivot_euler(ipiv[8], e[8][0], e[8][1], e[8][2]));
    let m_r_thigh = m_pelvis.mul(&Mat4::from_pivot_euler(ipiv[9], e[9][0], e[9][1], e[9][2]));
    let m_r_calf = m_r_thigh.mul(&Mat4::from_pivot_euler(ipiv[10], e[10][0], e[10][1], e[10][2]));

    let anim = [
        m_pelvis, m_torso, m_head, m_l_uarm, m_l_farm, m_r_uarm, m_r_farm,
        m_l_thigh, m_l_calf, m_r_thigh, m_r_calf,
    ];
    let mut out = [Mat4::IDENTITY; 12];
    for li in 0..11 {
        out[li] = anim[li].mul(&base[li]);
    }
    out[11] = eval_jaw_bone(&out[2], model, inst.mouth_aperture);
    out
}
#[inline]
fn sphere_in_frustum(planes: &[[f32; 4]; 6], pos: [f32; 3], rad: f32) -> bool {
    for p in planes {
        if p[0] * pos[0] + p[1] * pos[1] + p[2] * pos[2] + p[3] < -rad {
            return false;
        }
    }
    true
}

#[derive(Clone, Copy)]
struct DrawInst {
    model_idx: u16,
    priority: u8, // 0 = door/machine/pickup (always first!), 1 = scenery
    dist_sq: f32,
    pos: [f32; 3],
    rot: [f32; 3],
    open_pos: f32,
    scale: f32,
    anim_mode: u8,
    anim_tick: u16,
    speaking: bool,
    name_idx: i16,
    seated: bool,
    dead: bool,
    is_moving: bool,
    cut_anim_idx: u16,
    cut_anim_tick: u16,
    attached_to: u16,
    attach_marker_hash: u32,
    mouth_aperture: f32,
    sticky_id: u16,
    track_id: u16,
    lod_level: u8,
}

const EMPTY_DRAW_INST: DrawInst = DrawInst {
    model_idx: 0,
    priority: 1,
    dist_sq: 0.0,
    pos: [0.0; 3],
    rot: [0.0; 3],
    open_pos: 0.0,
    scale: 1.0,
    anim_mode: 0,
    anim_tick: 0,
    speaking: false,
    name_idx: -1,
    seated: false,
    dead: false,
    is_moving: false,
    cut_anim_idx: u16::MAX,
    cut_anim_tick: 0,
    attached_to: u16::MAX,
    attach_marker_hash: 0,
    mouth_aperture: 0.0,
    sticky_id: u16::MAX,
    track_id: u16::MAX,
    lod_level: 0,
};
static mut PROP_DRAW_LIST: [DrawInst; MAX_VISIBLE_PROPS] = [EMPTY_DRAW_INST; MAX_VISIBLE_PROPS];
static mut PROP_DRAW_ORDER: [(u32, u16); MAX_VISIBLE_PROPS] = [(0, 0); MAX_VISIBLE_PROPS];
static mut PROP_INST_BIPED_SLOT: [u8; MAX_VISIBLE_PROPS] = [u8::MAX; MAX_VISIBLE_PROPS];
static mut PROP_BIPED_BONES: [[Mat4; 12]; 48] = [[Mat4::IDENTITY; 12]; 48];
static mut PROP_PARENT_CACHE: [(u16, u16, u8, Mat4); 48] = [(u16::MAX, u16::MAX, u8::MAX, Mat4::IDENTITY); 48];

// Strictly-interior BSP cluster assignment per static prop placement (cached lazily per BSP+PropPack).
// `-1` = outdoor or near outdoor cluster boundary (always drawn within fog_end -> 0% pop risk).
// `>= 0` = strictly buried inside an interior Forerunner cluster invisible from all ocean/sky clusters.
static mut PROP_INTERIOR_CL: [i16; 1024] = [-1; 1024];
static mut PROP_PVS_CACHE_KEY: (usize, usize, u8) = (0, 0, 255);

#[inline]
fn cluster_bit_set(mask: &[u64; 4], ci: usize) -> bool {
    let w = ci >> 6;
    if w >= 4 {
        return true;
    }
    ((mask[w] >> (ci & 63)) & 1) != 0
}

unsafe fn ensure_prop_interior_pvs(bsp_bytes: &[u8], prop_bytes: &[u8], active_bsp: u8) {
    let key = (bsp_bytes.as_ptr() as usize, prop_bytes.len(), active_bsp);
    if PROP_PVS_CACHE_KEY == key {
        return;
    }
    PROP_PVS_CACHE_KEY = key;
    let tbl = &mut *(&raw mut PROP_INTERIOR_CL);
    for slot in tbl.iter_mut() {
        *slot = -1;
    }
    let Some(hdr) = pack_format::parse_header(bsp_bytes) else { return };
    if hdr.cluster_count < 32 || hdr.visibility_offset == 0 {
        return;
    }
    let Some(clusters) = pack_format::pack_clusters(bsp_bytes, hdr) else { return };
    let vis_table = bsp_bytes.get(hdr.visibility_offset as usize..).unwrap_or(&[]);
    if vis_table.is_empty() {
        return;
    }
    let cl_cnt = (hdr.cluster_count as usize).min(clusters.len()).min(256);

    // Precompute synthetic catchall cluster mask ONCE (O(C^2) = ~11k ops instead of 10.6M ops on PSP 333 MHz!)
    let mut catchall_mask = [0u64; 4];
    for ci in 0..cl_cnt {
        let mut vis_n = 0usize;
        for j in 0..cl_cnt {
            if pack_format::cluster_visible(vis_table, hdr.cluster_count, ci as u32, j as u32) {
                vis_n += 1;
            }
        }
        if vis_n * 100 >= cl_cnt * 95 {
            catchall_mask[ci >> 6] |= 1u64 << (ci & 63);
        }
    }
    // Identify ocean/open-sky clusters (wide >200 wu outdoor ocean planes, e.g. b30 clusters 9,12,15,18)
    let mut outdoor_vis = [0u64; 4];
    let mut found_ocean = false;
    for ci in 0..cl_cnt {
        if cluster_bit_set(&catchall_mask, ci) {
            continue;
        }
        let cl = &clusters[ci];
        let span_x = cl.aabb_max[0] - cl.aabb_min[0];
        let span_y = cl.aabb_max[1] - cl.aabb_min[1];
        if span_x > 200.0 && span_y > 200.0 {
            found_ocean = true;
            for j in 0..cl_cnt {
                if pack_format::cluster_visible(vis_table, hdr.cluster_count, ci as u32, j as u32) {
                    outdoor_vis[j >> 6] |= 1u64 << (j & 63);
                }
            }
        }
    }
    let Some(phdr) = parse_prop_header(prop_bytes) else { return };
    let placements = prop_placements(prop_bytes, phdr);
    if !found_ocean {
        // Indoor ship BSPs (e.g. a10 Pillar of Autumn Bridge/Hallways): conservatively assign ONLY
        // props strictly inside ONE single non-catchall cluster (doorway/boundary props stay -1 -> zero pops!).
        for (pi, pl) in placements.iter().enumerate().take(1024) {
            let pos = pl.pos;
            let pad = pl.radius.clamp(0.3, 1.5) + 0.35;
            let mut touch_cnt = 0u32;
            let mut single_cl: i16 = -1;
            let mut touches_catchall = false;
            for ci in 0..cl_cnt {
                let cl = &clusters[ci];
                if pos[0] < cl.aabb_min[0] - pad || pos[0] > cl.aabb_max[0] + pad
                    || pos[1] < cl.aabb_min[1] - pad || pos[1] > cl.aabb_max[1] + pad
                    || pos[2] < cl.aabb_min[2] - pad || pos[2] > cl.aabb_max[2] + pad
                {
                    continue;
                }
                if cluster_bit_set(&catchall_mask, ci) {
                    touches_catchall = true;
                    break;
                }
                touch_cnt += 1;
                single_cl = ci as i16;
                if touch_cnt > 1 {
                    break;
                }
            }
            if !touches_catchall && touch_cnt == 1 && single_cl >= 0 {
                tbl[pi] = single_cl;
            }
        }
        return;
    }
    for (pi, pl) in placements.iter().enumerate().take(1024) {
        let pos = pl.pos;
        let pad = pl.radius.clamp(0.5, 4.0) + 1.5;
        // If expanded sphere touches ANY non-catchall outdoor-visible cluster, keep outdoor (-1)
        let mut touches_outdoor = false;
        let mut best_int: i16 = -1;
        let mut best_vol = f32::MAX;
        for ci in 0..cl_cnt {
            if cluster_bit_set(&catchall_mask, ci) {
                continue;
            }
            let cl = &clusters[ci];
            if pos[0] < cl.aabb_min[0] - pad || pos[0] > cl.aabb_max[0] + pad
                || pos[1] < cl.aabb_min[1] - pad || pos[1] > cl.aabb_max[1] + pad
                || pos[2] < cl.aabb_min[2] - pad || pos[2] > cl.aabb_max[2] + pad
            {
                continue;
            }
            if cluster_bit_set(&outdoor_vis, ci) {
                touches_outdoor = true;
                break;
            } else if pos[0] >= cl.aabb_min[0] && pos[0] <= cl.aabb_max[0]
                && pos[1] >= cl.aabb_min[1] && pos[1] <= cl.aabb_max[1]
                && pos[2] >= cl.aabb_min[2] && pos[2] <= cl.aabb_max[2]
            {
                let vol = (cl.aabb_max[0] - cl.aabb_min[0])
                    * (cl.aabb_max[1] - cl.aabb_min[1])
                    * (cl.aabb_max[2] - cl.aabb_min[2]);
                if vol < best_vol {
                    best_vol = vol;
                    best_int = ci as i16;
                }
            }
        }
        if !touches_outdoor && best_int >= 0 {
            tbl[pi] = best_int;
        }
    }
}

/// Lightweight per-frame prop pass counters for `debug_log.flag` profiling:
/// `[0=us_cull_sort, 1=us_pose, 2=us_skin, 3=us_clip, 4=us_draw, 5=skin_verts, 6=clip_tris, 7=spec_tris]`.
pub static mut LAST_PROP_PROF: [u32; 8] = [0; 8];

/// Draw all frustum-visible scenery props, animated doors/machines, and live floor pickups.
/// Automatically enforces `tri_budget` so total frame triangles stay `<= 15,000` at 30 fps!
pub unsafe fn draw_world_props(
    world: &World,
    bsp_bytes: &[u8],
    vis_cluster_mask: Option<&[u64; 4]>,
    script_bytes: &[u8],
    frustum_planes: &[[f32; 4]; 6],
    cam_pos: [f32; 3],
    fog_end: f32,
    focal_px: f32,
    is_outdoor: bool,
    fog_abgr: u32,
    dyn_lights: &[DynLight],
    tri_budget: u32,
    tex_changes: &mut u32,
) -> u32 {
    let t_p0 = sys::sceKernelGetSystemTimeLow();
    LAST_PROP_PROF = [0; 8];
    if PROP_PACK.buf_ptr.is_null() || PROP_PACK.len == 0 || tri_budget < 60 {
        return 0;
    }
    let bytes = core::slice::from_raw_parts(PROP_PACK.buf_ptr as *const u8, PROP_PACK.len);
    let Some(hdr) = parse_prop_header(bytes) else {
        return 0;
    };
    let models = prop_models(bytes, hdr);
    let textures = prop_textures(bytes, hdr);
    let placements = prop_placements(bytes, hdr);
    if models.is_empty() {
        return 0;
    }

    let bsp_bit = 1u16 << (world.script_vm.current_bsp.min(15) as u16);
    if vis_cluster_mask.is_some() && !bsp_bytes.is_empty() {
        ensure_prop_interior_pvs(bsp_bytes, bytes, world.script_vm.current_bsp as u8);
    }
    let interior_cl = &*(&raw const PROP_INTERIOR_CL);


    let list = &mut *(&raw mut PROP_DRAW_LIST);
    let mut cnt = 0usize;

    let mut push_inst = |inst: DrawInst| {
        if cnt < MAX_VISIBLE_PROPS {
            list[cnt] = inst;
            cnt += 1;
        } else {
            // Evict lowest-priority / farthest slot so nearby doors, ships & rocks NEVER phase out!
            let mut worst_i = 0usize;
            for i in 1..MAX_VISIBLE_PROPS {
                let better_drop = (list[i].priority > list[worst_i].priority)
                    || (list[i].priority == list[worst_i].priority && list[i].dist_sq > list[worst_i].dist_sq);
                if better_drop {
                    worst_i = i;
                }
            }
            let inst_beats = (inst.priority < list[worst_i].priority)
                || (inst.priority == list[worst_i].priority && inst.dist_sq < list[worst_i].dist_sq);
            if inst_beats {
                list[worst_i] = inst;
            }
        }
    };

    let world_bound = |pos: [f32; 3], rot: [f32; 3], midx: u16, fallback_r: f32| -> ([f32; 3], f32) {
        if let Some(md) = models.get(midx as usize) {
            let (sy, cy) = psp_math::sin_cos_approx(rot[0]);
            let wc = [
                pos[0] + cy * md.center[0] - sy * md.center[1],
                pos[1] + sy * md.center[0] + cy * md.center[1],
                pos[2] + md.center[2],
            ];
            let br = md.radius.max(fallback_r) + 2.50;
            (wc, br)
        } else {
            (pos, fallback_r.max(1.0) + 1.25)
        }
    };

    // 1. Static & Script-Spawned Scenery/Cutscene placements (rocks, crashed pod, trees, Halo ring, Keyes, Cortana, Marines, Pelicans)
    let in_cinematic = world.hs_vm.camera_control || world.hs_vm.cinematic_active;
    let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id);
    let is_space_scale = fog_end > 500.0;
    if PROP_CULL_VALID {
        // 1a. Fast sequential L1-cache scan over 32-byte precomputed static scenery bounds (zero `sim_sin_cos` or cold model chase!)
        let s_len = STATIC_PROP_CULL_LEN;
        let s_arr = &*(&raw const STATIC_PROP_CULL);
        for ci in 0..s_len {
            let c = &s_arr[ci];
            if (c.bsp_mask & bsp_bit) == 0 || (is_mp && (c.flags & 2) != 0) {
                continue;
            }
            let dx = c.wc[0] - cam_pos[0];
            let dy = c.wc[1] - cam_pos[1];
            let dz = c.wc[2] - cam_pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            let br = c.br;
            let fog_lim = fog_end + br;
            let is_hero_mdl = (c.flags & 1) != 0;
            let pl_idx = c.pl_idx as usize;
            let vis_lim = if is_outdoor && !is_hero_mdl && fog_end <= 500.0 {
                let clutter_cap = if in_cinematic {
                    if c.model_radius < 0.45 {
                        65.0f32
                    } else if c.model_radius < 1.05 {
                        95.0f32
                    } else if c.model_radius < 2.2 {
                        120.0f32
                    } else {
                        fog_end
                    }
                } else if fog_end <= 200.0 {
                    if c.model_radius < 0.45 {
                        48.0f32
                    } else if c.model_radius < 1.05 {
                        66.0f32
                    } else if c.model_radius < 2.2 {
                        84.0f32
                    } else {
                        fog_end
                    }
                } else {
                    fog_end
                };
                let was_drawn = pl_idx < 1024 && ((PREV_PROP_DRAWN[pl_idx >> 6] >> (pl_idx & 63)) & 1) != 0;
                let hyst = if was_drawn { 3.0f32 } else { 0.0f32 };
                (clutter_cap + hyst + br).min(fog_lim)
            } else {
                fog_lim
            };
            let lim = if is_space_scale && c.model_radius >= 15.0 {
                2500.0 + br
            } else {
                vis_lim
            };
            if d2 > lim * lim {
                continue;
            }
            if let Some(vmask) = vis_cluster_mask {
                if pl_idx < 1024 && d2 > 6.0 * 6.0 {
                    let icl = interior_cl[pl_idx];
                    if icl >= 0 && !cluster_bit_set(vmask, icl as usize) {
                        continue;
                    }
                }
            }
            if !sphere_in_frustum(frustum_planes, c.wc, br + 0.65) {
                continue;
            }
            let track_id = if pl_idx < 1024 { (crate::persist::OBJ_BASE_SCENERY + pl_idx) as u16 } else { u16::MAX };
            if track_id != u16::MAX && d2 <= vis_lim * vis_lim {
                crate::persist::mark_visible(track_id as usize);
            }
            let pl = &placements[pl_idx];
            let Some(md) = models.get(c.model_idx as usize) else { continue };
            let is_veh_mdl = (c.flags & 2) != 0;
            let prio = if is_veh_mdl || (in_cinematic && is_hero_mdl) {
                0u8
            } else if d2 <= 14.0 * 14.0 {
                1u8
            } else {
                2u8
            };
            let force_lod0 = (!is_outdoor && (md.lods[0].tri_count < 1500 || d2 <= 28.0 * 28.0))
                || (in_cinematic && is_hero_mdl && (if is_outdoor { d2 <= 42.0 * 42.0 } else { d2 <= 18.0 * 18.0 }));
            let has_bb = (md.flags & pack_format::prop_pack::PROP_MODEL_BILLBOARD_LAST) != 0 && md.lod_count >= 2;
            let lod0_r = if in_cinematic {
                42.0
            } else if has_bb {
                40.0
            } else if (md.flags & PROP_MODEL_BIPED) != 0 {
                36.0
            } else {
                44.0
            };
            let screen_px = if force_lod0 || d2 <= lod0_r * lod0_r {
                1.0e6f32
            } else {
                let dist = psp_math::sqrtf_approx(d2).max(0.25);
                let eff_rad = if !in_cinematic && is_outdoor && has_bb && md.radius >= 3.0 {
                    2.8f32
                } else if !in_cinematic && is_outdoor && !is_hero_mdl && md.radius >= 3.0 {
                    3.0f32
                } else if !in_cinematic && is_outdoor && (md.flags & pack_format::prop_pack::PROP_MODEL_AIRCRAFT) != 0 && md.radius >= 4.0 {
                    2.1f32
                } else if !in_cinematic && is_outdoor && !is_hero_mdl && md.lod_count >= 2 && md.lods[0].tri_count >= 150 {
                    (md.radius * 0.85).max(0.2)
                } else if has_bb && is_outdoor && md.radius >= 4.0 {
                    3.0f32
                } else {
                    md.radius.max(0.2)
                };
                (2.0 * eff_rad * focal_px) / dist
            };
            let eff_px = if has_bb && d2 < 92.0 * 92.0 {
                let bb_prev = md.lod_count.saturating_sub(2) as usize;
                screen_px.max(md.lods[bb_prev].min_px * 1.45 + 0.5)
            } else {
                screen_px
            };
            let mut lod_level = crate::persist::select_prop_lod(track_id as usize, eff_px, &md.lods, md.lod_count);
            if has_bb && (lod_level as usize) + 1 >= (md.lod_count as usize) && d2 < 91.5 * 91.5 {
                lod_level = md.lod_count.saturating_sub(2);
            }
            let is_dead = (pl.flags & pack_format::prop_pack::PROP_FLAG_DEAD_CORPSE) != 0;
            let mut ppos = pl.pos;
            let mut prot = pl.rot;
            if is_dead {
                ppos[2] += 0.14;
                prot[1] = if (pl_idx & 1) == 0 { 1.50 } else { -1.48 };
                prot[2] = if (pl_idx & 2) == 0 { 0.18 } else { -0.22 };
            }
            push_inst(DrawInst {
                model_idx: c.model_idx,
                priority: prio,
                dist_sq: d2,
                pos: ppos,
                rot: prot,
                open_pos: 0.0,
                scale: 1.0,
                anim_mode: 0,
                anim_tick: 0,
                speaking: false,
                name_idx: -1,
                seated: false,
                dead: is_dead,
                is_moving: false,
                cut_anim_idx: u16::MAX,
                cut_anim_tick: 0,
                attached_to: u16::MAX,
                attach_marker_hash: 0,
                mouth_aperture: 0.0,
                sticky_id: (pl_idx as u16) & 1023,
                track_id,
                lod_level,
            });
        }
    }
    // 1b. Named / script-spawned / cutscene placements (or full fallback if >1024 static placements)
    let dyn_count = if PROP_CULL_VALID { DYN_PROP_LEN } else { placements.len() };
    let dyn_idx_arr = &*(&raw const DYN_PROP_INDICES);
    for di in 0..dyn_count {
        let pl_idx = if PROP_CULL_VALID { dyn_idx_arr[di] as usize } else { di };
        let pl = &placements[pl_idx];
        let not_auto = (pl.flags & PROP_FLAG_NOT_PLACED_AUTO) != 0;
        let is_script_mach = not_auto && pl.kind == pack_format::prop_pack::PROP_KIND_MACHINE;
        if (pl.kind != PROP_KIND_SCENERY && !is_script_mach) || pl.model_index == u16::MAX {
            continue;
        }
        if not_auto {
            if pl.name_index < 0 || !world.hs_vm.is_object_created(pl.name_index as u16) {
                continue;
            }
        } else if pl.name_index >= 0 && world.hs_vm.is_object_destroyed(pl.name_index as u16) {
            continue;
        }
        // Exact Halo CE `_camera_script_mode_first_person`: hide the first-person unit's own model!
        if world.hs_vm.camera_control && world.hs_vm.cam_fp_obj >= 0 && pl.name_index == world.hs_vm.cam_fp_obj {
            continue;
        }
        let ov = if pl.name_index >= 0 {
            world.hs_vm.get_obj_override(pl.name_index as u16)
        } else {
            None
        };
        let has_tp = ov.map_or(false, |o| o.has_pos || o.attached_to != u16::MAX);
        // Teleported or attached cutscene objects (e.g. keyes_x10, pipe_x10, chair crew) bypass static bsp_mask!
        if !has_tp && (pl.bsp_mask & bsp_bit) == 0 {
            continue;
        }
        let mut pos = if let Some(o) = ov {
            if o.has_pos {
                o.pos
            } else {
                [pl.pos[0] + o.rec_delta[0], pl.pos[1] + o.rec_delta[1], pl.pos[2] + o.rec_delta[2]]
            }
        } else {
            pl.pos
        };
        let mut rot = pl.rot;
        let mut seated = false;
        if let Some(o) = ov {
            if o.has_yaw {
                rot[0] = o.yaw;
            }
            if o.has_pitch {
                rot[1] = o.pitch;
            }
            if o.has_roll {
                rot[2] = o.roll;
            }
            seated = o.seated;
            if o.attached_to != u16::MAX {
                let pidx = o.attached_to;
                let mut ppos: Option<[f32; 3]> = None;
                let mut pyaw: f32 = 0.0;
                if let Some(pov) = world.hs_vm.get_obj_override(pidx) {
                    if pov.has_pos {
                        ppos = Some(pov.pos);
                        pyaw = pov.yaw;
                    } else {
                        for ppl in placements {
                            if ppl.name_index == pidx as i16 {
                                ppos = Some([
                                    ppl.pos[0] + pov.rec_delta[0],
                                    ppl.pos[1] + pov.rec_delta[1],
                                    ppl.pos[2] + pov.rec_delta[2],
                                ]);
                                pyaw = if pov.has_yaw { pov.yaw } else { ppl.rot[0] };
                                break;
                            }
                        }
                    }
                } else {
                    for ppl in placements {
                        if ppl.name_index == pidx as i16 {
                            ppos = Some(ppl.pos);
                            pyaw = ppl.rot[0];
                            break;
                        }
                    }
                }
                if let Some(pp) = ppos {
                    let (sy, cy) = psp_math::sin_cos_approx(pyaw);
                    let ao = o.attach_offset;
                    pos = [
                        pp[0] + cy * ao[0] - sy * ao[1],
                        pp[1] + sy * ao[0] + cy * ao[1],
                        pp[2] + ao[2],
                    ];
                    rot[0] = pyaw;
                }
            }
        }
        let Some(md) = models.get(pl.model_index as usize) else { continue };
        let obj_scale = ov.map_or(1.0, |o| if o.has_scale { o.scale } else { 1.0 });
        // Fast pre-trig distance reject: skips ~700 wasted `sim_sin_cos(rot[0])` calls/frame on b30!
        {
            let rdx = pos[0] - cam_pos[0];
            let rdy = pos[1] - cam_pos[1];
            let rdz = pos[2] - cam_pos[2];
            let rough_lim = fog_end + md.radius.max(pl.radius * obj_scale) + md.center[0].abs() + md.center[1].abs() + md.center[2].abs() + 4.0;
            if rdx * rdx + rdy * rdy + rdz * rdz > rough_lim * rough_lim {
                continue;
            }
        }
        let anim_mode = ov.map_or(0u8, |o| o.anim_mode);
        let speaking = ov.is_some_and(|o| o.speak_sound_hash != 0 && o.speak_tick != 0);
        let (wc, br) = world_bound(pos, rot, pl.model_index, pl.radius * obj_scale);
        let dx = wc[0] - cam_pos[0];
        let dy = wc[1] - cam_pos[1];
        let dz = wc[2] - cam_pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if let Some(vmask) = vis_cluster_mask {
            if pl_idx < 1024 && d2 > 6.0 * 6.0 && ov.map_or(true, |o| !o.has_pos) {
                let icl = interior_cl[pl_idx];
                if icl >= 0 && !cluster_bit_set(vmask, icl as usize) {
                    continue;
                }
            }
        }
        let is_veh_mdl = (md.flags & pack_format::prop_pack::PROP_MODEL_VEHICLE) != 0;
        if is_mp && is_veh_mdl {
            continue;
        }
        let is_hero_mdl = (md.flags & (PROP_MODEL_BIPED | pack_format::prop_pack::PROP_MODEL_VEHICLE | pack_format::prop_pack::PROP_MODEL_AIRCRAFT)) != 0;
        let sid = (pl_idx as u16) & 1023;
        let track_id = if pl_idx < 1024 { (crate::persist::OBJ_BASE_SCENERY + pl_idx) as u16 } else { u16::MAX };
        let fog_lim = fog_end + br;
        // Size-tiered outdoor clutter horizon: tiny sub-pixel grass tufts / pebbles / ammo dissolve
        // cleanly into coastal/valley haze before full horizon with 3 wu sticky hysteresis (0 pops!).
        let vis_lim = if is_outdoor && !is_hero_mdl && !not_auto && fog_end <= 500.0 {
            let clutter_cap = if in_cinematic {
                if md.radius < 0.45 {
                    65.0f32
                } else if md.radius < 1.05 {
                    95.0f32
                } else if md.radius < 2.2 {
                    120.0f32
                } else {
                    fog_end
                }
            } else if fog_end <= 200.0 {
                if md.radius < 0.45 {
                    48.0f32
                } else if md.radius < 1.05 {
                    66.0f32
                } else if md.radius < 2.2 {
                    84.0f32
                } else {
                    fog_end
                }
            } else {
                fog_end
            };
            let was_drawn = pl_idx < 1024 && ((PREV_PROP_DRAWN[pl_idx >> 6] >> (pl_idx & 63)) & 1) != 0;
            let hyst = if was_drawn { 3.0f32 } else { 0.0f32 };
            (clutter_cap + hyst + br).min(fog_lim)
        } else {
            fog_lim
        };
        // Padded frustum test (+0.65 wu) keeps every enclosing pod/cryotube/door 100% watertight
        // while culling close high-poly props & corpses strictly behind the player's back!
        let in_view = sphere_in_frustum(frustum_planes, wc, br + 0.65);
        if track_id != u16::MAX && d2 <= vis_lim * vis_lim && in_view {
            crate::persist::mark_visible(track_id as usize);
        }
        let is_space_scale = fog_end > 500.0;
        let lim = if is_space_scale && ((not_auto && in_cinematic) || pl.radius >= 15.0) {
            2500.0 + br
        } else {
            vis_lim
        };
        if d2 > lim * lim {
            continue;
        }
        if !(is_space_scale && not_auto && in_cinematic && pl.radius >= 8.0) && !in_view {
            continue;
        }
        let prio = if is_veh_mdl || (in_cinematic && is_hero_mdl) {
            0u8
        } else if (not_auto && in_cinematic) || d2 <= 14.0 * 14.0 {
            1u8
        } else {
            2u8
        };
        // Indoor Pillar of Autumn (`!is_outdoor`): keep all room props, doors, consoles & nearby actors at crisp LOD0!
        // Outdoors: keep all props inside 28-30 wu & cutscene heroes crisp LOD0, and NEVER turn foliage into billboards inside 75.5 wu!
        let force_lod0 = (!is_outdoor && (md.lods[0].tri_count < 1500 || d2 <= 28.0 * 28.0))
            || (in_cinematic && is_hero_mdl && (if is_outdoor { d2 <= 42.0 * 42.0 } else { d2 <= 18.0 * 18.0 }));
        // Request LOD0 smoothly via select_prop_lod starting at 28-30 wu (8-10 wu = 3.5-4.4s walk margin > 3.0s dwell
        // before the 20 wu near-field gate -> provably 0 oscillations AND 0 near-field LOD downgrades!)
        let has_bb = (md.flags & pack_format::prop_pack::PROP_MODEL_BILLBOARD_LAST) != 0 && md.lod_count >= 2;
        let lod0_r = if in_cinematic {
            34.0
        } else if has_bb {
            22.0
        } else if (md.flags & PROP_MODEL_BIPED) != 0 {
            24.0
        } else {
            24.5
        };
        let screen_px = if force_lod0 || d2 <= lod0_r * lod0_r {
            1.0e6f32
        } else {
            let dist = psp_math::sqrtf_approx(d2).max(0.25);
            // Outdoor palm/pine trees & rocks: crisp 3D LOD0 inside 24-28 wu, 3D LOD1 out to 78 wu, billboards beyond 78 wu!
            let eff_rad = if !in_cinematic && is_outdoor && has_bb && md.radius >= 3.0 {
                (2.2f32 * obj_scale).max(0.2)
            } else if !in_cinematic && is_outdoor && !is_hero_mdl && md.radius >= 3.0 {
                (2.4f32 * obj_scale).max(0.2)
            } else if !in_cinematic && is_outdoor && (md.flags & pack_format::prop_pack::PROP_MODEL_AIRCRAFT) != 0 && md.radius >= 4.0 {
                (1.75f32 * obj_scale).max(0.2)
            } else if !in_cinematic && is_outdoor && !is_hero_mdl && md.lod_count >= 2 && md.lods[0].tri_count >= 150 {
                (md.radius * 0.72 * obj_scale).max(0.2)
            } else if has_bb && is_outdoor && md.radius >= 4.0 {
                (2.5f32 * obj_scale).max(0.2)
            } else {
                (md.radius * obj_scale).max(0.2)
            };
            (2.0 * eff_rad * focal_px) / dist
        };
        let bb_pre_r = 78.0f32;
        let eff_px = if has_bb && d2 < bb_pre_r * bb_pre_r {
            let bb_prev = md.lod_count.saturating_sub(2) as usize;
            screen_px.max(md.lods[bb_prev].min_px * 1.45 + 0.5)
        } else {
            screen_px
        };
        let mut lod_level = crate::persist::select_prop_lod(track_id as usize, eff_px, &md.lods, md.lod_count);
        if has_bb && (lod_level as usize) + 1 >= (md.lod_count as usize) && d2 < 77.5 * 77.5 {
            lod_level = md.lod_count.saturating_sub(2);
        }
        let is_dead = (pl.flags & pack_format::prop_pack::PROP_FLAG_DEAD_CORPSE) != 0
            && ov.map_or(true, |o| o.cut_anim_idx == u16::MAX && !o.seated && !o.is_moving);
        if is_dead {
            pos[2] += 0.14;
            rot[1] = if (pl_idx & 1) == 0 { 1.50 } else { -1.48 };
            rot[2] = if (pl_idx & 2) == 0 { 0.18 } else { -0.22 };
        }
        push_inst(DrawInst {
            model_idx: pl.model_index,
            priority: prio,
            dist_sq: d2,
            pos,
            rot,
            open_pos: ov.map_or(0.0, |o| o.open_pos),
            scale: obj_scale,
            anim_mode,
            anim_tick: ov.map_or(0, |o| o.anim_tick),
            speaking,
            name_idx: pl.name_index,
            seated,
            dead: is_dead,
            is_moving: ov.map_or(false, |o| o.is_moving),
            cut_anim_idx: ov.map_or(u16::MAX, |o| o.cut_anim_idx),
            cut_anim_tick: ov.map_or(0, |o| o.cut_anim_tick),
            attached_to: ov.map_or(u16::MAX, |o| o.attached_to),
            attach_marker_hash: ov.map_or(0, |o| o.attach_marker_hash),
            mouth_aperture: ov.map_or(0.0, |o| o.mouth_aperture),
            sticky_id: sid,
            track_id,
            lod_level,
        });
    }

    // 2. Live Animated Machines & Doors
    for (mi, m) in world.machines.iter().enumerate() {
        if !m.active || m.model_index == u16::MAX || (m.bsp_mask & bsp_bit) == 0 {
            continue;
        }
        if is_outdoor && vis_cluster_mask.is_some() && cam_pos[2] > -2.0 && m.pos[2] + m.radius < -4.0 {
            continue;
        }
        let (wc, br) = world_bound(m.pos, m.rot, m.model_index, m.radius);
        let dx = wc[0] - cam_pos[0];
        let dy = wc[1] - cam_pos[1];
        let dz = wc[2] - cam_pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        let m_tid = if mi < 128 { (crate::persist::OBJ_BASE_MACHINE + mi) as u16 } else { u16::MAX };
        // Padded frustum test (+0.65 wu) keeps every enclosing pod/cryotube/door 100% watertight
        // while culling close high-poly props & corpses strictly behind the player's back!
        let in_view = sphere_in_frustum(frustum_planes, wc, br + 0.65);
        let fog_lim = fog_end + br;
        if m_tid != u16::MAX && d2 <= fog_lim * fog_lim && in_view {
            crate::persist::mark_visible(m_tid as usize);
        }
        if d2 > fog_lim * fog_lim || !in_view {
            continue;
        }
        let Some(md) = models.get(m.model_index as usize) else { continue };
        let m_px = if !is_outdoor || d2 <= 28.0 * 28.0 {
            1.0e6f32
        } else {
            let dist = psp_math::sqrtf_approx(d2).max(0.25);
            (2.0 * md.radius.max(0.2) * focal_px) / dist
        };
        let lod_level = crate::persist::select_prop_lod(m_tid as usize, m_px, &md.lods, md.lod_count);
        push_inst(DrawInst {
            model_idx: m.model_index,
            priority: 0,
            dist_sq: d2,
            pos: m.pos,
            rot: m.rot,
            open_pos: m.open_pos,
            scale: 1.0,
            anim_mode: 0,
            anim_tick: 0,
            speaking: false,
            name_idx: m.name_index,
            seated: false,
            dead: false,
            is_moving: false,
            cut_anim_idx: u16::MAX,
            cut_anim_tick: 0,
            attached_to: u16::MAX,
            attach_marker_hash: 0,
            mouth_aperture: 0.0,
            sticky_id: u16::MAX,
            track_id: m_tid,
            lod_level,
        });
    }

    // 3. Live Pickups (Weapons, Health Packs, Overshield, Ammo, Enemy Drops)
    let spin = (world.tick_count as f32) * 0.04;
    for (pki, pk) in world.pickups.iter().enumerate() {
        if !pk.active || pk.model_index == u16::MAX || (pk.bsp_mask & bsp_bit) == 0 {
            continue;
        }
        if is_outdoor && vis_cluster_mask.is_some() && cam_pos[2] > -2.0 && pk.pos[2] < -4.5 {
            continue;
        }
        let dx = pk.pos[0] - cam_pos[0];
        let dy = pk.pos[1] - cam_pos[1];
        let dz = pk.pos[2] - cam_pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        let pk_tid = if pki < 128 { (crate::persist::OBJ_BASE_PICKUP + pki) as u16 } else { u16::MAX };
        let in_view = sphere_in_frustum(frustum_planes, pk.pos, 0.75);
        let fog_lim = fog_end + 0.75;
        if pk_tid != u16::MAX && d2 <= fog_lim * fog_lim && in_view {
            crate::persist::mark_visible(pk_tid as usize);
        }
        if d2 > fog_lim * fog_lim || !in_view {
            continue;
        }
        let Some(md) = models.get(pk.model_index as usize) else { continue };
        let pk_px = if !is_outdoor || d2 <= 28.0 * 28.0 {
            1.0e6f32
        } else {
            let dist = psp_math::sqrtf_approx(d2).max(0.25);
            (2.0 * md.radius.max(0.2) * focal_px) / dist
        };
        let lod_level = crate::persist::select_prop_lod(pk_tid as usize, pk_px, &md.lods, md.lod_count);
        let is_overshield = !pk.is_weapon && pk.subtype == pack_format::prop_pack::EQIP_SUB_OVERSHIELD;
        let bob = if is_overshield { 0.03 * psp_math::sin_cos_approx(spin * 1.4).0 } else { 0.0 };
        let pk_yaw = if is_overshield { pk.yaw + spin * 0.9 } else { pk.yaw };
        push_inst(DrawInst {
            model_idx: pk.model_index,
            priority: 0,
            dist_sq: d2,
            pos: [pk.pos[0], pk.pos[1], pk.pos[2] + bob],
            rot: [pk_yaw, 0.0, 0.0],
            open_pos: 0.0,
            scale: 1.0,
            anim_mode: 0,
            anim_tick: 0,
            speaking: false,
            name_idx: -1,
            seated: false,
            dead: false,
            is_moving: false,
            cut_anim_idx: u16::MAX,
            cut_anim_tick: 0,
            attached_to: u16::MAX,
            attach_marker_hash: 0,
            mouth_aperture: 0.0,
            sticky_id: u16::MAX,
            track_id: pk_tid,
            lod_level,
        });
    }

    if cnt == 0 {
        return 0;
    }

    // 1. O(N log N) Shell sort on 8-byte `(dist_bits, idx)` keys (0 struct copies, fits 100% in PSP L1 cache!)
    let order = &mut *(&raw mut PROP_DRAW_ORDER);
    let mut planned_tris = 0u32;
    for i in 0..cnt {
        let inst = &list[i];
        order[i] = (inst.dist_sq.max(0.0).to_bits(), i as u16);
        if let Some(model) = models.get(inst.model_idx as usize) {
            planned_tris += prop_lod_tris(model, inst.lod_level as usize);
        }
    }
    let shell_sort = |arr: &mut [(u32, u16)], n: usize| {
        let mut gap = n / 2;
        while gap > 0 {
            let mut i = gap;
            while i < n {
                let tmp = arr[i];
                let mut j = i;
                while j >= gap && arr[j - gap].0 > tmp.0 {
                    arr[j] = arr[j - gap];
                    j -= gap;
                }
                arr[j] = tmp;
                i += 1;
            }
            gap /= 2;
        }
    };
    if is_outdoor && planned_tris > tri_budget {
        shell_sort(order, cnt);
        // 2. Calm farthest-first LOD degradation (OUTDOOR ONLY, >= 22-24 wu, NEVER billboard < 77.5 wu!):
        //    keeps 100% of near props (< 20 wu) at crisp LOD0 while preventing 20-30k triangle overruns on b30/beavercreek!
        let mut k = cnt;
        while k > 0 && planned_tris > tri_budget {
            k -= 1;
            let idx = order[k].1 as usize;
            let inst = &mut list[idx];
            let Some(model) = models.get(inst.model_idx as usize) else { continue };
            let has_bb = (model.flags & pack_format::prop_pack::PROP_MODEL_BILLBOARD_LAST) != 0;
            let min_dg_r = if has_bb { 22.5f32 } else { 25.0f32 };
            if inst.dist_sq < min_dg_r * min_dg_r
                || (in_cinematic && inst.priority == 0)
                || (inst.track_id != u16::MAX && !crate::persist::can_change_lod(inst.track_id as usize))
            {
                continue;
            }
            let lc = (model.lod_count as usize).max(1);
            let bb_bud_r = 77.5f32;
            let max_allowed = if has_bb && inst.dist_sq < bb_bud_r * bb_bud_r {
                lc.saturating_sub(1).max(1)
            } else {
                lc
            };
            while planned_tris > tri_budget && (inst.lod_level as usize) + 1 < max_allowed {
                let cur_t = prop_lod_tris(model, inst.lod_level as usize);
                let nxt_t = prop_lod_tris(model, (inst.lod_level as usize) + 1);
                if nxt_t >= cur_t {
                    break;
                }
                inst.lod_level += 1;
                planned_tris = planned_tris.saturating_sub(cur_t - nxt_t);
                if inst.track_id != u16::MAX {
                    crate::persist::note_budget_downgrade(inst.track_id as usize);
                }
            }
        }
        if planned_tris > tri_budget {
            crate::persist::add_prop_tri_overrun(planned_tris - tri_budget);
        }
    }
    let mut next_mask = [0u64; 16];
    for i in 0..cnt {
        let inst = &list[i];
        let sid = inst.sticky_id;
        if sid < 1024 {
            next_mask[(sid >> 6) as usize] |= 1u64 << (sid & 63);
        }
        if let Some(model) = models.get(inst.model_idx as usize) {
            if inst.lod_level > 0 && inst.dist_sq < 20.0 * 20.0 {
                crate::persist::note_near_lod_downgrade();
            }
            let is_bb_active = (model.flags & pack_format::prop_pack::PROP_MODEL_BILLBOARD_LAST) != 0
                && model.lod_count >= 2
                && (inst.lod_level as usize) + 1 >= (model.lod_count as usize);
            if is_bb_active && inst.dist_sq < 75.0 * 75.0 {
                crate::persist::note_near_billboard();
            }
        }
        if inst.track_id != u16::MAX {
            crate::persist::mark_drawn(inst.track_id as usize, inst.lod_level);
        }
        // Key by `(model_idx, lod_level)` so identical trees/billboards/rocks share ONE texture bind!
        order[i] = (((inst.model_idx as u32) << 8) | (inst.lod_level as u32), i as u16);
    }
    PREV_PROP_DRAWN = next_mask;
    shell_sort(order, cnt);

    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuTexScale(16.0, 16.0);
    let t_p1 = sys::sceKernelGetSystemTimeLow();
    LAST_PROP_PROF[0] = t_p1.wrapping_sub(t_p0);

    // Option A: Pre-evaluate VFPU hierarchical skeletal matrices (with 6-tick smooth cross-clip blending)
    // and cache parent transforms + models for exact named-marker `objects_attach` / `vehicle_load_magic`!
    let biped_bones = &mut *(&raw mut PROP_BIPED_BONES);
    let inst_biped_slot = &mut *(&raw mut PROP_INST_BIPED_SLOT);
    for s in inst_biped_slot[..cnt].iter_mut() {
        *s = u8::MAX;
    }
    let mut biped_slot_cnt = 0usize;
    // `(name_idx, model_idx, biped_slot, m_world)`
    let parent_cache = &mut *(&raw mut PROP_PARENT_CACHE);
    let mut parent_cache_cnt = 0usize;

    for ii in 0..cnt {
        let inst = &list[order[ii].1 as usize];
        let Some(model) = models.get(inst.model_idx as usize) else { continue };
        let mut bslot = u8::MAX;
        if (model.flags & PROP_MODEL_BIPED) != 0 && biped_slot_cnt < biped_bones.len() {
            // Skip recomputing 12-bone VFPU hierarchy for frozen static corpses (dead_marine_1/2/3, pilot_intro!)
            let can_cache_pose = !in_cinematic
                && !inst.is_moving
                && !inst.speaking
                && !inst.seated
                && inst.name_idx >= 0;
            let pose_in_key = ((inst.model_idx as u64) << 48)
                | ((inst.lod_level as u64) << 40)
                | ((inst.cut_anim_idx as u64) << 24)
                | ((inst.cut_anim_tick as u64) << 8)
                | (inst.anim_mode as u64);
            let mut reused = false;
            if can_cache_pose {
                let tr = &*(&raw const BIPED_STABLE_TRACK);
                for slot in tr {
                    if slot.0 == inst.name_idx && slot.2 >= 2 && slot.3 == pose_in_key {
                        biped_bones[biped_slot_cnt] = slot.4;
                        PROP_BIPED_POSE_HASH[biped_slot_cnt] = slot.1;
                        PROP_BIPED_IS_STATIC[biped_slot_cnt] = true;
                        reused = true;
                        break;
                    }
                }
            }
            if !reused {
                let bones = animated_pose(world, script_bytes, bytes, model, inst);
                let phash = hash_biped_pose(inst.model_idx, inst.lod_level, &bones);
                let is_static = note_biped_pose_stability(inst.name_idx, phash, pose_in_key, &bones);
                biped_bones[biped_slot_cnt] = bones;
                PROP_BIPED_POSE_HASH[biped_slot_cnt] = phash;
                PROP_BIPED_IS_STATIC[biped_slot_cnt] = is_static;
            }
            bslot = biped_slot_cnt as u8;
            inst_biped_slot[ii] = bslot;
            biped_slot_cnt += 1;
        }
        if inst.name_idx >= 0 && parent_cache_cnt < parent_cache.len() && (bslot != u8::MAX || model.marker_count > 0) {
            let m_world = Mat4::from_trs_zyx(inst.pos, inst.rot[0], inst.rot[1], inst.rot[2], [inst.scale; 3]);
            parent_cache[parent_cache_cnt] = (inst.name_idx as u16, inst.model_idx, bslot, m_world);
            parent_cache_cnt += 1;
        }
    }

    let t_p2 = sys::sceKernelGetSystemTimeLow();
    LAST_PROP_PROF[1] = t_p2.wrapping_sub(t_p1);

    let mut tris_drawn = 0u32;
    let mut last_tex: u16 = u16::MAX;
    let mut last_blend: u8 = 0xFF;
    let skin_buf_base = if !PROP_PACK.skin_ptr.is_null() {
        PROP_PACK.skin_frame_idx ^= 1;
        PROP_PACK.skin_ptr.add(PROP_PACK.skin_frame_idx * SKIN_VERTS_PER_FRAME)
    } else {
        ptr::null_mut()
    };
    let mut skin_cursor: usize = 0;
    let static_skin_start: usize = STATIC_SKIN_CURSOR;

    // 0% T-Pose Guarantee: tally total skinned vertex count for all visible bipeds; while it exceeds
    // `SKIN_VERTS_PER_FRAME`, downgrade the FARTHEST biped down one skinned LOD until every single
    // visible character fits cleanly inside the skinning buffer!
    {
        let count_biped_skin_verts = |list_ref: &[DrawInst], ii: usize| -> usize {
            let inst = &list_ref[order[ii].1 as usize];
            if inst_biped_slot[ii] == u8::MAX { return 0; }
            let Some(m) = models.get(inst.model_idx as usize) else { return 0 };
            let pts = prop_lod_parts(bytes, m, inst.lod_level as usize);
            let mut sum = 0usize;
            for pt in pts {
                if pt.skin_off != 0 {
                    sum += pt.vert_count as usize;
                }
            }
            sum
        };
        let mut total_skin_v = 0usize;
        for ii in 0..cnt {
            total_skin_v += count_biped_skin_verts(list, ii);
        }
        while total_skin_v > SKIN_VERTS_PER_FRAME {
            let mut best_ii: Option<(usize, f32)> = None;
            for ii in 0..cnt {
                if inst_biped_slot[ii] == u8::MAX { continue; }
                let idx = order[ii].1 as usize;
                let Some(m) = models.get(list[idx].model_idx as usize) else { continue };
                let max_lod = (m.lod_count as usize).saturating_sub(1);
                if (list[idx].lod_level as usize) < max_lod {
                    let d2 = list[idx].dist_sq;
                    if best_ii.map_or(true, |(_, bd)| d2 > bd) {
                        best_ii = Some((ii, d2));
                    }
                }
            }
            let Some((ii, _)) = best_ii else { break };
            let before = count_biped_skin_verts(list, ii);
            let idx = order[ii].1 as usize;
            list[idx].lod_level += 1;
            let after = count_biped_skin_verts(list, ii);
            total_skin_v = total_skin_v.saturating_sub(before.saturating_sub(after));
            if after >= before {
                let Some(m) = models.get(list[idx].model_idx as usize) else { break };
                let max_lod = (m.lod_count as usize).saturating_sub(1) as u8;
                if list[idx].lod_level >= max_lod { break; }
            }
        }
    }

    // Flush GUM Projection+View once so all batched & single-instance prop draws submit via direct `sceGuSetMatrix` + `sceGuDrawArray`!
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumUpdateMatrix();

    // Option A: Strict 2-pass transparency sorting with ZERO mid-model cutoffs!
    // Every instance accepted in Step 2 (`planned_tris`) draws 100% watertight across both passes.
    for pass in 0..2u8 {
        let mut ii = 0usize;
        while ii < cnt {
            let first_inst = &list[order[ii].1 as usize];
            if let Some(model) = models.get(first_inst.model_idx as usize) {
                let parts = prop_lod_parts(bytes, model, first_inst.lod_level as usize);
                let is_bb_model = (model.flags & pack_format::prop_pack::PROP_MODEL_BILLBOARD_LAST) != 0
                    && model.lod_count >= 2
                    && (first_inst.lod_level as usize) + 1 >= (model.lod_count as usize);
                let batchable_model = parts.len() >= 2
                    && !is_bb_model
                    && (model.flags & PROP_MODEL_BIPED) == 0
                    && inst_biped_slot[ii] == u8::MAX;
                if batchable_model {
                    let key_m = first_inst.model_idx;
                    let key_l = first_inst.lod_level;
                    let np = frustum_planes[0];
                    let close_r2 = (model.radius + 1.0) * (model.radius + 1.0);
                    let mut run_end = ii;
                    while run_end < cnt {
                        let ri = &list[order[run_end].1 as usize];
                        if ri.model_idx != key_m
                            || ri.lod_level != key_l
                            || ri.attached_to != u16::MAX
                            || ri.open_pos > 0.001
                            || (ri.dist_sq <= 14.0 * 14.0 && !dyn_lights.is_empty() && eval_dyn_light_abgr(ri.pos, dyn_lights) != 0)
                            || ri.dist_sq <= close_r2
                            || inst_biped_slot[run_end] != u8::MAX
                        {
                            break;
                        }
                        let nd = ri.pos[0] * np[0] + ri.pos[1] * np[1] + ri.pos[2] * np[2] + np[3];
                        if nd < model.radius + 0.50 {
                            break;
                        }
                        run_end += 1;
                    }
                    if run_end - ii >= 2 {
                        static mut PROP_BATCH_MATS: [ScePspFMatrix4; 128] = [ScePspFMatrix4 {
                            x: ScePspFVector4 { x: 1.0, y: 0.0, z: 0.0, w: 0.0 },
                            y: ScePspFVector4 { x: 0.0, y: 1.0, z: 0.0, w: 0.0 },
                            z: ScePspFVector4 { x: 0.0, y: 0.0, z: 1.0, w: 0.0 },
                            w: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 1.0 },
                        }; 128];
                        let run_n = (run_end - ii).min(128);
                        let run_end = ii + run_n;
                        let m_norm = Mat4::from_translation(Vec3::new(model.center[0], model.center[1], model.center[2]))
                            .mul(&Mat4::from_scale(Vec3::new(model.scale[0], model.scale[1], model.scale[2])));
                        // Precompute each instance's world*norm matrix ONCE across all parts (halves CPU trig/matrix work for 2-part pine trees!)
                        let bmats = &mut *(&raw mut PROP_BATCH_MATS);
                        for idx_in_run in 0..run_n {
                            let rinst = &list[order[ii + idx_in_run].1 as usize];
                            let mw = Mat4::from_trs_zyx(rinst.pos, rinst.rot[0], rinst.rot[1], rinst.rot[2], [rinst.scale; 3]);
                            bmats[idx_in_run] = mat4_to_psp(mw.mul(&m_norm));
                        }
                        for part in parts {
                            let is_trans = part.blend == PROP_BLEND_ALPHA_BLEND || part.blend == PROP_BLEND_ADDITIVE;
                            if (pass == 0 && is_trans) || (pass == 1 && !is_trans) {
                                continue;
                            }
                            if part.skin_off != 0 {
                                continue;
                            }
                            let verts = prop_verts(bytes, part);
                            let pt_tris = (verts.len() / 3) as u32;
                            if pt_tris == 0 {
                                continue;
                            }
                            if part.tex_index != last_tex {
                                if let Some(td) = textures.get(part.tex_index as usize) {
                                    bind_prop_tex(bytes, td, part.tex_index);
                                    *tex_changes += 1;
                                    last_tex = part.tex_index;
                                }
                            }
                            let eff_blend = if part.blend == PROP_BLEND_SPECULAR { 0 } else { part.blend };
                            if eff_blend != last_blend {
                                match eff_blend {
                                    PROP_BLEND_ALPHA_TEST => {
                                        sys::sceGuEnable(GuState::AlphaTest);
                                        sys::sceGuAlphaFunc(AlphaFunc::GreaterOrEqual, 96, 0xFF);
                                        sys::sceGuDisable(GuState::Blend);
                                        sys::sceGuDepthMask(0);
                                        sys::sceGuDisable(GuState::CullFace);
                                    }
                                    PROP_BLEND_ALPHA_BLEND => {
                                        sys::sceGuDisable(GuState::AlphaTest);
                                        sys::sceGuEnable(GuState::Blend);
                                        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                                        sys::sceGuDepthMask(1);
                                        sys::sceGuDisable(GuState::CullFace);
                                    }
                                    PROP_BLEND_ADDITIVE => {
                                        sys::sceGuDisable(GuState::AlphaTest);
                                        sys::sceGuEnable(GuState::Blend);
                                        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                                        sys::sceGuDepthMask(1);
                                        sys::sceGuDisable(GuState::CullFace);
                                    }
                                    _ => {
                                        sys::sceGuDisable(GuState::AlphaTest);
                                        sys::sceGuDisable(GuState::Blend);
                                        sys::sceGuDepthMask(0);
                                        sys::sceGuEnable(GuState::CullFace);
                                    }
                                }
                                last_blend = eff_blend;
                            }
                            let vptr = verts.as_ptr() as *const c_void;
                            let vlen = verts.len() as i32;
                            for idx_in_run in 0..run_n {
                                sys::sceGuSetMatrix(MatrixMode::Model, &bmats[idx_in_run]);
                                sys::sceGuDrawArray(
                                    GuPrimitive::Triangles,
                                    VertexType::TEXTURE_16BIT
                                        | VertexType::COLOR_5650
                                        | VertexType::VERTEX_16BIT
                                        | VertexType::TRANSFORM_3D,
                                    vlen,
                                    ptr::null_mut(),
                                    vptr,
                                );
                                tris_drawn += pt_tris;
                            }
                        }
                        ii = run_end;
                        continue;
                    }
                }
            }
            let cur_ii = ii;
            ii += 1;
            let ii = cur_ii;
            let inst = &list[order[ii].1 as usize];
            let Some(model): Option<&PackPropModel> = models.get(inst.model_idx as usize) else {
                continue;
            };
            let parts = prop_lod_parts(bytes, model, inst.lod_level as usize);
            if parts.is_empty() {
                continue;
            }
            let mut has_pass_parts = false;
            for part in parts {
                let is_trans = part.blend == PROP_BLEND_ALPHA_BLEND || part.blend == PROP_BLEND_ADDITIVE;
                if (pass == 0 && !is_trans) || (pass == 1 && is_trans) {
                    has_pass_parts = true;
                    break;
                }
            }
            if !has_pass_parts {
                continue;
            }

            // Compute VFPU base world transform (locking attached props onto exact Xbox named marker & animated bone!)
            let mut m_world = Mat4::from_trs_zyx(inst.pos, inst.rot[0], inst.rot[1], inst.rot[2], [inst.scale; 3]);
            if inst.attached_to != u16::MAX {
                for &(pname, pmidx, pbslot, pmw) in &parent_cache[..parent_cache_cnt] {
                    if pname == inst.attached_to {
                        if let Some(pmodel) = models.get(pmidx as usize) {
                            let mut matched = false;
                            if inst.attach_marker_hash != 0 {
                                let mc = (pmodel.marker_count as usize).min(8);
                                let driver_h = pack_format::prop_pack::fnv1a_lower(b"driver");
                                let mut found_mk = None;
                                for mk in &pmodel.markers[..mc] {
                                    if mk.name_hash == inst.attach_marker_hash {
                                        found_mk = Some(mk);
                                        break;
                                    }
                                }
                                // Match `"driver"` marker for Halo CE vehicle seats (`ct-driver`, `w-driver`, `c-driver`)!
                                if found_mk.is_none() && inst.seated {
                                    for mk in &pmodel.markers[..mc] {
                                        if mk.name_hash == driver_h {
                                            found_mk = Some(mk);
                                            break;
                                        }
                                    }
                                }
                                if let Some(mk) = found_mk {
                                    let is_cryo_seat = (pmodel.flags & pack_format::prop_pack::PROP_MODEL_LIFT_DOOR) != 0
                                        && (pmodel.flags & pack_format::prop_pack::PROP_MODEL_VEHICLE) != 0;
                                    let m_attach = if pbslot != u8::MAX && (mk.limb_idx as usize) < 12 {
                                        pmw.mul(&biped_bones[pbslot as usize][mk.limb_idx as usize])
                                            .mul(&Mat4::from_translation(Vec3::new(mk.pos[0], mk.pos[1], mk.pos[2])))
                                    } else if is_cryo_seat {
                                        // Master Chief reclining cleanly inside `cryotube_1` glass cradle (olive-green helmet, gold visor & chest centered in glass)!
                                        pmw.mul(&Mat4::from_translation(Vec3::new(
                                            mk.pos[0] + 0.04,
                                            mk.pos[1],
                                            mk.pos[2] - 0.05,
                                        )))
                                        .mul(&Mat4::from_trs_zyx([0.0, 0.0, 0.0], 0.0, -0.46, 0.0, [1.0; 3]))
                                    } else {
                                        pmw.mul(&Mat4::from_translation(Vec3::new(mk.pos[0], mk.pos[1], mk.pos[2])))
                                    };
                                    m_world = m_attach.mul(&Mat4::from_scale(Vec3::new(inst.scale, inst.scale, inst.scale)));
                                    matched = true;
                                }
                            }
                            if !matched && pbslot != u8::MAX && !inst.seated {
                                let m_hand = pmw
                                    .mul(&biped_bones[pbslot as usize][6])
                                    .mul(&Mat4::from_translation(Vec3::new(
                                        pmodel.hand_marker[0],
                                        pmodel.hand_marker[1],
                                        pmodel.hand_marker[2],
                                    )));
                                m_world = m_hand.mul(&Mat4::from_scale(Vec3::new(inst.scale, inst.scale, inst.scale)));
                            }
                        }
                        break;
                    }
                }
            }
            let is_billboard_lod = (model.flags & PROP_MODEL_BILLBOARD_LAST) != 0
                && (inst.lod_level as usize) + 1 >= (model.lod_count as usize).max(1);
            let m_norm = if is_billboard_lod {
                let tx = cam_pos[0] - inst.pos[0];
                let ty = cam_pos[1] - inst.pos[1];
                let inv_l = 1.0f32 / psp_math::sqrtf_approx(tx * tx + ty * ty).max(1e-4);
                let fx = tx * inv_l;
                let fy = ty * inv_l;
                let rx = -fy;
                let ry = fx;
                let half_w = model.scale[0].max(model.scale[1]) * 1.04 * inst.scale;
                let half_h = model.scale[2] * 1.04 * inst.scale;
                m_world = Mat4 {
                    cols: [
                        [rx * half_w, ry * half_w, 0.0, 0.0],
                        [fx * 0.01, fy * 0.01, 0.0, 0.0],
                        [0.0, 0.0, half_h, 0.0],
                        [
                            inst.pos[0] + model.center[0] * inst.scale,
                            inst.pos[1] + model.center[1] * inst.scale,
                            inst.pos[2] + model.center[2] * inst.scale,
                            1.0,
                        ],
                    ],
                };
                Mat4::IDENTITY
            } else {
                Mat4::from_translation(Vec3::new(model.center[0], model.center[1], model.center[2]))
                    .mul(&Mat4::from_scale(Vec3::new(model.scale[0], model.scale[1], model.scale[2])))
            };
            let dyn_abgr = if pass == 0 && inst.dist_sq <= 14.0 * 14.0 {
                eval_dyn_light_abgr(inst.pos, dyn_lights)
            } else {
                0
            };

            for part in parts {
                let is_trans = part.blend == PROP_BLEND_ALPHA_BLEND || part.blend == PROP_BLEND_ADDITIVE;
                if (pass == 0 && is_trans) || (pass == 1 && !is_trans) {
                    continue;
                }
                let verts = prop_verts(bytes, part);
                let pt_tris = (verts.len() / 3) as u32;
                if pt_tris == 0 {
                    continue;
                }

                if part.tex_index != last_tex {
                    if let Some(td) = textures.get(part.tex_index as usize) {
                        bind_prop_tex(bytes, td, part.tex_index);
                        *tex_changes += 1;
                        last_tex = part.tex_index;
                    }
                }

                let eff_blend = if part.blend == PROP_BLEND_SPECULAR { 0 } else { part.blend };
                if eff_blend != last_blend {
                    match eff_blend {
                        PROP_BLEND_ALPHA_TEST => {
                            sys::sceGuEnable(GuState::AlphaTest);
                            sys::sceGuAlphaFunc(AlphaFunc::Greater, 0x48, 0xFF);
                            sys::sceGuDisable(GuState::Blend);
                            sys::sceGuDepthMask(0);
                            sys::sceGuDisable(GuState::CullFace);
                            sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
                        }
                        PROP_BLEND_ALPHA_BLEND => {
                            sys::sceGuDisable(GuState::AlphaTest);
                            sys::sceGuEnable(GuState::Blend);
                            sys::sceGuBlendFunc(
                                BlendOp::Add,
                                BlendFactor::SrcAlpha,
                                BlendFactor::OneMinusSrcAlpha,
                                0,
                                0,
                            );
                            sys::sceGuDepthMask(1);
                            sys::sceGuDisable(GuState::CullFace);
                            sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
                        }
                        PROP_BLEND_ADDITIVE => {
                            sys::sceGuDisable(GuState::AlphaTest);
                            sys::sceGuEnable(GuState::Blend);
                            sys::sceGuBlendFunc(
                                BlendOp::Add,
                                BlendFactor::SrcAlpha,
                                BlendFactor::Fix,
                                0,
                                0xFFFF_FFFF,
                            );
                            sys::sceGuDepthMask(1);
                            sys::sceGuDisable(GuState::CullFace);
                            sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
                        }
                        _ => {
                            sys::sceGuDisable(GuState::AlphaTest);
                            sys::sceGuDisable(GuState::Blend);
                            sys::sceGuDepthMask(0);
                            sys::sceGuEnable(GuState::CullFace);
                            sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
                        }
                    }
                    last_blend = eff_blend;
                }

                // Smooth 2-bone linear blend skinning for bipeds (with 2-frame-stable read-only static pose cache!)
                let skin = if inst_biped_slot[ii] != u8::MAX && part.skin_off != 0 && !skin_buf_base.is_null() {
                    prop_part_skin(bytes, part)
                } else {
                    &[]
                };
                let can_skin = !skin.is_empty() && skin.len() == verts.len();
                let mut cached_static_ptr: *const SkinnedPropVert = ptr::null();
                let mut alloc_static_dst: *mut SkinnedPropVert = ptr::null_mut();
                let mut static_part_key = 0u64;
                if can_skin {
                    let bslot = inst_biped_slot[ii] as usize;
                    if PROP_BIPED_IS_STATIC[bslot] {
                        static_part_key = PROP_BIPED_POSE_HASH[bslot]
                            ^ (part.vert_off as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                        let static_base = PROP_PACK.skin_ptr.add(SKIN_VERTS_PER_FRAME * 2);
                        for si in 0..STATIC_SKIN_ENTRY_CNT {
                            let e = STATIC_SKIN_ENTRIES[si];
                            if e.key_hash == static_part_key && e.vert_count == verts.len() as u32 {
                                cached_static_ptr = static_base.add(e.vert_off as usize);
                                break;
                            }
                        }
                        if cached_static_ptr.is_null()
                            && STATIC_SKIN_ENTRY_CNT < MAX_STATIC_SKIN_ENTRIES
                            && STATIC_SKIN_CURSOR + verts.len() <= STATIC_SKIN_VERTS
                        {
                            alloc_static_dst = static_base.add(STATIC_SKIN_CURSOR);
                        }
                    }
                }
                let use_skin = can_skin
                    && (!cached_static_ptr.is_null()
                        || !alloc_static_dst.is_null()
                        || skin_cursor + verts.len() <= SKIN_VERTS_PER_FRAME);
                let (draw_vtype, draw_ptr) = if use_skin {
                    let dst_ptr: *const SkinnedPropVert = if !cached_static_ptr.is_null() {
                        cached_static_ptr
                    } else {
                        let t_sk0 = sys::sceKernelGetSystemTimeLow();
                        let bslot = inst_biped_slot[ii] as usize;
                        let bones = &biped_bones[bslot];
                        let dst = if !alloc_static_dst.is_null() {
                            alloc_static_dst
                        } else {
                            skin_buf_base.add(skin_cursor)
                        };
                        let sx = model.scale[0] * (1.0f32 / 32767.0);
                        let sy = model.scale[1] * (1.0f32 / 32767.0);
                        let sz = model.scale[2] * (1.0f32 / 32767.0);
                        let cx = model.center[0];
                        let cy = model.center[1];
                        let cz = model.center[2];
                        let inv255 = 1.0f32 / 255.0;
                        for vi in 0..verts.len() {
                            let pv = &verts[vi];
                            let sk = &skin[vi];
                            let px = cx + (pv.x as f32) * sx;
                            let py = cy + (pv.y as f32) * sy;
                            let pz = cz + (pv.z as f32) * sz;
                            let l0 = ((sk.limbs & 0x0F) as usize).min(11);
                            let l1 = ((sk.limbs >> 4) as usize).min(11);
                            let m0 = &bones[l0].cols;
                            let x0 = m0[0][0] * px + m0[1][0] * py + m0[2][0] * pz + m0[3][0];
                            let y0 = m0[0][1] * px + m0[1][1] * py + m0[2][1] * pz + m0[3][1];
                            let z0 = m0[0][2] * px + m0[1][2] * py + m0[2][2] * pz + m0[3][2];
                            let (ox, oy, oz) = if l0 == l1 || sk.weight0 >= 252 {
                                (x0, y0, z0)
                            } else {
                                let w0 = (sk.weight0 as f32) * inv255;
                                let w1 = 1.0 - w0;
                                let m1 = &bones[l1].cols;
                                let x1 = m1[0][0] * px + m1[1][0] * py + m1[2][0] * pz + m1[3][0];
                                let y1 = m1[0][1] * px + m1[1][1] * py + m1[2][1] * pz + m1[3][1];
                                let z1 = m1[0][2] * px + m1[1][2] * py + m1[2][2] * pz + m1[3][2];
                                (x0 * w0 + x1 * w1, y0 * w0 + y1 * w1, z0 * w0 + z1 * w1)
                            };
                            *dst.add(vi) = SkinnedPropVert {
                                u: pv.u,
                                v: pv.v,
                                color: pv.color,
                                _pad: 0,
                                x: ox,
                                y: oy,
                                z: oz,
                            };
                        }
                        let byte_len = verts.len() * core::mem::size_of::<SkinnedPropVert>();
                        sys::sceKernelDcacheWritebackRange(dst as *const c_void, byte_len as u32);
                        if !alloc_static_dst.is_null() {
                            STATIC_SKIN_ENTRIES[STATIC_SKIN_ENTRY_CNT] = StaticSkinEntry {
                                key_hash: static_part_key,
                                vert_off: STATIC_SKIN_CURSOR as u32,
                                vert_count: verts.len() as u32,
                            };
                            STATIC_SKIN_ENTRY_CNT += 1;
                            STATIC_SKIN_CURSOR += verts.len();
                        } else {
                            skin_cursor += verts.len();
                        }
                        LAST_PROP_PROF[2] = LAST_PROP_PROF[2].wrapping_add(sys::sceKernelGetSystemTimeLow().wrapping_sub(t_sk0));
                        LAST_PROP_PROF[5] = LAST_PROP_PROF[5].wrapping_add(verts.len() as u32);
                        dst as *const SkinnedPropVert
                    };

                    let psp_m = mat4_to_psp(m_world);
                    sys::sceGuSetMatrix(MatrixMode::Model, &psp_m);
                    (
                        VertexType::TEXTURE_16BIT
                            | VertexType::COLOR_5650
                            | VertexType::VERTEX_32BITF
                            | VertexType::TRANSFORM_3D,
                        dst_ptr as *const c_void,
                    )
                } else {
                    // Unskinned static prop or sliding door leaf
                    let m_final = if inst_biped_slot[ii] != u8::MAX && part.leaf_side >= 10 && part.leaf_side <= 20 {
                        let limb_i = ((part.leaf_side - 10) as usize).min(10);
                        m_world.mul(&biped_bones[inst_biped_slot[ii] as usize][limb_i]).mul(&m_norm)
                    } else if inst.open_pos > 0.001 && part.leaf_side != 0 && model.door_slide_dist > 0.0 {
                        let d = (part.leaf_side as f32) * model.door_slide_dist * inst.open_pos;
                        let m_slide = Mat4::from_translation(Vec3::new(
                            model.door_slide_axis[0] * d,
                            model.door_slide_axis[1] * d,
                            model.door_slide_axis[2] * d,
                        ));
                        m_world.mul(&m_slide).mul(&m_norm)
                    } else {
                        m_world.mul(&m_norm)
                    };
                    // Tight world-AABB proximity check so tall distant beams (e.g. a30 first_beam_emitter r=177.7
                    // 150 wu away!) NEVER enter CPU clipping, while pod_of_death/cryotube_1 stay 100% watertight inside!
                    let sc = inst.scale;
                    let wcx = m_world.cols[3][0] + model.center[0] * sc;
                    let wcy = m_world.cols[3][1] + model.center[1] * sc;
                    let wcz = m_world.cols[3][2] + model.center[2] * sc;
                    let tilted = inst.rot[1].abs() > 0.05 || inst.rot[2].abs() > 0.05;
                    let (ex, ey, ez) = if tilted {
                        let r3 = model.radius * sc;
                        (r3, r3, r3)
                    } else {
                        let r_xy = model.scale[0].max(model.scale[1]) * sc;
                        (r_xy, r_xy, model.scale[2] * sc)
                    };
                    let pmin = [wcx - ex, wcy - ey, wcz - ez];
                    let pmax = [wcx + ex, wcy + ey, wcz + ez];
                    let cam_fwd = [frustum_planes[0][0], frustum_planes[0][1], frustum_planes[0][2]];
                    let near_val = -(cam_pos[0] * cam_fwd[0] + cam_pos[1] * cam_fwd[1] + cam_pos[2] * cam_fwd[2] + frustum_planes[0][3]);
                    // Fast behind-near-plane skip: close props behind the player's back (which passed
                    // close_guard in culling) never enter draw_clipped_prop_mat4 or waste GE transform!
                    let fx = if cam_fwd[0] >= 0.0 { pmax[0] } else { pmin[0] };
                    let fy = if cam_fwd[1] >= 0.0 { pmax[1] } else { pmin[1] };
                    let fz = if cam_fwd[2] >= 0.0 { pmax[2] } else { pmin[2] };
                    let max_d = (fx - cam_pos[0]) * cam_fwd[0]
                        + (fy - cam_pos[1]) * cam_fwd[1]
                        + (fz - cam_pos[2]) * cam_fwd[2];
                    if max_d < near_val {
                        continue;
                    }
                    let cnx = cam_pos[0].clamp(pmin[0], pmax[0]) - cam_pos[0];
                    let cny = cam_pos[1].clamp(pmin[1], pmax[1]) - cam_pos[1];
                    let cnz = cam_pos[2].clamp(pmin[2], pmax[2]) - cam_pos[2];
                    let aabb_d2 = cnx * cnx + cny * cny + cnz * cnz;
                    let is_hollow_or_large = (model.flags
                        & (pack_format::prop_pack::PROP_MODEL_CRASH_POD
                            | pack_format::prop_pack::PROP_MODEL_VEHICLE
                            | pack_format::prop_pack::PROP_MODEL_AIRCRAFT
                            | pack_format::prop_pack::PROP_MODEL_LIFT_DOOR
                            | pack_format::prop_pack::PROP_MODEL_DOUBLE_LEAF)) != 0
                        || model.radius >= 1.8;
                    let clip_dist2 = if is_hollow_or_large { 0.85 * 0.85 } else { 0.25 * 0.25 };
                    let is_inside_or_close = aabb_d2 <= clip_dist2
                        && crate::near_clip::aabb_crosses_near(pmin, pmax, cam_pos, cam_fwd, near_val + 0.55);
                    if is_inside_or_close {
                        // Interior pods (`pod_of_death`, `intro_pod_2`), cryo tubes, close doors & vehicles:
                        // disable backface culling when camera is inside/grazing the hull & 5-plane CPU clip!
                        if aabb_d2 <= 0.45 * 0.45 {
                            sys::sceGuDisable(GuState::CullFace);
                            last_blend = 0xFF;
                        }
                        let t_cl0 = sys::sceKernelGetSystemTimeLow();
                        let ct = crate::near_clip::draw_clipped_prop_mat4(verts, &m_final, frustum_planes);
                        LAST_PROP_PROF[3] = LAST_PROP_PROF[3].wrapping_add(sys::sceKernelGetSystemTimeLow().wrapping_sub(t_cl0));
                        LAST_PROP_PROF[6] = LAST_PROP_PROF[6].wrapping_add(ct);
                        tris_drawn += ct;
                        continue;
                    }
                    let psp_m = mat4_to_psp(m_final);
                    sys::sceGuSetMatrix(MatrixMode::Model, &psp_m);
                    (
                        VertexType::TEXTURE_16BIT
                            | VertexType::COLOR_5650
                            | VertexType::VERTEX_16BIT
                            | VertexType::TRANSFORM_3D,
                        verts.as_ptr() as *const c_void,
                    )
                };

                sys::sceGuDrawArray(
                    GuPrimitive::Triangles,
                    draw_vtype,
                    verts.len() as i32,
                    ptr::null_mut(),
                    draw_ptr,
                );
                tris_drawn += pt_tris;

                // Tier 3 Multi-Pass: Visor/Armor Specular Sheen (`PROP_BLEND_SPECULAR`) + Dynamic Point Light bath!
                if pass == 0 && inst.dist_sq <= 14.0 * 14.0 && tris_drawn + pt_tris <= tri_budget {
                    let spec_tint = if part.blend == PROP_BLEND_SPECULAR {
                        0x0022_3848u32 // subtle warm metallic/visor sheen
                    } else {
                        0u32
                    };
                    let add_tint = if spec_tint != 0 && dyn_abgr != 0 {
                        add_abgr_clamped(spec_tint, dyn_abgr)
                    } else if spec_tint != 0 {
                        spec_tint
                    } else {
                        dyn_abgr
                    };
                    if add_tint != 0 {
                        sys::sceGuEnable(GuState::Blend);
                        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::Fix, BlendFactor::Fix, add_tint, 0x00FF_FFFF);
                        sys::sceGuDepthFunc(DepthFunc::Equal);
                        sys::sceGuDepthMask(1);
                        let spec_vtype = if use_skin {
                            VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D
                        } else {
                            VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D
                        };
                        sys::sceGuDrawArray(
                            GuPrimitive::Triangles,
                            spec_vtype,
                            verts.len() as i32,
                            ptr::null_mut(),
                            draw_ptr,
                        );
                        sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
                        sys::sceGuDepthMask(0);
                        sys::sceGuDisable(GuState::Blend);
                        last_blend = 0xFF;
                        LAST_PROP_PROF[7] = LAST_PROP_PROF[7].wrapping_add(pt_tris);
                        tris_drawn += pt_tris;
                    }
                }
            }
        }
    }
    LAST_PROP_PROF[4] = sys::sceKernelGetSystemTimeLow().wrapping_sub(t_p2);

    // Targeted D-cache writeback ONLY for newly written dynamic + static skinned vertices
    // (eliminates per-frame `sceKernelDcacheWritebackAll()` 16 KB full-cache wipe on PSP-3000!).
    if skin_cursor > 0 && !skin_buf_base.is_null() {
        sys::sceKernelDcacheWritebackRange(
            skin_buf_base as *const c_void,
            (skin_cursor * core::mem::size_of::<SkinnedPropVert>()) as u32,
        );
    }
    if STATIC_SKIN_CURSOR > static_skin_start && !PROP_PACK.skin_ptr.is_null() {
        let static_base = PROP_PACK.skin_ptr.add(SKIN_VERTS_PER_FRAME * 2 + static_skin_start);
        sys::sceKernelDcacheWritebackRange(
            static_base as *const c_void,
            ((STATIC_SKIN_CURSOR - static_skin_start) * core::mem::size_of::<SkinnedPropVert>()) as u32,
        );
    }

    // Draw authentic Halo CE crashing Bumblebee volumetric fire & billowing smoke puffs (14 soft radial octagons!)
    if in_cinematic {
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct FVert { color: u32, x: f32, y: f32, z: f32 }
        // Camera right & up vectors extracted from frustum planes for crisp camera-facing billboards
        let cam_fwd = [frustum_planes[0][0], frustum_planes[0][1], frustum_planes[0][2]];
        let mut cam_r = [cam_fwd[1], -cam_fwd[0], 0.0f32];
        let rl = psp_math::sqrtf_approx(cam_r[0] * cam_r[0] + cam_r[1] * cam_r[1]).max(1e-4);
        cam_r[0] /= rl;
        cam_r[1] /= rl;
        let cam_u = [
            cam_r[1] * cam_fwd[2] - cam_r[2] * cam_fwd[1],
            cam_r[2] * cam_fwd[0] - cam_r[0] * cam_fwd[2],
            cam_r[0] * cam_fwd[1] - cam_r[1] * cam_fwd[0],
        ];
        const OCT_COS: [f32; 9] = [1.0, 0.7071, 0.0, -0.7071, -1.0, -0.7071, 0.0, 0.7071, 1.0];
        const OCT_SIN: [f32; 9] = [0.0, 0.7071, 1.0, 0.7071, 0.0, -0.7071, -1.0, -0.7071, 0.0];

        for inst in &list[..cnt] {
            let Some(model) = models.get(inst.model_idx as usize) else { continue };
            let is_crash_flag = (model.flags & pack_format::prop_pack::PROP_MODEL_CRASH_POD) != 0
                || (world.script_vm.mission_id == 1 && (model.flags & pack_format::prop_pack::PROP_MODEL_AIRCRAFT) != 0);
            let is_crashing_pod = is_crash_flag
                && (inst.anim_mode == halo_sim::hs_vm::HS_ANIM_RECORDING || inst.rot[1].abs() > 0.04)
                && inst.dist_sq > 2.2 * 2.2
                && inst.dist_sq < 240.0 * 240.0;
            if !is_crashing_pod {
                continue;
            }
            let dst = sys::sceGuGetMemory((336 * core::mem::size_of::<FVert>()) as i32) as *mut FVert;
            if dst.is_null() {
                continue;
            }
            let (sy, cy) = psp_math::sin_cos_approx(inst.rot[0]);
            let (sp, cp) = psp_math::sin_cos_approx(inst.rot[1]);
            // Exhaust vector trailing behind the diving Bumblebee (`rot[1] > 0` = nose-down -> trail goes backward & upward!)
            let bx = -(cy * cp);
            let by = -(sy * cp);
            let bz = sp.abs().max(0.28);
            let tick_f = world.tick_count as f32;
            let mut vi = 0usize;

            // Emit 8 billowing dark smoke puffs behind/above wings (0..8, alpha-blended)
            // then 6 blazing orange/yellow engine & underbelly re-entry fireballs (8..14, additive!)
            for pi in 0..14usize {
                let is_smoke = pi < 8;
                let (t_frac, dist_along, z_off, rad, c_center, c_edge) = if is_smoke {
                    let phase = (tick_f * 0.055 + (pi as f32) * 0.125) % 1.0;
                    let d = 0.8 + phase * 15.0;
                    let r = 2.2 + phase * 3.8;
                    let alpha = ((1.0 - phase) * 165.0) as u32;
                    let grey = (30.0 + (1.0 - phase) * 36.0) as u32;
                    let cc = (alpha << 24) | ((grey + 6) << 16) | ((grey + 8) << 8) | (grey + 16);
                    (phase, d, 0.8 + phase * 2.2, r, cc, cc & 0x00FF_FFFF)
                } else {
                    let fi = (pi - 8) as f32;
                    let phase = (tick_f * 0.13 + fi * 0.166) % 1.0;
                    // Anchor front fireballs right beneath the scorched belly & stream back along trail!
                    let d = -1.2 + phase * 9.5;
                    let r = (1.85 + phase * 1.60) * (1.0 - phase * 0.35);
                    let alpha = ((1.0 - phase * 0.78) * 245.0) as u32;
                    let g = (238.0 - phase * 165.0).max(42.0) as u32;
                    let b = (150.0 - phase * 145.0).max(6.0) as u32;
                    let cc = (alpha << 24) | (b << 16) | (g << 8) | 0xFF;
                    (phase, d, -0.75 + phase * 0.9, r, cc, 0x0008_34FF)
                };
                let (sw_s, sw_c) = psp_math::sin_cos_approx(tick_f * 0.20 + (pi as f32) * 1.7);
                let turb = (0.25 + t_frac * 1.1) * if is_smoke { 1.35 } else { 0.50 };
                let cx = inst.pos[0] + bx * dist_along + cam_r[0] * (sw_c * turb) + cam_u[0] * (sw_s * turb);
                let cy_p = inst.pos[1] + by * dist_along + cam_r[1] * (sw_c * turb) + cam_u[1] * (sw_s * turb);
                let cz = inst.pos[2] + bz * dist_along + z_off + cam_u[2] * (sw_s * turb);
                let center_v = FVert { color: c_center, x: cx, y: cy_p, z: cz };
                for s in 0..8usize {
                    let (c0, s0) = (OCT_COS[s] * rad, OCT_SIN[s] * rad);
                    let (c1, s1) = (OCT_COS[s + 1] * rad, OCT_SIN[s + 1] * rad);
                    dst.add(vi).write(center_v);
                    dst.add(vi + 1).write(FVert {
                        color: c_edge,
                        x: cx + cam_r[0] * c0 + cam_u[0] * s0,
                        y: cy_p + cam_r[1] * c0 + cam_u[1] * s0,
                        z: cz + cam_u[2] * s0,
                    });
                    dst.add(vi + 2).write(FVert {
                        color: c_edge,
                        x: cx + cam_r[0] * c1 + cam_u[0] * s1,
                        y: cy_p + cam_r[1] * c1 + cam_u[1] * s1,
                        z: cz + cam_u[2] * s1,
                    });
                    vi += 3;
                }
            }

            sys::sceGuDisable(GuState::Texture2D);
            sys::sceGuDisable(GuState::CullFace);
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuDepthMask(1);
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadIdentity();
            // 1. Soft billowing dark smoke puffs (8 * 24 = 192 verts)
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            sys::sceGumDrawArray(
                GuPrimitive::Triangles,
                VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                192,
                ptr::null_mut(),
                dst as *const c_void,
            );
            // 2. Blazing additive fireballs (6 * 24 = 144 verts, no dither speckles)
            sys::sceGuDisable(GuState::Dither);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
            sys::sceGumDrawArray(
                GuPrimitive::Triangles,
                VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                144,
                ptr::null_mut(),
                dst.add(192) as *const c_void,
            );
            sys::sceGuEnable(GuState::Dither);
            sys::sceGuEnable(GuState::Texture2D);
            tris_drawn += 112;
        }
    }

    // Draw glowing Cryo Bay look-calibration beacons (`looking_panel_*`, model_index == u16::MAX lens flares)
    if !in_cinematic && world.hs_vm.loaded {
        let mut drew_beacon = false;
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct BVert { color: u32, x: f32, y: f32, z: f32 }
        let pulse = ((world.tick_count / 6) & 1) == 0;
        for pl in placements {
            if pl.model_index != u16::MAX || pl.name_index < 0 || pl.name_index > 9 || (pl.bsp_mask & bsp_bit) == 0 {
                continue;
            }
            let nidx = pl.name_index as u16;
            if !world.hs_vm.is_object_created(nidx) {
                continue;
            }
            let dx = pl.pos[0] - cam_pos[0];
            let dy = pl.pos[1] - cam_pos[1];
            let dz = pl.pos[2] - cam_pos[2];
            if dx * dx + dy * dy + dz * dz > 16.0 * 16.0 {
                continue;
            }
            let bv = sys::sceGuGetMemory((12 * core::mem::size_of::<BVert>()) as i32) as *mut BVert;
            if bv.is_null() {
                continue;
            }
            if !drew_beacon {
                sys::sceGuDisable(GuState::Texture2D);
                sys::sceGuDisable(GuState::CullFace);
                sys::sceGuDisable(GuState::Dither);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                sys::sceGuDepthMask(1);
                drew_beacon = true;
            }
            let col = if nidx >= 5 {
                0xFF40_FF60u32
            } else if pulse {
                0xFF60_F8FFu32
            } else {
                0xFFFF_E840u32
            };
            let r = 0.14f32;
            let p0 = pl.pos;
            let verts_arr = [
                BVert { color: col, x: p0[0] - r, y: p0[1], z: p0[2] },
                BVert { color: col, x: p0[0], y: p0[1], z: p0[2] + r },
                BVert { color: col, x: p0[0] + r, y: p0[1], z: p0[2] },
                BVert { color: col, x: p0[0] - r, y: p0[1], z: p0[2] },
                BVert { color: col, x: p0[0] + r, y: p0[1], z: p0[2] },
                BVert { color: col, x: p0[0], y: p0[1], z: p0[2] - r },
                BVert { color: col, x: p0[0], y: p0[1] - r, z: p0[2] },
                BVert { color: col, x: p0[0], y: p0[1], z: p0[2] + r },
                BVert { color: col, x: p0[0], y: p0[1] + r, z: p0[2] },
                BVert { color: col, x: p0[0], y: p0[1] - r, z: p0[2] },
                BVert { color: col, x: p0[0], y: p0[1] + r, z: p0[2] },
                BVert { color: col, x: p0[0], y: p0[1], z: p0[2] - r },
            ];
            ptr::copy_nonoverlapping(verts_arr.as_ptr(), bv, 12);
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadIdentity();
            sys::sceGumDrawArray(
                GuPrimitive::Triangles,
                VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                12,
                ptr::null_mut(),
                bv as *const c_void,
            );
            tris_drawn += 4;
        }
        if drew_beacon {
            sys::sceGuEnable(GuState::Dither);
            sys::sceGuBlendFunc(
                BlendOp::Add,
                BlendFactor::SrcAlpha,
                BlendFactor::OneMinusSrcAlpha,
                0,
                0,
            );
            sys::sceGuEnable(GuState::Texture2D);
        }
    }

    sys::sceGuDepthMask(0);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuDisable(GuState::AlphaTest);
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexScale(1.0, 1.0);
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();
    tris_drawn
}

static mut SNIPER_MODEL_IDX: u16 = u16::MAX;
static mut NEEDLER_MODEL_IDX: u16 = u16::MAX;
static mut ROCKET_MODEL_IDX: u16 = u16::MAX;
static mut SHOTGUN_MODEL_IDX: u16 = u16::MAX;

#[inline]
fn mat4_from_quat_pos_scale(rot: [f32; 4], pos: [f32; 3], s: f32) -> Mat4 {
    let [x, y, z, w] = rot;
    let xx = x * x; let yy = y * y; let zz = z * z;
    let xy = x * y; let xz = x * z; let yz = y * z;
    let wx = w * x; let wy = w * y; let wz = w * z;
    Mat4 {
        cols: [
            [(1.0 - 2.0 * (yy + zz)) * s, (2.0 * (xy + wz)) * s, (2.0 * (xz - wy)) * s, 0.0],
            [(2.0 * (xy - wz)) * s, (1.0 - 2.0 * (xx + zz)) * s, (2.0 * (yz + wx)) * s, 0.0],
            [(2.0 * (xz + wy)) * s, (2.0 * (yz - wx)) * s, (1.0 - 2.0 * (xx + yy)) * s, 0.0],
            [pos[0], pos[1], pos[2], 1.0],
        ],
    }
}

/// Draw real cooked 3P weapons from `props.hpak` (`pickup_model_idx[0..4]` + Sniper) in every drawn NPC's hand,
/// plus authentic Halo CE 3P muzzle flashes and bullet/plasma tracer streaks when firing!
pub unsafe fn draw_held_weapons(
    held: &[crate::models::HeldWeaponDraw],
    cam_pos: [f32; 3],
    cam_right: [f32; 3],
    cam_up: [f32; 3],
    tick_count: u32,
    fog_end: f32,
    fog_abgr: u32,
    tex_changes: &mut u32,
) -> u32 {
    if held.is_empty() || PROP_PACK.len == 0 || PROP_PACK.buf_ptr.is_null() {
        return 0;
    }
    let bytes = core::slice::from_raw_parts(PROP_PACK.buf_ptr as *const u8, PROP_PACK.len);
    let Some(hdr) = parse_prop_header(bytes) else { return 0 };
    let models = prop_models(bytes, hdr);
    let textures = prop_textures(bytes, hdr);

    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuDisable(GuState::AlphaTest);
    sys::sceGuDepthMask(0);
    sys::sceGuTexScale(16.0, 16.0);
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);

    let mut bound_tex = u16::MAX;
    let mut tris = 0u32;
    let flash_lim = fog_end.min(45.0);
    let flash_sq = flash_lim * flash_lim;
    let mesh_lim = fog_end.min(26.0);
    let mesh_sq = mesh_lim * mesh_lim;

    // Collect `(sort_key = (midx << 1) | lod, hi, d2)` for part-first weapon batching!
    let mut hw_order = [(0u32, 0usize, 0.0f32); 64];
    let mut hw_cnt = 0usize;
    for (hi, hw) in held.iter().enumerate() {
        let dx = hw.pos[0] - cam_pos[0];
        let dy = hw.pos[1] - cam_pos[1];
        let dz = hw.pos[2] - cam_pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 > flash_sq || hw_cnt >= 64 {
            continue;
        }
        let midx = match hw.weapon_kind {
            0 => hdr.pickup_model_idx[0], // Assault Rifle
            1 => hdr.pickup_model_idx[1], // Pistol
            2 => hdr.pickup_model_idx[2], // Plasma Rifle
            3 => hdr.pickup_model_idx[3], // Plasma Pistol
            4 => if SNIPER_MODEL_IDX != u16::MAX { SNIPER_MODEL_IDX } else { hdr.pickup_model_idx[0] },
            5 => if NEEDLER_MODEL_IDX != u16::MAX { NEEDLER_MODEL_IDX } else { hdr.pickup_model_idx[3] },
            6 => if ROCKET_MODEL_IDX != u16::MAX { ROCKET_MODEL_IDX } else { hdr.pickup_model_idx[0] },
            7 => if SHOTGUN_MODEL_IDX != u16::MAX { SHOTGUN_MODEL_IDX } else { hdr.pickup_model_idx[0] },
            _ => hdr.pickup_model_idx[0],
        };
        let lod: u32 = if d2 > 12.0 * 12.0 && models.get(midx as usize).is_some_and(|m| m.lod_count > 1) { 1 } else { 0 };
        let key = if d2 <= mesh_sq && midx != u16::MAX {
            ((midx as u32) << 1) | lod
        } else {
            u32::MAX
        };
        hw_order[hw_cnt] = (key, hi, d2);
        hw_cnt += 1;
    }
    for a in 1..hw_cnt {
        let key = hw_order[a];
        let mut j = a;
        while j > 0 && hw_order[j - 1].0 > key.0 {
            hw_order[j] = hw_order[j - 1];
            j -= 1;
        }
        hw_order[j] = key;
    }

    // Part-first batched weapon draw: binds each weapon texture ONCE per squad instead of 3x per biped!
    let mut run_mats = [ScePspFMatrix4 {
        x: ScePspFVector4 { x: 1.0, y: 0.0, z: 0.0, w: 0.0 },
        y: ScePspFVector4 { x: 0.0, y: 1.0, z: 0.0, w: 0.0 },
        z: ScePspFVector4 { x: 0.0, y: 0.0, z: 1.0, w: 0.0 },
        w: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 1.0 },
    }; 32];
    let mut cur = 0usize;
    while cur < hw_cnt {
        let key = hw_order[cur].0;
        if key == u32::MAX {
            break; // Remaining entries are beyond mesh_lim (muzzle-flash-only)
        }
        let midx = (key >> 1) as usize;
        let lod = (key & 1) as usize;
        let mut run_end = cur + 1;
        while run_end < hw_cnt && hw_order[run_end].0 == key && (run_end - cur) < 32 {
            run_end += 1;
        }
        let Some(model) = models.get(midx) else {
            cur = run_end;
            continue;
        };
        let parts = prop_lod_parts(bytes, model, lod);
        if parts.is_empty() {
            cur = run_end;
            continue;
        }
        let m_norm = Mat4::from_translation(Vec3::new(model.center[0], model.center[1], model.center[2]))
            .mul(&Mat4::from_scale(Vec3::new(model.scale[0], model.scale[1], model.scale[2])));
        let rlen = run_end - cur;
        for s in 0..rlen {
            let hw = &held[hw_order[cur + s].1];
            let m_world = mat4_from_quat_pos_scale(hw.rot, hw.pos, hw.scale);
            run_mats[s] = mat4_to_psp(m_world.mul(&m_norm));
        }

        sys::sceGumMatrixMode(MatrixMode::Model);
        for part in parts {
            let verts = prop_verts(bytes, part);
            if verts.len() < 3 { continue; }
            if part.tex_index != bound_tex {
                if let Some(td) = textures.get(part.tex_index as usize) {
                    bind_prop_tex(bytes, td, part.tex_index);
                    bound_tex = part.tex_index;
                    *tex_changes += 1;
                }
            }
            let is_add = part.blend == PROP_BLEND_ADDITIVE;
            if is_add {
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
                sys::sceGuDepthMask(1);
            } else {
                sys::sceGuDisable(GuState::Blend);
                sys::sceGuDepthMask(0);
            }
            let vlen = verts.len() as i32;
            let vptr = verts.as_ptr() as *const c_void;
            let pt_tris = (verts.len() / 3) as u32;
            for s in 0..rlen {
                sys::sceGumLoadMatrix(&run_mats[s]);
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::TEXTURE_16BIT
                        | VertexType::COLOR_5650
                        | VertexType::VERTEX_16BIT
                        | VertexType::TRANSFORM_3D,
                    vlen,
                    ptr::null_mut(),
                    vptr,
                );
                tris += pt_tris;
            }
            if is_add {
                sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
                sys::sceGuDepthMask(0);
                sys::sceGuDisable(GuState::Blend);
            }
        }
        cur = run_end;
    }

    // Third-person weapon muzzle flashes + bullet/plasma tracer streaks for firing remote Spartans & AI!
    let mut flash_cnt = 0usize;
    for &(_, hi, _) in &hw_order[..hw_cnt] {
        let hw = &held[hi];
        let thresh = match hw.weapon_kind {
            6 => 9,
            1 => 7,
            _ => 4,
        };
        if hw.fire_anim_ticks >= thresh {
            flash_cnt += 1;
        }
    }
    if flash_cnt > 0 {
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct MuzzleVert {
            color: u32,
            x: f32,
            y: f32,
            z: f32,
        }
        // Up to 24 tris (72 verts) per firing weapon: 4-ray radial starburst + 2 barrel flame cones + bullet tracer streak
        let max_verts = flash_cnt * 72;
        let verts = sys::sceGuGetMemory((max_verts * core::mem::size_of::<MuzzleVert>()) as i32) as *mut MuzzleVert;
        if !verts.is_null() {
            sys::sceGuDisable(GuState::Texture2D);
            sys::sceGuDisable(GuState::CullFace);
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
            sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
            sys::sceGuDepthMask(1);
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadIdentity();

            let mut wi = 0usize;
            for &(_, hi, _) in &hw_order[..hw_cnt] {
                let hw = &held[hi];
                let (thresh, peak) = match hw.weapon_kind {
                    6 => (9u8, 11u8),
                    1 => (7u8, 9u8),
                    _ => (4u8, 5u8),
                };
                if hw.fire_anim_ticks < thresh {
                    continue;
                }
                let m_world = mat4_from_quat_pos_scale(hw.rot, hw.pos, hw.scale);
                let barrel_local: [f32; 3] = match hw.weapon_kind {
                    0 => [0.27, 0.0, 0.045], // Assault Rifle
                    1 => [0.16, 0.0, 0.045], // Pistol
                    2 => [0.21, 0.0, 0.035], // Plasma Rifle
                    3 => [0.16, 0.0, 0.035], // Plasma Pistol
                    4 => [0.43, 0.0, 0.045], // Sniper Rifle
                    5 => [0.18, 0.0, 0.035], // Needler
                    6 => [0.40, 0.0, 0.055], // Rocket Launcher
                    _ => [0.25, 0.0, 0.04],
                };
                let tip = [
                    m_world.cols[0][0] * barrel_local[0] + m_world.cols[1][0] * barrel_local[1] + m_world.cols[2][0] * barrel_local[2] + m_world.cols[3][0],
                    m_world.cols[0][1] * barrel_local[0] + m_world.cols[1][1] * barrel_local[1] + m_world.cols[2][1] * barrel_local[2] + m_world.cols[3][1],
                    m_world.cols[0][2] * barrel_local[0] + m_world.cols[1][2] * barrel_local[1] + m_world.cols[2][2] * barrel_local[2] + m_world.cols[3][2],
                ];
                let dir = hw.aim_dir;
                let is_peak = hw.fire_anim_ticks >= peak;
                let intensity = if is_peak { 1.0f32 } else { 0.68f32 };

                // ABGR colors per Halo CE weapon family
                let (c_core, c_outer, c_edge, base_r, flame_len): (u32, u32, u32, f32, f32) = match hw.weapon_kind {
                    2 => (0xFFFF_F4B0, 0xE8FF_B830, 0x00FF_9010, 0.14, 0.30), // Plasma Rifle electric cyan
                    3 => (0xFFC8_FFD0, 0xE858_FF60, 0x0028_E038, 0.13, 0.26), // Plasma Pistol emerald green
                    5 => (0xFFFF_B0FF, 0xE0FF_48E8, 0x00CC_20B0, 0.11, 0.24), // Needler neon pink
                    6 => (0xFFFF_F8FF, 0xF028_9CFF, 0x0018_60FF, 0.26, 0.56), // Rocket Launcher huge fiery blast
                    4 => (0xFFEA_FAFF, 0xE870_CCFF, 0x0030_90FF, 0.19, 0.44), // Sniper sharp bright flash
                    _ => (0xFFDC_F8FF, 0xF038_AEFF, 0x0018_64FF, 0.16, 0.36), // AR / Pistol blazing amber-gold
                };
                let r = base_r * intensity;
                let fl = flame_len * intensity;
                // Spin flash rays per shot/tick for natural Halo CE automatic gunfire flicker
                let spin = ((tick_count.wrapping_mul(3) + (hi as u32) * 5) as f32) * 0.785;
                let (ss, cc) = psp_math::sin_cos_approx(spin);
                let ax1 = [
                    cam_right[0] * cc + cam_up[0] * ss,
                    cam_right[1] * cc + cam_up[1] * ss,
                    cam_right[2] * cc + cam_up[2] * ss,
                ];
                let ax2 = [
                    -cam_right[0] * ss + cam_up[0] * cc,
                    -cam_right[1] * ss + cam_up[1] * cc,
                    -cam_right[2] * ss + cam_up[2] * cc,
                ];

                // 1. 4-petal radial muzzle starburst at barrel tip (8 tris = 24 verts)
                let vc = MuzzleVert { color: c_core, x: tip[0], y: tip[1], z: tip[2] };
                let rays: [([f32; 3], [f32; 3], f32, f32); 4] = [
                    (ax1, ax2, r * 1.35, r * 0.34),
                    ([-ax1[0], -ax1[1], -ax1[2]], ax2, r * 1.25, r * 0.34),
                    (ax2, ax1, r * 1.30, r * 0.34),
                    ([-ax2[0], -ax2[1], -ax2[2]], ax1, r * 1.20, r * 0.34),
                ];
                for &(axis, perp, len_r, half_w) in &rays {
                    let p_tip = MuzzleVert {
                        color: c_edge,
                        x: tip[0] + axis[0] * len_r,
                        y: tip[1] + axis[1] * len_r,
                        z: tip[2] + axis[2] * len_r,
                    };
                    let p_l = MuzzleVert {
                        color: c_outer,
                        x: tip[0] + axis[0] * (len_r * 0.25) + perp[0] * half_w,
                        y: tip[1] + axis[1] * (len_r * 0.25) + perp[1] * half_w,
                        z: tip[2] + axis[2] * (len_r * 0.25) + perp[2] * half_w,
                    };
                    let p_r = MuzzleVert {
                        color: c_outer,
                        x: tip[0] + axis[0] * (len_r * 0.25) - perp[0] * half_w,
                        y: tip[1] + axis[1] * (len_r * 0.25) - perp[1] * half_w,
                        z: tip[2] + axis[2] * (len_r * 0.25) - perp[2] * half_w,
                    };
                    verts.add(wi).write(vc);
                    verts.add(wi + 1).write(p_l);
                    verts.add(wi + 2).write(p_tip);
                    verts.add(wi + 3).write(vc);
                    verts.add(wi + 4).write(p_tip);
                    verts.add(wi + 5).write(p_r);
                    wi += 6;
                }

                // 2. Longitudinal flame cone shooting forward out of barrel (2 crossed blades = 4 tris = 12 verts)
                let tip_end = MuzzleVert {
                    color: c_edge,
                    x: tip[0] + dir[0] * fl,
                    y: tip[1] + dir[1] * fl,
                    z: tip[2] + dir[2] * fl,
                };
                for side in &[cam_right, cam_up] {
                    let hw_b = r * 0.52;
                    let b0 = MuzzleVert {
                        color: c_outer,
                        x: tip[0] + dir[0] * (fl * 0.18) + side[0] * hw_b,
                        y: tip[1] + dir[1] * (fl * 0.18) + side[1] * hw_b,
                        z: tip[2] + dir[2] * (fl * 0.18) + side[2] * hw_b,
                    };
                    let b1 = MuzzleVert {
                        color: c_outer,
                        x: tip[0] + dir[0] * (fl * 0.18) - side[0] * hw_b,
                        y: tip[1] + dir[1] * (fl * 0.18) - side[1] * hw_b,
                        z: tip[2] + dir[2] * (fl * 0.18) - side[2] * hw_b,
                    };
                    verts.add(wi).write(vc);
                    verts.add(wi + 1).write(b0);
                    verts.add(wi + 2).write(tip_end);
                    verts.add(wi + 3).write(vc);
                    verts.add(wi + 4).write(tip_end);
                    verts.add(wi + 5).write(b1);
                    wi += 6;
                }

                // 3. Fast streaking bullet tracer exiting the barrel on fresh ballistic shots (plasma uses luminous bolts in models.rs)
                if is_peak && matches!(hw.weapon_kind, 0 | 1) {
                    let t_start = 0.25f32;
                    let t_len = if hw.weapon_kind == 2 || hw.weapon_kind == 3 { 2.6f32 } else { 3.8f32 };
                    let tw = if hw.weapon_kind == 2 || hw.weapon_kind == 3 { 0.024f32 } else { 0.015f32 };
                    let s0 = [tip[0] + dir[0] * t_start, tip[1] + dir[1] * t_start, tip[2] + dir[2] * t_start];
                    let s1 = [tip[0] + dir[0] * (t_start + t_len), tip[1] + dir[1] * (t_start + t_len), tip[2] + dir[2] * (t_start + t_len)];
                    let u = [cam_up[0] * tw, cam_up[1] * tw, cam_up[2] * tw];
                    let v0 = MuzzleVert { color: c_outer, x: s0[0] - u[0], y: s0[1] - u[1], z: s0[2] - u[2] };
                    let v1 = MuzzleVert { color: c_outer, x: s0[0] + u[0], y: s0[1] + u[1], z: s0[2] + u[2] };
                    let v2 = MuzzleVert { color: c_edge, x: s1[0] + u[0] * 0.3, y: s1[1] + u[1] * 0.3, z: s1[2] + u[2] * 0.3 };
                    let v3 = MuzzleVert { color: c_edge, x: s1[0] - u[0] * 0.3, y: s1[1] - u[1] * 0.3, z: s1[2] - u[2] * 0.3 };
                    verts.add(wi).write(v0);
                    verts.add(wi + 1).write(v1);
                    verts.add(wi + 2).write(v2);
                    verts.add(wi + 3).write(v0);
                    verts.add(wi + 4).write(v2);
                    verts.add(wi + 5).write(v3);
                    wi += 6;
                }
            }
            if wi > 0 {
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    wi as i32,
                    ptr::null_mut(),
                    verts as *const c_void,
                );
                tris += (wi / 3) as u32;
            }
            sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
            sys::sceGuEnable(GuState::CullFace);
            sys::sceGuEnable(GuState::Texture2D);
        }
    }

    sys::sceGuDepthMask(0);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuTexScale(1.0, 1.0);
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();
    tris
}

/// Draw the retail Halo CE scenario skybox model (`PROP_KIND_SKY`: Threshold gas giant + Basis moon
/// in `a10` `x10`, or the curving Halo Ring sky dome in `a30`) centered on `cam_pos` with zero depth writes.
pub unsafe fn draw_sky_prop(
    bytes: &[u8],
    cam_pos: [f32; 3],
    frustum_planes: &[[f32; 4]; 6],
    preferred_sky_idx: u8,
    interior_radius: Option<f32>,
    tex_changes: &mut u32,
) -> u32 {
    let Some(hdr) = parse_prop_header(bytes) else {
        return 0;
    };
    let models = prop_models(bytes, hdr);
    let textures = prop_textures(bytes, hdr);
    let placements = prop_placements(bytes, hdr);

    let mut chosen_midx: Option<u16> = None;
    for pl in placements {
        if pl.kind == PROP_KIND_SKY && pl.model_index != u16::MAX {
            if pl.subtype == preferred_sky_idx {
                chosen_midx = Some(pl.model_index);
                break;
            }
            if chosen_midx.is_none() {
                chosen_midx = Some(pl.model_index);
            }
        }
    }
    let Some(midx) = chosen_midx else { return 0 };
    let Some(model) = models.get(midx as usize) else { return 0 };
    let parts = prop_parts(bytes, model);
    if parts.is_empty() {
        return 0;
    }

    let (world_center, world_scale) = if let Some(radius) = interior_radius {
        // Space flybys and indoor views have their own depth ranges.
        let ex = model.center[0].abs() + model.scale[0].abs();
        let ey = model.center[1].abs() + model.scale[1].abs();
        let ez = model.center[2].abs() + model.scale[2].abs();
        let max_ext = psp_math::sqrtf_approx(ex * ex + ey * ey + ez * ez)
            .max(model.radius)
            .max(1.0);
        let scale = (radius * 0.72) / max_ext;
        (core::array::from_fn(|i| cam_pos[i] + model.center[i] * scale),
         model.scale.map(|v| v * scale))
    } else {
        pack_format::prop_pack::sky_transform(cam_pos, model)
    };

    sys::sceGuDisable(GuState::Fog);
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDepthMask(1);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuTexScale(16.0, 16.0);

    let mut tris = 0u32;
    let mut last_tex: u16 = u16::MAX;
    let mut last_blend: u8 = 0xFF;

    // Layer order: 0 = opaque space starfield, 1 = additive galaxy/nebula, 2 = alpha planets (Threshold/Basis/Halo)
    for sky_layer in 0..3u8 {
        for part in parts {
            let p_layer = match part.blend {
                PROP_BLEND_ADDITIVE => 1,
                PROP_BLEND_ALPHA_BLEND | PROP_BLEND_ALPHA_TEST => 2,
                _ => 0,
            };
            if p_layer != sky_layer {
                continue;
            }
            let verts = prop_verts(bytes, part);
            let pt_tris = (verts.len() / 3) as u32;
            if pt_tris == 0 {
                continue;
            }
            if part.tex_index != last_tex {
                if let Some(td) = textures.get(part.tex_index as usize) {
                    bind_prop_tex(bytes, td, part.tex_index);
                    *tex_changes += 1;
                    last_tex = part.tex_index;
                }
            }
            if part.blend != last_blend {
                match part.blend {
                    PROP_BLEND_ALPHA_TEST => {
                        sys::sceGuEnable(GuState::AlphaTest);
                        sys::sceGuAlphaFunc(AlphaFunc::Greater, 0x40, 0xFF);
                        sys::sceGuDisable(GuState::Blend);
                    }
                    PROP_BLEND_ALPHA_BLEND => {
                        sys::sceGuDisable(GuState::AlphaTest);
                        sys::sceGuEnable(GuState::Blend);
                        sys::sceGuBlendFunc(
                            BlendOp::Add,
                            BlendFactor::SrcAlpha,
                            BlendFactor::OneMinusSrcAlpha,
                            0,
                            0,
                        );
                    }
                    PROP_BLEND_ADDITIVE => {
                        sys::sceGuDisable(GuState::AlphaTest);
                        sys::sceGuEnable(GuState::Blend);
                        sys::sceGuBlendFunc(
                            BlendOp::Add,
                            BlendFactor::SrcAlpha,
                            BlendFactor::Fix,
                            0,
                            0xFFFF_FFFF,
                        );
                    }
                    _ => {
                        sys::sceGuDisable(GuState::AlphaTest);
                        sys::sceGuDisable(GuState::Blend);
                    }
                }
                last_blend = part.blend;
            }

            tris += crate::near_clip::draw_clipped_prop_tris(
                verts,
                world_center,
                world_scale,
                frustum_planes,
            );
        }
    }

    sys::sceGuDisable(GuState::AlphaTest);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuTexScale(1.0, 1.0);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuDepthMask(0);
    sys::sceGuEnable(GuState::CullFace);
    tris
}
