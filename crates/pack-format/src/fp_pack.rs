//! Compact binary first-person hands + weapon pack (`packs/ui/fp_weapons.hpak`, Phase 10C).
//!
//! Zero-allocation `#![no_std]` parser: stores Master Chief's armored FP hands (`characters\cyborg\fp\fp`)
//! merged cleanly into each weapon's unified Bungie `antr` skeleton (`weapons\assault rifle\fp\fp`,
//! `weapons\pistol\fp\fp`, `weapons\plasma rifle\fp\fp`, `weapons\plasma pistol\fp\fp`) with
//! pre-computed `Inv(GlobalBind)` transforms, `<= 8`-bone PSP GE hardware-skinned subparts,
//! real Bungie `antr` animation clips, and `numbers_plate[0..9]` textures for the live 3D MA5B display.

use crate::PackSkinnedVertex;
use core::mem::size_of;

pub const FP_PACK_MAGIC: [u8; 4] = *b"HFPP";
pub const FP_PACK_VERSION: u32 = 2;

/// Fixed-point position quantization for FP bone poses (`±2.0 wu` range, `0.000061 wu` precision).
pub const FP_POS_QUANT: f32 = 16384.0;
pub const FP_POS_DEQUANT: f32 = 1.0 / 16384.0;

pub const FP_FMT_RGB565: u16 = 0;
pub const FP_FMT_RGBA4444: u16 = 1;
/// Pre-swizzled PSP `PsmT8` (CLUT8) texture with full 32-bit `ABGR8888` palette:
/// layout at `data_off` is `[1024 B ABGR8888 CLUT][swizzled 8-bit pixels]`.
pub const FP_FMT_CLUT8_SWZ: u16 = 2;

/// `FpPart::_pad[1]` flag: vertex buffer stores 24-byte `PackFpLitVert` with `NORMAL_8BIT` for PSP GE lighting.
pub const FP_PART_FLAG_NORMALS: u8 = 1 << 0;

/// 24-byte PSP GE hardware-skinned + hardware-lit FP vertex:
/// `WEIGHT_8BIT | WEIGHTS8 | TEXTURE_16BIT | COLOR_5650 | NORMAL_8BIT | VERTEX_16BIT`.
/// Note: `_pad` aligns `x: i16` to 2 bytes after the 3-byte `NORMAL_8BIT` attribute (exact PSP GE rule).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackFpLitVert {
    pub weights: [u8; 8],
    pub u: i16,
    pub v: i16,
    pub color: u16,
    pub nx: i8,
    pub ny: i8,
    pub nz: i8,
    pub _pad: u8,
    pub x: i16,
    pub y: i16,
    pub z: i16,
}

pub const FP_BLEND_OPAQUE: u8 = 0;
pub const FP_BLEND_ALPHA: u8 = 1;
pub const FP_BLEND_ADDITIVE: u8 = 2;

pub const FP_SPECIAL_NONE: u8 = 0;
pub const FP_SPECIAL_AR_DIGIT_TENS: u8 = 1;
pub const FP_SPECIAL_AR_DIGIT_ONES: u8 = 2;
pub const FP_SPECIAL_EMISSIVE_CYAN: u8 = 3;

pub const FP_MAX_NODES: usize = 64;

/// Canonical FP animation clip slots (`FpAnimClip::kind`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FpClipKind {
    Idle = 0,
    Moving = 1,
    Firing = 2,
    ReloadFull = 3,
    ReloadEmpty = 4,
    Ready = 5,
    PutAway = 6,
    Melee = 7,
    ThrowGrenade = 8,
    Posing = 9,
    /// Shotgun shell-by-shell reload intro (`first-person enter`, 15f).
    ReloadEnter = 10,
    /// Shotgun shell-by-shell reload outro with round chambered (`first-person exit-full`, 24f).
    ReloadExitFull = 11,
    /// Shotgun shell-by-shell reload outro from empty with pump (`first-person exit-empty`, 42f).
    ReloadExitEmpty = 12,
    /// Plasma Rifle / Plasma Pistol overheated idle loop (`first-person overheated`, 50f/9f).
    Overheated = 13,
    /// Plasma Rifle / Plasma Pistol overheat vent exit recovery (`first-person o-h-exit`, 35f/24f).
    OverheatExit = 14,
    /// Plasma Pistol overcharge hold loop (`first-person overcharged`, 20f).
    Overcharged = 15,
    /// Plasma Pistol heavy EMP overcharge release (`first-person fire-2`, 24f).
    FireCharged = 16,
}

/// Semantic FP weapon bone roles (stored in `FpNode.role`, zero struct-size overhead).
pub const FP_NODE_ROLE_NONE: u8 = 0;
/// Needler crystal spikes (`1..=16` matching Bungie `frame needle01..needle16` & `eneedle13`).
pub const FP_NODE_ROLE_NEEDLE_MIN: u8 = 1;
pub const FP_NODE_ROLE_NEEDLE_MAX: u8 = 16;
/// Plasma Rifle heat-vent wings & rods (`frame wing_left/right`, `frame rod_left/right`).
pub const FP_NODE_ROLE_PR_WING_LEFT: u8 = 20;
pub const FP_NODE_ROLE_PR_WING_RIGHT: u8 = 21;
pub const FP_NODE_ROLE_PR_ROD_LEFT: u8 = 22;
pub const FP_NODE_ROLE_PR_ROD_RIGHT: u8 = 23;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FpNode {
    pub parent: i16,
    pub is_weapon: u8,
    /// Semantic bone role (`FP_NODE_ROLE_*`: Needler spikes `1..=16`, Plasma Rifle wings/rods `20..=23`).
    pub role: u8,
    /// Pre-computed inverse bind rotation `(x, y, z, w)` in standard quaternion convention.
    pub inv_bind_rot: [f32; 4],
    /// Pre-computed inverse bind translation `-(inv_bind_rot * bind_pos)`.
    pub inv_bind_pos: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FpPart {
    pub tex_index: u16,
    pub blend: u8,
    pub special: u8,
    pub bone_count: u8,
    pub _pad: [u8; 3],
    pub bone_map: [u8; 8],
    pub vert_off: u32,
    pub vert_count: u32,
}

/// Compact 14-byte quantized bone pose (`[i16; 4]` unit quat + `[i16; 3]` fixed-point `1/16384 wu` pos).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FpQuantPose {
    pub rot: [i16; 4],
    pub pos: [i16; 3],
}

/// Bungie-style sparse channel FP animation clip: stores 1 static `base_pose` (`node_count * 14 B`)
/// plus ONLY the animated rotation/position channels per frame (`~80%` PSP RAM reduction & faster CPU cache!).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FpAnimClip {
    pub kind: u8,
    pub looping: u8,
    pub fps: u8,
    pub _pad: u8,
    pub frame_count: u16,
    /// Original retail Halo CE 30 Hz frame count (e.g., 87 for AR reload, 35 for Pistol ready).
    pub orig_frames: u16,
    /// Bitmask (`bit n`) of nodes whose rotation varies across frames (`<= 48` nodes).
    pub rot_mask: u64,
    /// Bitmask (`bit n`) of nodes whose translation varies across frames (`<= 48` nodes).
    pub pos_mask: u64,
    /// Offset to `node_count` `FpQuantPose` base/static poses.
    pub base_pose_off: u32,
    /// Offset to sparse per-frame `i16` stream (`[rot_i16x4 for rot_mask bits]`, then `[pos_i16x3 for pos_mask bits]`).
    pub frame_data_off: u32,
    /// Number of `i16` elements per frame (`rot_mask.count_ones()*4 + pos_mask.count_ones()*3`).
    pub frame_stride_i16: u16,
    pub _pad2: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FpTexDesc {
    pub width: u16,
    pub height: u16,
    pub fmt: u16,
    pub _pad: u16,
    pub data_off: u32,
    pub data_len: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FpWeaponEntry {
    /// `0=AssaultRifle, 1=Pistol, 2=PlasmaRifle, 3=PlasmaPistol`
    pub weapon_id: u8,
    pub node_count: u8,
    pub part_count: u16,
    pub clip_count: u16,
    pub gun_node: u8,
    pub _pad: u8,
    pub center: [f32; 3],
    pub scale: [f32; 3],
    /// Exact muzzle tip offset in `gun_node` local Halo space (`+X` forward along barrel).
    pub muzzle_local_pos: [f32; 3],
    pub nodes_off: u32,
    pub parts_off: u32,
    pub clips_off: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FpPackHeader {
    pub magic: [u8; 4],
    pub version: u32,
    pub weapon_count: u32,
    pub weapons_off: u32,
    pub tex_count: u32,
    pub tex_off: u32,
    /// Texture indices in `textures` for MA5B `numbers_plate[0..9]` (`u16::MAX` if absent).
    pub ar_digit_tex: [u16; 10],
    /// Real Bungie FP muzzle flash textures `[AR, Pistol, PlasmaRifle, PlasmaPistol]`.
    pub muzzle_flash_tex: [u16; 4],
}

pub fn parse_fp_header(bytes: &[u8]) -> Option<&FpPackHeader> {
    if bytes.len() < size_of::<FpPackHeader>() || bytes[0..4] != FP_PACK_MAGIC {
        return None;
    }
    let ptr = bytes.as_ptr();
    if (ptr as usize) % core::mem::align_of::<FpPackHeader>() != 0 {
        return None;
    }
    let hdr = unsafe { &*(ptr as *const FpPackHeader) };
    if hdr.version != FP_PACK_VERSION {
        return None;
    }
    Some(hdr)
}

unsafe fn slice_at<T>(bytes: &[u8], off: u32, count: usize) -> &'_[T] {
    let start = off as usize;
    let Some(blen) = count.checked_mul(size_of::<T>()) else {
        return &[];
    };
    let Some(end) = start.checked_add(blen) else {
        return &[];
    };
    if end > bytes.len() {
        return &[];
    }
    let ptr = bytes.as_ptr().add(start);
    if (ptr as usize) % core::mem::align_of::<T>() != 0 {
        return &[];
    }
    core::slice::from_raw_parts(ptr as *const T, count)
}

pub fn fp_weapons<'a>(bytes: &'a [u8], hdr: &FpPackHeader) -> &'a [FpWeaponEntry] {
    unsafe { slice_at(bytes, hdr.weapons_off, hdr.weapon_count as usize) }
}

pub fn fp_weapon_by_id<'a>(bytes: &'a [u8], hdr: &FpPackHeader, weapon_id: u8) -> Option<&'a FpWeaponEntry> {
    fp_weapons(bytes, hdr).iter().find(|w| w.weapon_id == weapon_id)
}

pub fn fp_textures<'a>(bytes: &'a [u8], hdr: &FpPackHeader) -> &'a [FpTexDesc] {
    unsafe { slice_at(bytes, hdr.tex_off, hdr.tex_count as usize) }
}

pub fn fp_texture_pixels<'a>(bytes: &'a [u8], td: &FpTexDesc) -> Option<&'a [u8]> {
    let s = td.data_off as usize;
    let e = s.checked_add(td.data_len as usize)?;
    bytes.get(s..e)
}

pub fn fp_nodes<'a>(bytes: &'a [u8], w: &FpWeaponEntry) -> &'a [FpNode] {
    unsafe { slice_at(bytes, w.nodes_off, w.node_count as usize) }
}

pub fn fp_parts<'a>(bytes: &'a [u8], w: &FpWeaponEntry) -> &'a [FpPart] {
    unsafe { slice_at(bytes, w.parts_off, w.part_count as usize) }
}

pub fn fp_part_verts<'a>(bytes: &'a [u8], p: &FpPart) -> &'a [PackSkinnedVertex] {
    unsafe { slice_at(bytes, p.vert_off, p.vert_count as usize) }
}

pub fn fp_clips<'a>(bytes: &'a [u8], w: &FpWeaponEntry) -> &'a [FpAnimClip] {
    unsafe { slice_at(bytes, w.clips_off, w.clip_count as usize) }
}

pub fn fp_clip_base_poses<'a>(bytes: &'a [u8], clip: &FpAnimClip, node_count: usize) -> &'a [FpQuantPose] {
    unsafe { slice_at(bytes, clip.base_pose_off, node_count) }
}

pub fn fp_clip_frame_i16<'a>(bytes: &'a [u8], clip: &FpAnimClip, frame: usize) -> &'a [i16] {
    let stride = clip.frame_stride_i16 as usize;
    if stride == 0 || frame >= clip.frame_count as usize {
        return &[];
    }
    let byte_off = (clip.frame_data_off as usize).saturating_add(frame.saturating_mul(stride).saturating_mul(2));
    if byte_off > u32::MAX as usize {
        return &[];
    }
    unsafe { slice_at(bytes, byte_off as u32, stride) }
}
