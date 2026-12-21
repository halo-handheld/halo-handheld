//! Compact binary placed map-object & tag-gameplay pack (`packs/<map>/props.hpak`, Phase 10D).
//!
//! 100% data-driven `#![no_std]` zero-allocation format storing:
//! - Exact rev2 `PackGameplayGlobals` extracted from `matg`, `bipd`, `coll`, `weap`, `jpt!`.
//! - `PackStartingProfile` from `scnr.player_starting_profiles`.
//! - `PackObjectName` table (with FNV-1a hashes for Phase 10E HaloScript lookup).
//! - Deduplicated prop models (`scen`, `mach`, `weap`, `eqip`) with compact 12-byte quantized
//!   vertices (`PackPropVert`), split-leaf door animation metadata, and 16-bit textures.
//! - Spatial placements with active-BSP masks for fast PSP frustum culling.

use core::mem::size_of;

pub const PROP_PACK_MAGIC: [u8; 4] = *b"HPRP";
pub const PROP_PACK_VERSION: u32 = 6;

pub const PROP_KIND_SCENERY: u8 = 0;
pub const PROP_KIND_MACHINE: u8 = 1;
pub const PROP_KIND_WEAPON: u8 = 2;
pub const PROP_KIND_EQUIPMENT: u8 = 3;
pub const PROP_KIND_SKY: u8 = 4;

// Machine subtypes
pub const MACH_SUB_DECOR: u8 = 0;
pub const MACH_SUB_DOOR_AUTO: u8 = 1;
pub const MACH_SUB_DOOR_SCRIPTED: u8 = 2;
pub const MACH_SUB_CRYOTUBE: u8 = 3;
pub const MACH_SUB_LOOK_LIGHT: u8 = 4;
pub const MACH_SUB_SHIELD_PAD: u8 = 5;
pub const MACH_SUB_BRIDGE_OR_BEAM: u8 = 6;

// Weapon subtypes (matches WeaponKind 0..5: AR, Pistol, PlasmaRifle, PlasmaPistol, Sniper, Needler)
pub const WEAP_SUB_AR: u8 = 0;
pub const WEAP_SUB_PISTOL: u8 = 1;
pub const WEAP_SUB_PLASMA_RIFLE: u8 = 2;
pub const WEAP_SUB_PLASMA_PISTOL: u8 = 3;
pub const WEAP_SUB_SNIPER: u8 = 4;
pub const WEAP_SUB_NEEDLER: u8 = 5;
pub const WEAP_SUB_ROCKET: u8 = 6;
pub const WEAP_SUB_SHOTGUN: u8 = 7;

// Equipment subtypes
pub const EQIP_SUB_HEALTH_PACK: u8 = 0;
pub const EQIP_SUB_OVERSHIELD: u8 = 1;
pub const EQIP_SUB_FRAG_GRENADE: u8 = 2;
pub const EQIP_SUB_AR_AMMO: u8 = 3;
pub const EQIP_SUB_PISTOL_AMMO: u8 = 4;
pub const EQIP_SUB_SNIPER_AMMO: u8 = 5;
pub const EQIP_SUB_NEEDLER_AMMO: u8 = 6;
pub const EQIP_SUB_ROCKET_AMMO: u8 = 7;
pub const EQIP_SUB_PLASMA_GRENADE: u8 = 8;
pub const EQIP_SUB_SHOTGUN_AMMO: u8 = 9;
pub const EQIP_SUB_ACTIVE_CAMO: u8 = 10;

pub const PROP_BLEND_OPAQUE: u8 = 0;
pub const PROP_BLEND_ALPHA_TEST: u8 = 1;
pub const PROP_BLEND_ALPHA_BLEND: u8 = 2;
pub const PROP_BLEND_ADDITIVE: u8 = 3;
pub const PROP_BLEND_SPECULAR: u8 = 4;

pub const PROP_TEX_RGB565: u16 = 0;
pub const PROP_TEX_RGBA4444: u16 = 1;
/// Pre-swizzled PSP `PsmT8` (CLUT8) texture with full 32-bit `ABGR8888` palette:
/// layout at `data_off` is `[1024 B ABGR8888 CLUT][swizzled mip0..mip_{mip_count-1}]`.
pub const PROP_TEX_CLUT8_SWZ: u16 = 2;

pub const PROP_FLAG_NOT_PLACED_AUTO: u16 = 1 << 0;
pub const PROP_FLAG_SOLID_DOOR: u16 = 1 << 1;
pub const PROP_FLAG_STARTS_OPEN: u16 = 1 << 2;
pub const PROP_FLAG_LOCKED_CLOSED: u16 = 1 << 3;
pub const PROP_FLAG_GROUND_VEHICLE: u16 = 1 << 4;
/// On equipment and weapon placements only, transition_ticks holds the
/// scenario's netgame spawn period. Old packs have this flag clear.
pub const PROP_FLAG_NETGAME_PERIOD: u16 = 1 << 5;
/// Placed dead biped corpse from `scnr.bipeds` (`flags bit 0 = dead`, e.g. a30 Bumblebee crashsite Marines).
pub const PROP_FLAG_DEAD_CORPSE: u16 = 1 << 6;

pub const PROP_MODEL_DOUBLE_LEAF: u16 = 1 << 0;
pub const PROP_MODEL_LIFT_DOOR: u16 = 1 << 1;
pub const PROP_MODEL_BIPED: u16 = 1 << 2;
pub const PROP_MODEL_SKY: u16 = 1 << 3;
pub const PROP_MODEL_VEHICLE: u16 = 1 << 4;
pub const PROP_MODEL_AIRCRAFT: u16 = 1 << 5;
pub const PROP_MODEL_CRASH_POD: u16 = 1 << 6;
pub const PROP_MODEL_BILLBOARD_LAST: u16 = 1 << 7;
pub const MAX_PROP_LODS: usize = 4;

/// Exact retail rev2 weapon parameters extracted from `.weap` + `.jpt!`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PackWeaponGlobals {
    pub damage: f32,
    pub rps: f32,
    pub mag_max: u16,
    pub reserve_max: u16,
    pub reload_ticks: u16,
    pub _pad: u16,
}

impl Default for PackWeaponGlobals {
    fn default() -> Self {
        Self {
            damage: 10.0,
            rps: 15.0,
            mag_max: 60,
            reserve_max: 600,
            reload_ticks: 87,
            _pad: 0,
        }
    }
}

/// Exact retail rev2 gameplay constants cooked from `globals.matg`, `cyborg.bipd`/`.coll`,
/// `weap`, and `jpt!` (`halo-cook --dump-gameplay`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PackGameplayGlobals {
    pub run_forward: f32,
    pub run_backward: f32,
    pub run_sideways: f32,
    pub crouch_speed: f32,
    pub max_health: f32,
    pub max_shield: f32,
    pub shield_stun_ticks: u16,
    pub shield_recharge_ticks: u16,
    pub standing_eye_h: f32,
    pub crouch_eye_h: f32,
    pub collision_radius: f32,
    pub melee_damage: f32,
    pub frag_damage: f32,
    pub frag_radius: f32,
    /// `[Easy, Normal, Heroic, Legendary]` enemy damage multiplier.
    pub diff_enemy_damage: [f32; 4],
    /// `[Easy, Normal, Heroic, Legendary]` enemy health multiplier.
    pub diff_enemy_vitality: [f32; 4],
    /// `[Easy, Normal, Heroic, Legendary]` enemy shield multiplier.
    pub diff_enemy_shield: [f32; 4],
    /// `[0=AR, 1=Pistol, 2=PlasmaRifle, 3=PlasmaPistol]`
    pub weapons: [PackWeaponGlobals; 4],
}

impl Default for PackGameplayGlobals {
    fn default() -> Self {
        Self {
            run_forward: 2.25,
            run_backward: 2.0,
            run_sideways: 2.0,
            crouch_speed: 0.9,
            max_health: 75.0,
            max_shield: 75.0,
            shield_stun_ticks: 180,
            shield_recharge_ticks: 120,
            standing_eye_h: 0.62,
            crouch_eye_h: 0.35,
            collision_radius: 0.20,
            melee_damage: 45.0,
            frag_damage: 100.0,
            frag_radius: 2.5,
            diff_enemy_damage: [0.5, 1.0, 1.4, 1.8],
            diff_enemy_vitality: [0.6, 1.0, 1.2, 1.4],
            diff_enemy_shield: [0.6, 1.0, 1.2, 1.4],
            weapons: [
                PackWeaponGlobals { damage: 10.0, rps: 15.0, mag_max: 60, reserve_max: 600, reload_ticks: 87, _pad: 0 },
                PackWeaponGlobals { damage: 25.0, rps: 3.5, mag_max: 12, reserve_max: 120, reload_ticks: 65, _pad: 0 },
                PackWeaponGlobals { damage: 11.0, rps: 8.5, mag_max: 100, reserve_max: 0, reload_ticks: 58, _pad: 0 },
                PackWeaponGlobals { damage: 13.0, rps: 5.0, mag_max: 100, reserve_max: 0, reload_ticks: 34, _pad: 0 },
            ],
        }
    }
}

/// Retail `scnr.player_starting_profiles[0]` cooked directly from the map.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PackStartingProfile {
    /// `0=AR, 1=Pistol, 2=PlasmaRifle, 3=PlasmaPistol, 0xFF=Unarmed`
    pub primary_weapon: u8,
    pub secondary_weapon: u8,
    pub frag_grenades: u8,
    pub plasma_grenades: u8,
    pub primary_mag: u16,
    pub primary_reserve: u16,
    pub secondary_mag: u16,
    pub secondary_reserve: u16,
    pub health_mod: f32,
    pub shield_mod: f32,
}

impl Default for PackStartingProfile {
    fn default() -> Self {
        Self {
            primary_weapon: WEAP_SUB_AR,
            secondary_weapon: WEAP_SUB_PISTOL,
            frag_grenades: 4,
            plasma_grenades: 0,
            primary_mag: 60,
            primary_reserve: 240,
            secondary_mag: 12,
            secondary_reserve: 60,
            health_mod: 1.0,
            shield_mod: 1.0,
        }
    }
}

/// Compact 12-byte rigid prop vertex (`TEXTURE_16BIT | COLOR_5650 | VERTEX_16BIT`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackPropVert {
    pub u: i16,
    pub v: i16,
    pub color: u16,
    pub x: i16,
    pub y: i16,
    pub z: i16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackPropTex {
    pub width: u16,
    pub height: u16,
    pub fmt: u16,
    /// Number of pre-swizzled mip levels for `PROP_TEX_CLUT8_SWZ` (`1..=5`), or `0` for legacy 16-bit textures.
    pub mip_count: u16,
    pub data_off: u32,
    pub data_len: u32,
}

/// Compact 2-byte per-vertex 2-bone skinning weights for smooth Xbox-parity biped props.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackPropSkin {
    /// Packed 4-bit bone indices: `(limb0 & 0x0F) | ((limb1 & 0x0F) << 4)` (`0..10`).
    pub limbs: u8,
    /// Primary bone weight (`0..255` -> `0.0..1.0`; secondary weight = `1.0 - w0`).
    pub weight0: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackPropPart {
    pub tex_index: u16,
    pub blend: u8,
    /// `0 = static`, `-1/+1 = door leaf`, `10..20 = rigid limb`, `100 = smooth 2-bone skinned`.
    pub leaf_side: i8,
    pub vert_off: u32,
    pub vert_count: u32,
    /// Byte offset to `[PackPropSkin; vert_count]` for smooth 2-bone biped skinning (`0` if unskinned).
    pub skin_off: u32,
}

/// Named model marker cooked from Xbox `mode.markers` (`pipe_in_hand`, `mouth01`, `driver`, `gunner`, etc.).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackPropMarker {
    pub name_hash: u32,
    /// Articulated limb index (`0..10`) for bipeds, or `0xFF` for static/vehicle models.
    pub limb_idx: u8,
    pub _pad: [u8; 3],
    pub pos: [f32; 3],
}

/// One detail level of a prop model (`0` = most detailed, `lod_count - 1` = simplest).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackPropLod {
    pub part_off: u32,
    pub part_count: u16,
    pub tri_count: u16,
    /// On-screen size threshold in PSP pixels (272p): drop to `level + 1` when `< min_px`,
    /// return to `level` only when `> min_px * 1.1`. Simplest level has `min_px = 0.0`.
    pub min_px: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackPropModel {
    pub center: [f32; 3],
    pub scale: [f32; 3],
    pub radius: f32,
    pub door_slide_axis: [f32; 3],
    pub door_slide_dist: f32,
    pub part_off: u32,
    pub part_count: u16,
    pub flags: u16,
    /// Tier 3: Exact rest-pose skeletal joint pivots cooked from Xbox `mode.nodes`
    /// (`[0=pelvis, 1=torso, 2=head, 3=l_upperarm, 4=l_forearm, 5=r_upperarm, 6=r_forearm, 7=l_thigh, 8=l_calf, 9=r_thigh, 10=r_calf]`).
    pub limb_pivots: [[f32; 3]; 11],
    /// Tier 3: Exact rest-pose `r_hand` marker position for `objects_attach` (Keyes' pipe, Cortana chip, batons).
    pub hand_marker: [f32; 3],
    /// Natural Bungie idle pose delta quaternion `[x, y, z, w]` (`[-127..127]`) per limb from the biped's `.antr` tag
    /// (prevents bind T-pose whenever idle, talking, seated, or walking!).
    pub idle_quat: [[i8; 4]; 11],
    /// Natural Bungie idle pose joint displacement `[dx, dy, dz]` in mm per limb.
    pub idle_dpos: [[i16; 3]; 11],
    pub has_sit_pose: u8,
    pub marker_count: u8,
    /// Natural Bungie seated/driver pose delta quaternion per limb (`w-driver idle`, `chair`, `passenger idle`).
    pub sit_quat: [[i8; 4]; 11],
    /// Natural Bungie seated/driver pose joint displacement `[dx, dy, dz]` in mm per limb.
    pub sit_dpos: [[i16; 3]; 11],
    /// Alert walk followed by standing run at 30 Hz in 256-byte pages. Legacy records read as zero.
    pub motion_page: u16,
    /// Up to 8 hashed named Xbox `mode.markers` for exact `objects_attach` / `vehicle_load_magic` placement.
    pub markers: [PackPropMarker; 8],
    /// Exact rest-pose `frame jawbone` pivot in model space for 1:1 Halo CE lip-sync (limb 11).
    pub jaw_pivot: [f32; 3],
    /// Quantized full-open (`mouth_aperture = 1.0`) jaw delta quaternion `[x, y, z, w]` (`[-127..127]`) from `antr` `stand talk`.
    pub jaw_open_quat: [i8; 4],
    /// Full-open jaw delta translation `[dx, dy, dz]` in mm from `antr` `stand talk`.
    pub jaw_open_dpos: [i16; 3],
    pub has_jaw: u8,
    pub lod_count: u8,
    pub walk_frames: u8,
    pub run_frames: u8,
    pub _pad_lods: [u8; 2],
    pub lods: [PackPropLod; MAX_PROP_LODS],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackPropPlacement {
    pub kind: u8,
    pub subtype: u8,
    pub model_index: u16,
    pub name_index: i16,
    /// Bitmask of BSP indices (`bit b` = present in BSP `b`; `0xFFFF` = always visible).
    pub bsp_mask: u16,
    pub pos: [f32; 3],
    /// Halo Euler angles `(yaw, pitch, roll)` in radians.
    pub rot: [f32; 3],
    pub radius: f32,
    pub transition_ticks: u16,
    pub open_hold_ticks: u16,
    pub flags: u16,
    /// Scenario device_group index for power (`-1` if none).
    pub power_group: i8,
    /// Scenario device_group index for position (`-1` if none).
    pub pos_group: i8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PackObjectName {
    pub hash: u32,
    pub name: [u8; 32],
}

impl Default for PackObjectName {
    fn default() -> Self {
        Self { hash: 0, name: [0u8; 32] }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PropPackHeader {
    pub magic: [u8; 4],
    pub version: u32,
    pub model_count: u32,
    pub models_off: u32,
    pub tex_count: u32,
    pub tex_off: u32,
    pub placement_count: u32,
    pub placements_off: u32,
    pub name_count: u32,
    pub names_off: u32,
    /// Optional lookup indices for dynamic enemy weapon/equipment drop models (`u16::MAX` if absent):
    /// `[0=AR, 1=Pistol, 2=PlasmaRifle, 3=PlasmaPistol, 4=HealthPack, 5=Overshield, 6=FragGrenade, 7=ArAmmo, 8=PistolAmmo]`
    pub pickup_model_idx: [u16; 9],
    pub _pad_u16: u16,
    pub gameplay: PackGameplayGlobals,
    pub starting_profile: PackStartingProfile,
}

/// Lowercase ASCII FNV-1a hash used for O(1) named-object lookups (`scnr.object_names`).
pub fn fnv1a_lower(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for &b in bytes {
        if b == 0 {
            break;
        }
        let lb = if b >= b'A' && b <= b'Z' { b + 32 } else { b };
        h ^= lb as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

pub fn parse_prop_header(bytes: &[u8]) -> Option<&PropPackHeader> {
    if bytes.len() < size_of::<PropPackHeader>() || bytes[0..4] != PROP_PACK_MAGIC {
        return None;
    }
    let ptr = bytes.as_ptr();
    if (ptr as usize) % core::mem::align_of::<PropPackHeader>() != 0 {
        return None;
    }
    let hdr = unsafe { &*(ptr as *const PropPackHeader) };
    if hdr.version != PROP_PACK_VERSION {
        return None;
    }
    Some(hdr)
}

unsafe fn slice_at<T>(bytes: &[u8], off: u32, count: usize) -> &'_ [T] {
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

pub fn prop_models<'a>(bytes: &'a [u8], hdr: &PropPackHeader) -> &'a [PackPropModel] {
    unsafe { slice_at(bytes, hdr.models_off, hdr.model_count as usize) }
}

pub fn prop_gait<'a>(
    bytes: &'a [u8],
    m: &PackPropModel,
    running: bool,
) -> &'a [crate::script_pack::PackCutAnimFrame] {
    use crate::script_pack::PackCutAnimFrame;
    if m.motion_page == 0 || m.flags & PROP_MODEL_BIPED == 0 {
        return &[];
    }
    let (skip, count) = if running { (m.walk_frames, m.run_frames) } else { (0, m.walk_frames) };
    if !(2..=64).contains(&count) || skip > 64 { return &[]; }
    let offset = u32::from(m.motion_page) * 256 + u32::from(skip) * size_of::<PackCutAnimFrame>() as u32;
    unsafe { slice_at(bytes, offset, usize::from(count)) }
}

/// Camera-relative outdoor sky transform from render_sky.c. Scaling the
/// model alone would discard the small amount of parallax near the horizon.
pub fn sky_transform(eye: [f32; 3], m: &PackPropModel) -> ([f32; 3], [f32; 3]) {
    const SCALE: f32 = 1.0 / 1024.0;
    let center = core::array::from_fn(|i| eye[i] + (m.center[i] - eye[i]) * SCALE);
    (center, m.scale.map(|v| v * SCALE))
}

/// The outdoor sky has no depth writes. Its nearest layers can be much
/// closer than the gameplay near plane after the sky transform.
pub const OUTDOOR_SKY_NEAR: f32 = 0.01;
pub const SKY_CLIP_MARGIN: f32 = 0.002;

pub fn prop_parts<'a>(bytes: &'a [u8], m: &PackPropModel) -> &'a [PackPropPart] {
    unsafe { slice_at(bytes, m.part_off, m.part_count as usize) }
}

pub fn prop_lod_parts<'a>(bytes: &'a [u8], m: &PackPropModel, lod: usize) -> &'a [PackPropPart] {
    let lc = (m.lod_count as usize).clamp(1, MAX_PROP_LODS);
    let li = lod.min(lc - 1);
    let ld = &m.lods[li];
    if ld.part_count > 0 {
        unsafe { slice_at(bytes, ld.part_off, ld.part_count as usize) }
    } else {
        prop_parts(bytes, m)
    }
}

#[inline]
pub fn prop_lod_tris(m: &PackPropModel, lod: usize) -> u32 {
    let lc = (m.lod_count as usize).clamp(1, MAX_PROP_LODS);
    m.lods[lod.min(lc - 1)].tri_count as u32
}

pub fn prop_verts<'a>(bytes: &'a [u8], p: &PackPropPart) -> &'a [PackPropVert] {
    unsafe { slice_at(bytes, p.vert_off, p.vert_count as usize) }
}

pub fn prop_part_skin<'a>(bytes: &'a [u8], p: &PackPropPart) -> &'a [PackPropSkin] {
    if p.skin_off == 0 {
        return &[];
    }
    unsafe { slice_at(bytes, p.skin_off, p.vert_count as usize) }
}

pub fn prop_textures<'a>(bytes: &'a [u8], hdr: &PropPackHeader) -> &'a [PackPropTex] {
    unsafe { slice_at(bytes, hdr.tex_off, hdr.tex_count as usize) }
}

pub fn prop_texture_pixels<'a>(bytes: &'a [u8], td: &PackPropTex) -> Option<&'a [u8]> {
    let s = td.data_off as usize;
    let e = s.checked_add(td.data_len as usize)?;
    bytes.get(s..e)
}

pub fn prop_placements<'a>(bytes: &'a [u8], hdr: &PropPackHeader) -> &'a [PackPropPlacement] {
    unsafe { slice_at(bytes, hdr.placements_off, hdr.placement_count as usize) }
}

pub fn prop_names<'a>(bytes: &'a [u8], hdr: &PropPackHeader) -> &'a [PackObjectName] {
    unsafe { slice_at(bytes, hdr.names_off, hdr.name_count as usize) }
}
