//! Compact binary UI pack (`packs/ui/ui.hpak`) cooked from retail Xbox `ui.map` (Phase 10A).
//!
//! Zero-allocation `#![no_std]` parser: holds Bungie UI fonts (`ui\large_ui`, `ui\small_ui`),
//! authentic 2D UI bitmaps (`halo_logo`, `difficulty_options[0..4]`, `sp_levels[0..10]`,
//! `list_field`, `list_item_bkd`), and the live 3D Halo Ringworld (`scenery\halo\halo` +
//! `sky\sky_ui\sky_ui` + `cutscene_cam_pts`).

use core::mem::size_of;

pub const UI_PACK_MAGIC: [u8; 4] = *b"HUIP";
pub const UI_PACK_VERSION: u32 = 1;

pub const UI_FONT_FIRST_CHAR: u8 = 32;
pub const UI_FONT_CHAR_COUNT: usize = 95; // ASCII 32..=126

pub const UI_FMT_RGB565: u16 = 0;
pub const UI_FMT_RGBA4444: u16 = 1;

pub const UI_BLEND_OPAQUE: u8 = 0;
pub const UI_BLEND_ALPHA: u8 = 1;
pub const UI_BLEND_ADDITIVE: u8 = 2;

pub const UI_MESH_SKY: u8 = 0;
pub const UI_MESH_RING: u8 = 1;

/// Canonical sprite IDs inside `packs/ui/ui.hpak`.
#[repr(u16)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiSpriteId {
    HaloLogo = 0,
    DifficultyEasy = 1,
    DifficultyNormal = 2,
    DifficultyHeroic = 3,
    DifficultyLegendary = 4,
    MissionThumb0 = 5,
    MissionThumb1 = 6,
    MissionThumb2 = 7,
    MissionThumb3 = 8,
    MissionThumb4 = 9,
    MissionThumb5 = 10,
    MissionThumb6 = 11,
    MissionThumb7 = 12,
    MissionThumb8 = 13,
    MissionThumb9 = 14,
    ListField = 15,
    ListItemBkd = 16,
    MpThumbBloodGulch = 17,
    MpThumbBattleCreek = 18,
    MpThumbHangEmHigh = 19,
    MpThumbChillOut = 20,
    MpThumbWizard = 21,
    MpThumbDamnation = 22,
    MpThumbSidewinder = 23,
}

impl UiSpriteId {
    pub const fn difficulty(idx: u8) -> Self {
        match idx {
            0 => UiSpriteId::DifficultyEasy,
            2 => UiSpriteId::DifficultyHeroic,
            3 => UiSpriteId::DifficultyLegendary,
            _ => UiSpriteId::DifficultyNormal,
        }
    }

    pub const fn mission_thumb(mission_id: u8) -> Self {
        match mission_id {
            0 => UiSpriteId::MissionThumb0,
            1 => UiSpriteId::MissionThumb1,
            2 => UiSpriteId::MissionThumb2,
            3 => UiSpriteId::MissionThumb3,
            4 => UiSpriteId::MissionThumb4,
            5 => UiSpriteId::MissionThumb5,
            6 => UiSpriteId::MissionThumb6,
            7 => UiSpriteId::MissionThumb7,
            8 => UiSpriteId::MissionThumb8,
            10 => UiSpriteId::MpThumbBloodGulch,
            11 => UiSpriteId::MpThumbBattleCreek,
            12 => UiSpriteId::MpThumbHangEmHigh,
            13 => UiSpriteId::MpThumbChillOut,
            14 => UiSpriteId::MpThumbWizard,
            15 => UiSpriteId::MpThumbDamnation,
            16 => UiSpriteId::MpThumbSidewinder,
            _ => UiSpriteId::MissionThumb9,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct UiGlyph {
    pub u: u16,
    pub v: u16,
    pub w: u8,
    pub h: u8,
    pub ox: i8,
    pub oy: i8,
    pub advance: i8,
    pub _pad: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct UiFontDesc {
    pub atlas_width: u16,
    pub atlas_height: u16,
    pub ascent: i16,
    pub descent: i16,
    pub line_height: i16,
    pub _pad: i16,
    pub glyphs_off: u32,
    pub pixels_off: u32,
    pub pixels_len: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct UiSpriteDesc {
    pub id: u16,
    pub fmt: u16,
    pub width: u16,
    pub height: u16,
    pub orig_width: u16,
    pub orig_height: u16,
    pub data_off: u32,
    pub data_len: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct UiVertex {
    pub u: f32,
    pub v: f32,
    pub color: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct UiMeshPart {
    pub kind: u8,
    pub blend: u8,
    pub tex_index: u16,
    pub vert_off: u32,
    pub vert_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct UiCameraPoint {
    pub pos: [f32; 3],
    pub ypr: [f32; 3],
    pub fov: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct UiPackHeader {
    pub magic: [u8; 4],
    pub version: u32,
    /// `[0]` = `ui\large_ui`, `[1]` = `ui\small_ui`.
    pub fonts: [UiFontDesc; 2],
    pub sprites_count: u32,
    pub sprites_off: u32,
    pub scene_tex_count: u32,
    pub scene_tex_off: u32,
    pub meshes_count: u32,
    pub meshes_off: u32,
    pub cameras_count: u32,
    pub cameras_off: u32,
    pub ring_pos: [f32; 3],
    pub ring_ypr: [f32; 3],
}

pub fn parse_ui_header(bytes: &[u8]) -> Option<&UiPackHeader> {
    if bytes.len() < size_of::<UiPackHeader>() {
        return None;
    }
    if bytes[0..4] != UI_PACK_MAGIC {
        return None;
    }
    let ptr = bytes.as_ptr();
    if (ptr as usize) % core::mem::align_of::<UiPackHeader>() != 0 {
        return None;
    }
    let hdr = unsafe { &*(ptr as *const UiPackHeader) };
    if hdr.version != UI_PACK_VERSION {
        return None;
    }
    Some(hdr)
}

unsafe fn slice_from_pack<T>(bytes: &[u8], off: u32, count: usize) -> Option<&[T]> {
    let start = off as usize;
    let byte_len = count.checked_mul(size_of::<T>())?;
    let end = start.checked_add(byte_len)?;
    if end > bytes.len() {
        return None;
    }
    let ptr = bytes.as_ptr().add(start);
    if (ptr as usize) % core::mem::align_of::<T>() != 0 {
        return None;
    }
    Some(core::slice::from_raw_parts(ptr as *const T, count))
}

pub fn ui_font_glyphs<'a>(bytes: &'a [u8], desc: &UiFontDesc) -> Option<&'a [UiGlyph]> {
    if desc.atlas_width == 0 || desc.atlas_height == 0 {
        return None;
    }
    unsafe { slice_from_pack(bytes, desc.glyphs_off, UI_FONT_CHAR_COUNT) }
}

pub fn ui_font_pixels<'a>(bytes: &'a [u8], desc: &UiFontDesc) -> Option<&'a [u8]> {
    let start = desc.pixels_off as usize;
    let end = start.checked_add(desc.pixels_len as usize)?;
    bytes.get(start..end)
}

pub fn ui_sprites<'a>(bytes: &'a [u8], hdr: &UiPackHeader) -> &'a [UiSpriteDesc] {
    unsafe { slice_from_pack(bytes, hdr.sprites_off, hdr.sprites_count as usize).unwrap_or(&[]) }
}

pub fn ui_sprite_by_id<'a>(bytes: &'a [u8], hdr: &UiPackHeader, id: UiSpriteId) -> Option<(&'a UiSpriteDesc, &'a [u8])> {
    let target = id as u16;
    for sp in ui_sprites(bytes, hdr) {
        if sp.id == target {
            let start = sp.data_off as usize;
            let end = start.checked_add(sp.data_len as usize)?;
            return Some((sp, bytes.get(start..end)?));
        }
    }
    None
}

pub fn ui_scene_textures<'a>(bytes: &'a [u8], hdr: &UiPackHeader) -> &'a [UiSpriteDesc] {
    unsafe { slice_from_pack(bytes, hdr.scene_tex_off, hdr.scene_tex_count as usize).unwrap_or(&[]) }
}

pub fn ui_scene_texture_pixels<'a>(bytes: &'a [u8], sp: &UiSpriteDesc) -> Option<&'a [u8]> {
    let start = sp.data_off as usize;
    let end = start.checked_add(sp.data_len as usize)?;
    bytes.get(start..end)
}

pub fn ui_meshes<'a>(bytes: &'a [u8], hdr: &UiPackHeader) -> &'a [UiMeshPart] {
    unsafe { slice_from_pack(bytes, hdr.meshes_off, hdr.meshes_count as usize).unwrap_or(&[]) }
}

pub fn ui_mesh_verts<'a>(bytes: &'a [u8], part: &UiMeshPart) -> &'a [UiVertex] {
    unsafe { slice_from_pack(bytes, part.vert_off, part.vert_count as usize).unwrap_or(&[]) }
}

pub fn ui_cameras<'a>(bytes: &'a [u8], hdr: &UiPackHeader) -> &'a [UiCameraPoint] {
    unsafe { slice_from_pack(bytes, hdr.cameras_off, hdr.cameras_count as usize).unwrap_or(&[]) }
}
