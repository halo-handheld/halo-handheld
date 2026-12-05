//! Pack layout shared by `halo-cook` (writer) and `halo-psp` (reader).
#![no_std]

use bytemuck::{Pod, Zeroable};

pub const PACK_MAGIC: [u8; 4] = *b"HPAK";
pub const PACK_VERSION: u32 = 1;
/// `PackTexture::mip_count` marker for PSP hardware DXT1 (4 bpp, zero CLUT loads — NZ:P optimization).
pub const TEX_FMT_DXT1: u8 = 0xD1;

/// Flat, 16-byte-aligned level section pack header (40 bytes, matches PLAN.md).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct PackHeader {
    pub magic: [u8; 4],
    pub version: u32,
    pub cluster_count: u32,
    pub clusters_offset: u32,    // offset from the start of the pack
    pub texture_count: u32,
    pub textures_offset: u32,
    pub visibility_offset: u32,  // one bit row per cluster
    pub collision_offset: u32,
    pub far_tiles_offset: u32,   // 0 if the section has no distant terrain
    pub pathfinding_offset: u32, // walkable surfaces for AI routes
}

/// The 4 GE render surface presets (PLAN.md "Rendering" item 5, Step 1.13).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SurfacePreset {
    Opaque = 0,
    AlphaTest = 1,
    Additive = 2,
    AlphaBlend = 3,
}

impl SurfacePreset {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Opaque,
            1 => Self::AlphaTest,
            2 => Self::Additive,
            _ => Self::AlphaBlend,
        }
    }
}

/// Packed GE vertex: GU_TEXTURE_16BIT | GU_COLOR_5650 | GU_VERTEX_16BIT (12 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackVertex {
    pub u: i16,
    pub v: i16,
    pub color565: u16,
    pub x: i16,
    pub y: i16,
    pub z: i16,
}

/// One swizzled 8-bit palette (CLUT) texture record inside the pack (32 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackTexture {
    pub width: u16,
    pub height: u16,
    /// Offset to 256 x u32 ABGR8888 CLUT palette (1024 bytes, 16-byte aligned).
    pub palette_offset: u32,
    /// Offset to PSP-swizzled 8-bit pixel indices (`width * height` bytes, 16-byte aligned).
    pub pixels_offset: u32,
    pub pixel_bytes: u32,
    /// `SurfacePreset` default for this texture's shader.
    pub preset: u8,
    pub mip_count: u8,
    pub _pad: [u8; 14],
}

/// One material draw batch inside a cluster (16 bytes, sorted opaque/alpha-test -> additive/blend).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackBatch {
    /// Index into `PackTexture` table (`u16::MAX` = untextured vertex color only).
    pub texture_index: u16,
    /// `SurfacePreset` as u8.
    pub preset: u8,
    pub _pad: u8,
    /// Byte offset from start of pack to `PackVertex` array (16-byte aligned).
    pub vertices_offset: u32,
    /// Number of vertices (3 per triangle).
    pub vertex_count: u32,
    pub _reserved: u32,
}

/// One cluster record inside the pack's cluster table (80 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackCluster {
    pub center: [f32; 3],
    pub scale: [f32; 3],
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    /// Legacy/flat vertex buffer offset (0 if batches are used).
    pub vertices_offset: u32,
    pub vertex_count: u32,
    pub display_list_offset: u32,
    pub flat_color565: u16,
    pub _pad: u16,
    /// Byte offset from start of pack to `PackBatch` array (16-byte aligned).
    pub batches_offset: u32,
    pub batch_count: u32,
    pub _pad2: [u32; 2],
}

/// Per-mission / per-section view distance & fog config (Step 1.7, PLAN.md "View distance").
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct ViewConfig {
    pub fog_start: f32,
    pub far_plane: f32,
    pub far_switch_out: f32,
    pub far_switch_in: f32,
    pub sky_color_abgr: u32,
    pub distant_terrain: u32,
}

impl ViewConfig {
    pub const SILENT_CARTOGRAPHER_OUTDOOR: Self = Self {
        fog_start: 70.0,
        far_plane: 140.0,
        far_switch_out: 50.0,
        far_switch_in: 45.0,
        sky_color_abgr: 0xFFD8_B48C,
        distant_terrain: 1,
    };

    pub const INTERIOR_OVERRIDE: Self = Self {
        fog_start: 35.0,
        far_plane: 60.0,
        far_switch_out: 50.0,
        far_switch_in: 45.0,
        sky_color_abgr: 0xFF20_1814,
        distant_terrain: 0,
    };

    pub fn zoomed(self, factor: f32) -> Self {
        Self {
            fog_start: self.fog_start * factor,
            far_plane: self.far_plane * factor,
            far_switch_out: (self.far_switch_out * factor).min(self.far_plane * factor),
            far_switch_in: (self.far_switch_in * factor).min(self.far_plane * factor),
            ..self
        }
    }
}

/// Deterministic camera path keyframe (Step 1.4, 20 bytes per frame).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct CameraKeyframe {
    pub pos: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

#[inline]
pub const fn rgb_to_psp5650(r: u8, g: u8, b: u8) -> u16 {
    let r5 = (r as u16) >> 3;
    let g6 = (g as u16) >> 2;
    let b5 = (b as u16) >> 3;
    (b5 << 11) | (g6 << 5) | r5
}

#[inline]
pub fn quantize_pos(p: [f32; 3], center: [f32; 3], scale: [f32; 3]) -> [i16; 3] {
    let mut out = [0i16; 3];
    let mut i = 0;
    while i < 3 {
        let s = if scale[i] > 1e-6 { scale[i] } else { 1.0 };
        let norm = (p[i] - center[i]) / s;
        let clamped = if norm < -1.0 {
            -1.0
        } else if norm > 1.0 {
            1.0
        } else {
            norm
        };
        out[i] = (clamped * 32767.0) as i16;
        i += 1;
    }
    out
}

pub fn cluster_visible(table: &[u8], cluster_count: u32, from: u32, to: u32) -> bool {
    if from >= cluster_count || to >= cluster_count {
        return false;
    }
    let row_bytes = (cluster_count as usize + 7) / 8;
    let idx = from as usize * row_bytes + to as usize / 8;
    if idx >= table.len() {
        return false;
    }
    let byte = table[idx];
    byte & (1 << (to % 8)) != 0
}

pub fn set_cluster_visible(table: &mut [u8], cluster_count: u32, from: u32, to: u32) {
    if from >= cluster_count || to >= cluster_count {
        return;
    }
    let row_bytes = (cluster_count as usize + 7) / 8;
    let idx = from as usize * row_bytes + to as usize / 8;
    if idx < table.len() {
        table[idx] |= 1 << (to % 8);
    }
}

pub fn parse_header(bytes: &[u8]) -> Option<&PackHeader> {
    if bytes.len() < core::mem::size_of::<PackHeader>() {
        return None;
    }
    let hdr: &PackHeader = bytemuck::try_from_bytes(&bytes[..core::mem::size_of::<PackHeader>()]).ok()?;
    if hdr.magic != PACK_MAGIC || hdr.version != PACK_VERSION {
        return None;
    }
    Some(hdr)
}

pub fn pack_clusters<'a>(bytes: &'a [u8], hdr: &PackHeader) -> Option<&'a [PackCluster]> {
    let start = hdr.clusters_offset as usize;
    let count = hdr.cluster_count as usize;
    let byte_len = count.checked_mul(core::mem::size_of::<PackCluster>())?;
    let end = start.checked_add(byte_len)?;
    if end > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..end]).ok()
}

pub fn pack_textures<'a>(bytes: &'a [u8], hdr: &PackHeader) -> Option<&'a [PackTexture]> {
    if hdr.texture_count == 0 || hdr.textures_offset == 0 {
        return Some(&[]);
    }
    let start = hdr.textures_offset as usize;
    let count = hdr.texture_count as usize;
    let byte_len = count.checked_mul(core::mem::size_of::<PackTexture>())?;
    let end = start.checked_add(byte_len)?;
    if end > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..end]).ok()
}

pub fn cluster_batches<'a>(bytes: &'a [u8], cluster: &PackCluster) -> Option<&'a [PackBatch]> {
    if cluster.batch_count == 0 || cluster.batches_offset == 0 {
        return Some(&[]);
    }
    let start = cluster.batches_offset as usize;
    let count = cluster.batch_count as usize;
    let byte_len = count.checked_mul(core::mem::size_of::<PackBatch>())?;
    let end = start.checked_add(byte_len)?;
    if end > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..end]).ok()
}

pub fn batch_vertices<'a>(bytes: &'a [u8], batch: &PackBatch) -> Option<&'a [PackVertex]> {
    let start = batch.vertices_offset as usize;
    let count = batch.vertex_count as usize;
    let byte_len = count.checked_mul(core::mem::size_of::<PackVertex>())?;
    let end = start.checked_add(byte_len)?;
    if end > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..end]).ok()
}

pub fn cluster_vertices<'a>(bytes: &'a [u8], cluster: &PackCluster) -> Option<&'a [PackVertex]> {
    let start = cluster.vertices_offset as usize;
    let count = cluster.vertex_count as usize;
    let byte_len = count.checked_mul(core::mem::size_of::<PackVertex>())?;
    let end = start.checked_add(byte_len)?;
    if end > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_size_is_stable() {
        assert_eq!(core::mem::size_of::<PackHeader>(), 40);
    }

    #[test]
    fn structs_are_16_byte_aligned() {
        assert_eq!(core::mem::size_of::<PackVertex>(), 12);
        assert_eq!(core::mem::size_of::<PackTexture>(), 32);
        assert_eq!(core::mem::size_of::<PackBatch>(), 16);
        assert_eq!(core::mem::size_of::<PackCluster>(), 80);
    }

    #[test]
    fn cluster_visible_reads_the_right_bit() {
        let mut table = [0u8; 20];
        table[3 * 2 + 1] = 1 << 1;
        assert!(cluster_visible(&table, 10, 3, 9));
        assert!(!cluster_visible(&table, 10, 3, 8));
        assert!(!cluster_visible(&table, 10, 9, 3));
    }

    #[test]
    fn set_and_read_visibility_bit() {
        let mut table = [0u8; 20];
        set_cluster_visible(&mut table, 10, 4, 7);
        assert!(cluster_visible(&table, 10, 4, 7));
        assert!(!cluster_visible(&table, 10, 7, 4));
    }

    #[test]
    fn pack_header_round_trip() {
        let hdr = PackHeader {
            magic: PACK_MAGIC,
            version: PACK_VERSION,
            cluster_count: 2,
            clusters_offset: 48,
            texture_count: 1,
            textures_offset: 208,
            visibility_offset: 240,
            collision_offset: 0,
            far_tiles_offset: 0,
            pathfinding_offset: 0,
        };
        let bytes = bytemuck::bytes_of(&hdr);
        let parsed = parse_header(bytes).expect("valid header");
        assert_eq!(*parsed, hdr);
    }

    #[test]
    fn view_config_zoom_scales_fog_and_far() {
        let base = ViewConfig::SILENT_CARTOGRAPHER_OUTDOOR;
        let z = base.zoomed(1.5);
        assert!((z.fog_start - 105.0).abs() < 1e-4);
        assert!((z.far_plane - 210.0).abs() < 1e-4);
        assert_eq!(ViewConfig::INTERIOR_OVERRIDE.far_plane, 60.0);
    }

    #[test]
    fn camera_keyframe_round_trip() {
        let kf = CameraKeyframe {
            pos: [12.5, -34.25, 18.0],
            yaw: 1.75,
            pitch: -0.2,
        };
        let bytes = bytemuck::bytes_of(&kf);
        assert_eq!(bytes.len(), 20);
        let parsed: &CameraKeyframe = bytemuck::from_bytes(bytes);
        assert_eq!(*parsed, kf);
    }
}

/// Header at `PackHeader::far_tiles_offset` describing all 32 m x 32 m outdoor terrain tiles (Step 1.8 & 1.11).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackFarHeader {
    pub tile_count: u32,
    /// Texture index in `PackHeader::textures_offset` for the shared 512x512 far texture sheet (Step 1.11).
    pub far_sheet_tex_index: u32,
    pub _pad: [u32; 2],
}

/// One 32 m x 32 m outdoor terrain tile with both near batches and a <=10% far mesh + skirt (64 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackFarTile {
    pub center: [f32; 3],
    pub scale: [f32; 3],
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    /// Near-mesh `PackBatch` array (drawn when depth < 50 m).
    pub near_batches_offset: u32,
    pub near_batch_count: u32,
    /// Far-mesh `PackVertex` array (<=10% of near tris + 2 m skirts, drawn with shared far sheet when depth >= 50 m).
    pub far_vertices_offset: u32,
    pub far_vertex_count: u32,
}

pub fn pack_far_tiles<'a>(bytes: &'a [u8], hdr: &PackHeader) -> Option<(&'a PackFarHeader, &'a [PackFarTile])> {
    if hdr.far_tiles_offset == 0 {
        return None;
    }
    let off = hdr.far_tiles_offset as usize;
    let fhdr_sz = core::mem::size_of::<PackFarHeader>();
    if off + fhdr_sz > bytes.len() {
        return None;
    }
    let fhdr: &PackFarHeader = bytemuck::try_from_bytes(&bytes[off..off + fhdr_sz]).ok()?;
    let tiles_start = off + fhdr_sz;
    let tiles_bytes = (fhdr.tile_count as usize).checked_mul(core::mem::size_of::<PackFarTile>())?;
    let tiles_end = tiles_start.checked_add(tiles_bytes)?;
    if tiles_end > bytes.len() {
        return None;
    }
    let tiles = bytemuck::try_cast_slice(&bytes[tiles_start..tiles_end]).ok()?;
    Some((fhdr, tiles))
}

pub fn far_tile_near_batches<'a>(bytes: &'a [u8], tile: &PackFarTile) -> Option<&'a [PackBatch]> {
    if tile.near_batch_count == 0 || tile.near_batches_offset == 0 {
        return Some(&[]);
    }
    let start = tile.near_batches_offset as usize;
    let len = (tile.near_batch_count as usize).checked_mul(core::mem::size_of::<PackBatch>())?;
    if start + len > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..start + len]).ok()
}

pub fn far_tile_far_vertices<'a>(bytes: &'a [u8], tile: &PackFarTile) -> Option<&'a [PackVertex]> {
    if tile.far_vertex_count == 0 || tile.far_vertices_offset == 0 {
        return Some(&[]);
    }
    let start = tile.far_vertices_offset as usize;
    let len = (tile.far_vertex_count as usize).checked_mul(core::mem::size_of::<PackVertex>())?;
    if start + len > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..start + len]).ok()
}

impl ViewConfig {
    /// The Pillar of Autumn (`a10`): interior ship corridors (Step 2.1, PLAN.md "View distance").
    pub const PILLAR_OF_AUTUMN: Self = Self {
        fog_start: 16.0,
        far_plane: 28.0,
        far_switch_out: 50.0,
        far_switch_in: 45.0,
        sky_color_abgr: 0xFF18_1412,
        distant_terrain: 0,
    };

    /// Halo (`a30`): open ring valley hills (PLAN.md "View distance").
    pub const HALO_OUTDOOR: Self = Self {
        fog_start: 70.0,
        far_plane: 140.0,
        far_switch_out: 85.0,
        far_switch_in: 75.0,
        sky_color_abgr: 0xFFE0_BA88,
        distant_terrain: 1,
    };
}

/// Recorded PSP pad state for one 30 Hz tick (Step 2.1 input file record, 8 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct InputTick {
    pub buttons: u32,
    pub lx: u8,
    pub ly: u8,
    pub _pad: [u8; 2],
}

pub const COLLISION_GRID_DIM: usize = 32;
pub const COLLISION_GRID_CELLS: usize = COLLISION_GRID_DIM * COLLISION_GRID_DIM;

/// One spatial grid cell pointing into the sorted `PackCollisionTri` array (8 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackCollisionCell {
    pub start: u32,
    pub count: u32,
}

/// Header at `PackHeader::collision_offset` holding mission spawn, ViewConfig, and 16x16 spatial grid (64 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackCollisionHeader {
    pub tri_count: u32,
    pub spawn_pos: [f32; 3],
    pub spawn_facing: f32,
    pub view_config: ViewConfig,
    pub grid_min: [f32; 2],
    pub grid_inv_cell: [f32; 2],
    pub grid_dim: u32,
}

/// One precomputed collision triangle (64 bytes, 16-byte aligned for fast `no_std` ray & sphere tests).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackCollisionTri {
    pub v0: [f32; 3],
    pub _p0: f32,
    pub v1: [f32; 3],
    pub _p1: f32,
    pub v2: [f32; 3],
    pub _p2: f32,
    pub normal: [f32; 3],
    pub d: f32, // plane equation: dot(normal, p) + d = 0
}

pub fn pack_collision<'a>(
    bytes: &'a [u8],
    hdr: &PackHeader,
) -> Option<(&'a PackCollisionHeader, &'a [PackCollisionCell], &'a [PackCollisionTri])> {
    if hdr.collision_offset == 0 {
        return None;
    }
    let off = hdr.collision_offset as usize;
    let chdr_sz = core::mem::size_of::<PackCollisionHeader>();
    if off + chdr_sz > bytes.len() {
        return None;
    }
    let chdr: &PackCollisionHeader = bytemuck::try_from_bytes(&bytes[off..off + chdr_sz]).ok()?;
    let cell_count = (chdr.grid_dim as usize).checked_mul(chdr.grid_dim as usize)?;
    let cells_start = off + chdr_sz;
    let cells_bytes = cell_count.checked_mul(core::mem::size_of::<PackCollisionCell>())?;
    let tris_start = cells_start.checked_add(cells_bytes)?;
    let tris_bytes = (chdr.tri_count as usize).checked_mul(core::mem::size_of::<PackCollisionTri>())?;
    if tris_start.checked_add(tris_bytes)? > bytes.len() {
        return None;
    }
    let cells = bytemuck::try_cast_slice(&bytes[cells_start..tris_start]).ok()?;
    let tris = bytemuck::try_cast_slice(&bytes[tris_start..tris_start + tris_bytes]).ok()?;
    Some((chdr, cells, tris))
}

#[cfg(test)]
mod phase2_format_tests {
    use super::*;

    #[test]
    fn input_tick_and_collision_sizes_are_aligned() {
        assert_eq!(core::mem::size_of::<InputTick>(), 8);
        assert_eq!(core::mem::size_of::<PackCollisionHeader>(), 64);
        assert_eq!(core::mem::size_of::<PackCollisionTri>(), 64);

        let t = InputTick { buttons: 0x1020, lx: 200, ly: 64, _pad: [0, 0] };
        let back: &InputTick = bytemuck::from_bytes(bytemuck::bytes_of(&t));
        assert_eq!(*back, t);
    }
}

pub const SHARED_MAGIC: [u8; 4] = *b"SHPK";
pub const SHARED_VERSION: u32 = 1;

/// Model slot IDs inside `shared.hpak` (Steps 2.7, 3.1, 3.2).
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelId {
    AssaultRifleFp = 0,
    PistolFp = 1,
    FragGrenade = 2,
    Elite = 3,
    Grunt = 4,
    Marine = 5,
    Warthog = 6,
    Banshee = 7,
    Pelican = 8,
    CovenantDropship = 9,
}

/// Header for mission shared asset pack (`shared.hpak`: weapons, projectiles, characters — 32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct SharedPackHeader {
    pub magic: [u8; 4],
    pub version: u32,
    pub model_count: u32,
    pub models_offset: u32,
    pub texture_count: u32,
    pub textures_offset: u32,
    /// Byte offset to `PackEncountersHeader` inside `shared.hpak` (0 if none, Step 4.1).
    pub encounters_offset: u32,
    /// Byte offset to `PackScriptsHeader` inside `shared.hpak` (0 if none, Phase 5).
    pub scripts_offset: u32,
}

/// Texture format inside `PackTexture::mip_count` / `PackModelTexture`: 8 = PsmT8 (256 colors), 4 = PsmT4 (16 colors).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackModelTexture {
    pub width: u16,
    pub height: u16,
    pub palette_offset: u32,
    pub pixels_offset: u32,
    pub pixel_bytes: u32,
    /// Bits per pixel: 8 (weapon 128px CLUT8) or 4 (character 64px CLUT4).
    pub bpp: u8,
    pub preset: u8,
    pub _pad: [u8; 14],
}

/// One cooked 3D model inside `shared.hpak` (64 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackModel {
    pub model_id: u32,
    pub part_count: u32,
    pub parts_offset: u32,
    pub node_count: u32,
    pub nodes_offset: u32,
    pub total_triangles: u32,
    pub center: [f32; 3],
    pub scale: [f32; 3],
    pub uv_scale: [f32; 2],
    pub _pad: [u32; 2],
}

/// One draw part of a cooked model (Step 3.3: at most 8 bones per part! 32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackModelPart {
    pub texture_index: u16,
    pub preset: u8,
    pub bone_count: u8, // strictly <= 8 (Step 3.3)
    pub bones: [u8; 8],
    pub vertices_offset: u32,
    pub vertex_count: u32,
    pub _pad: [u32; 3],
}

/// Rest-pose skeleton bone node (32 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackBoneNode {
    pub parent: i16,
    pub _pad: u16,
    pub pos: [f32; 3],
    pub rot: [f32; 4], // xyzw quaternion
}

pub fn parse_shared_header(bytes: &[u8]) -> Option<&SharedPackHeader> {
    if bytes.len() < core::mem::size_of::<SharedPackHeader>() {
        return None;
    }
    let h: &SharedPackHeader = bytemuck::try_from_bytes(&bytes[..core::mem::size_of::<SharedPackHeader>()]).ok()?;
    if h.magic != SHARED_MAGIC || h.version != SHARED_VERSION {
        return None;
    }
    Some(h)
}

pub fn shared_models<'a>(bytes: &'a [u8], hdr: &SharedPackHeader) -> Option<&'a [PackModel]> {
    let start = hdr.models_offset as usize;
    let len = (hdr.model_count as usize).checked_mul(core::mem::size_of::<PackModel>())?;
    if start.checked_add(len)? > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..start + len]).ok()
}

pub fn shared_textures<'a>(bytes: &'a [u8], hdr: &SharedPackHeader) -> Option<&'a [PackModelTexture]> {
    if hdr.texture_count == 0 || hdr.textures_offset == 0 {
        return Some(&[]);
    }
    let start = hdr.textures_offset as usize;
    let len = (hdr.texture_count as usize).checked_mul(core::mem::size_of::<PackModelTexture>())?;
    if start.checked_add(len)? > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..start + len]).ok()
}

pub fn model_parts<'a>(bytes: &'a [u8], m: &PackModel) -> Option<&'a [PackModelPart]> {
    let start = m.parts_offset as usize;
    let len = (m.part_count as usize).checked_mul(core::mem::size_of::<PackModelPart>())?;
    if start.checked_add(len)? > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..start + len]).ok()
}

pub fn model_part_vertices<'a>(bytes: &'a [u8], part: &PackModelPart) -> Option<&'a [PackVertex]> {
    let start = part.vertices_offset as usize;
    let len = (part.vertex_count as usize).checked_mul(core::mem::size_of::<PackVertex>())?;
    if start.checked_add(len)? > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..start + len]).ok()
}

#[cfg(test)]
mod shared_pack_tests {
    use super::*;

    #[test]
    fn shared_pack_structs_are_aligned() {
        assert_eq!(core::mem::size_of::<SharedPackHeader>(), 32);
        assert_eq!(core::mem::size_of::<PackModelTexture>(), 32);
        assert_eq!(core::mem::size_of::<PackModel>(), 64);
        assert_eq!(core::mem::size_of::<PackModelPart>(), 32);
        assert_eq!(core::mem::size_of::<PackBoneNode>(), 32);
    }
}

// ================= Phase 4: Encounters & Pathfinding (Steps 4.1 & 4.2) =================

/// Header at `SharedPackHeader::encounters_offset` (32 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackEncountersHeader {
    pub encounter_count: u32,
    pub encounters_offset: u32,
    pub squad_count: u32,
    pub squads_offset: u32,
    pub spawn_count: u32,
    pub spawns_offset: u32,
    pub firing_pos_count: u32,
    pub firing_pos_offset: u32,
}

/// One scenario encounter packed into `shared.hpak` (48 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackEncounter {
    pub name: [u8; 32],
    pub name_hash: u32,
    pub bsp_index: i16,
    pub squad_offset: u16,
    pub squad_count: u16,
    pub firing_pos_offset: u16,
    pub firing_pos_count: u16,
    pub total_actors: u16,
}

impl PackEncounter {
    pub fn name_str(&self) -> &str {
        let len = self.name.iter().position(|&b| b == 0).unwrap_or(self.name.len());
        core::str::from_utf8(&self.name[..len]).unwrap_or("")
    }
}

/// One squad inside a `PackEncounter` (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackSquad {
    /// 0=Marine, 1=Crewman, 2=Elite, 3=Grunt, 4=Jackal
    pub actor_kind: u8,
    /// 0=Human, 1=Covenant
    pub team: u8,
    /// 0=AssaultRifle, 1=Pistol, 2=PlasmaRifle, 3=PlasmaPistol, 4=Needler
    pub weapon_kind: u8,
    pub normal_count: u8,
    pub start_offset: u16,
    pub start_count: u16,
    pub actor_palette_idx: i16,
    pub _pad: [u16; 3],
}

/// One squad starting location (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackSpawnPoint {
    pub pos: [f32; 3],
    pub yaw: f32,
}

/// One encounter firing position (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackFiringPos {
    pub pos: [f32; 3],
    pub group_index: i16,
    pub cluster_index: i16,
}

pub fn shared_encounters<'a>(
    bytes: &'a [u8],
    hdr: &SharedPackHeader,
) -> Option<(&'a [PackEncounter], &'a [PackSquad], &'a [PackSpawnPoint], &'a [PackFiringPos])> {
    if hdr.encounters_offset == 0 {
        return None;
    }
    let off = hdr.encounters_offset as usize;
    let eh_sz = core::mem::size_of::<PackEncountersHeader>();
    if off.checked_add(eh_sz)? > bytes.len() {
        return None;
    }
    let eh: &PackEncountersHeader = bytemuck::try_from_bytes(&bytes[off..off + eh_sz]).ok()?;

    let e_start = eh.encounters_offset as usize;
    let e_end = e_start.checked_add((eh.encounter_count as usize).checked_mul(core::mem::size_of::<PackEncounter>())?)?;
    let s_start = eh.squads_offset as usize;
    let s_end = s_start.checked_add((eh.squad_count as usize).checked_mul(core::mem::size_of::<PackSquad>())?)?;
    let p_start = eh.spawns_offset as usize;
    let p_end = p_start.checked_add((eh.spawn_count as usize).checked_mul(core::mem::size_of::<PackSpawnPoint>())?)?;
    let f_start = eh.firing_pos_offset as usize;
    let f_end = f_start.checked_add((eh.firing_pos_count as usize).checked_mul(core::mem::size_of::<PackFiringPos>())?)?;
    if e_end > bytes.len() || s_end > bytes.len() || p_end > bytes.len() || f_end > bytes.len() {
        return None;
    }

    let encs = bytemuck::try_cast_slice(&bytes[e_start..e_end]).ok()?;
    let squads = bytemuck::try_cast_slice(&bytes[s_start..s_end]).ok()?;
    let spawns = bytemuck::try_cast_slice(&bytes[p_start..p_end]).ok()?;
    let fps = bytemuck::try_cast_slice(&bytes[f_start..f_end]).ok()?;
    Some((encs, squads, spawns, fps))
}

/// Header at `PackHeader::pathfinding_offset` inside a level section pack (32 bytes, Step 4.2).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackPathfindingHeader {
    /// Total collision BSP surfaces in the source `sbsp` (`== raw_pf_len`).
    pub total_surfaces: u32,
    /// Number of walkable pathfinding surfaces (`pf_flags & 0x40 != 0`).
    pub node_count: u32,
    /// Offset from start of pack to `PackNavNode` array.
    pub nodes_offset: u32,
    /// FNV-1a 32-bit checksum of the source `pathfinding_surfaces` byte slice.
    pub raw_pf_checksum: u32,
    /// Offset from start of pack to raw `pathfinding_surfaces` bytes (1 byte/surface).
    pub raw_pf_offset: u32,
    pub raw_pf_len: u32,
    pub _pad: [u32; 2],
}

/// One walkable surface navigation node (24 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackNavNode {
    pub centroid: [f32; 3],
    pub surface_index: u16,
    pub pf_flags: u8,
    pub neighbor_count: u8,
    pub neighbors: [u16; 4],
}

pub fn pack_pathfinding<'a>(
    bytes: &'a [u8],
    hdr: &PackHeader,
) -> Option<(&'a PackPathfindingHeader, &'a [PackNavNode], &'a [u8])> {
    if hdr.pathfinding_offset == 0 {
        return None;
    }
    let off = hdr.pathfinding_offset as usize;
    let ph_sz = core::mem::size_of::<PackPathfindingHeader>();
    if off.checked_add(ph_sz)? > bytes.len() {
        return None;
    }
    let ph: &PackPathfindingHeader = bytemuck::try_from_bytes(&bytes[off..off + ph_sz]).ok()?;
    let n_start = ph.nodes_offset as usize;
    let n_end = n_start.checked_add((ph.node_count as usize).checked_mul(core::mem::size_of::<PackNavNode>())?)?;
    let r_start = ph.raw_pf_offset as usize;
    let r_end = r_start.checked_add(ph.raw_pf_len as usize)?;
    if n_end > bytes.len() || r_end > bytes.len() {
        return None;
    }
    let nodes = bytemuck::try_cast_slice(&bytes[n_start..n_end]).ok()?;
    let raw = &bytes[r_start..r_end];
    Some((ph, nodes, raw))
}

#[cfg(test)]
mod phase4_format_tests {
    use super::*;

    #[test]
    fn phase4_structs_are_aligned() {
        assert_eq!(core::mem::size_of::<PackHeader>(), 40);
        assert_eq!(core::mem::size_of::<SharedPackHeader>(), 32);
        assert_eq!(core::mem::size_of::<PackEncountersHeader>(), 32);
        assert_eq!(core::mem::size_of::<PackEncounter>(), 48);
        assert_eq!(core::mem::size_of::<PackSquad>(), 16);
        assert_eq!(core::mem::size_of::<PackSpawnPoint>(), 16);
        assert_eq!(core::mem::size_of::<PackFiringPos>(), 16);
        assert_eq!(core::mem::size_of::<PackPathfindingHeader>(), 32);
        assert_eq!(core::mem::size_of::<PackNavNode>(), 24);
    }
}

// ================= Phase 5: Scripts, Trigger Volumes, Cameras & BSP Switches =================

/// Header at `SharedPackHeader::scripts_offset` (32 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackScriptsHeader {
    pub trigger_count: u32,
    pub triggers_offset: u32,
    pub camera_count: u32,
    pub cameras_offset: u32,
    pub switch_count: u32,
    pub switches_offset: u32,
    pub script_count: u32,
    pub scripts_offset: u32,
}

/// One scenario trigger volume (oriented 3D box, 80 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackTriggerVolume {
    pub name: [u8; 28],
    pub name_hash: u32,
    pub forward: [f32; 3],
    pub up: [f32; 3],
    pub pos: [f32; 3],
    pub extents: [f32; 3],
}

impl PackTriggerVolume {
    pub fn name_str(&self) -> &str {
        let len = self.name.iter().position(|&b| b == 0).unwrap_or(self.name.len());
        core::str::from_utf8(&self.name[..len]).unwrap_or("")
    }
}

/// One scenario cutscene camera point (32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackCameraPoint {
    pub name_hash: u32,
    pub pos: [f32; 3],
    pub orient: [f32; 3],
    pub _pad: u32,
}

/// One BSP switch point & prefetch trigger (32 bytes, Steps 5.7 & 5.8).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackBspSwitch {
    pub trigger_index: u16,
    pub from_bsp: u16,
    pub to_bsp: u16,
    /// Load-start trigger radius around `load_start_pos` in tenths of a world unit.
    pub load_radius_wu_x10: u16,
    pub load_start_pos: [f32; 3],
    pub switch_pos: [f32; 3],
}

/// Action opcode for compiled mission script rule (Phase 5 VM).
pub const SCRIPT_ACT_AI_PLACE: u16 = 1;
pub const SCRIPT_ACT_SWITCH_BSP: u16 = 2;
pub const SCRIPT_ACT_CINEMATIC: u16 = 3;
pub const SCRIPT_ACT_GAME_WON: u16 = 4;

/// One compiled mission script rule (32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackScriptEntry {
    pub name_hash: u32,
    /// 0=startup, 1=dormant, 2=continuous, 3=static
    pub script_type: u16,
    pub bsp_index: i16,
    pub trigger_index: i16,
    pub action_kind: u16,
    pub arg0: i32,
    pub arg1: i32,
    pub arg2: i32,
    pub _pad: [u32; 2],
}

pub fn shared_scripts<'a>(
    bytes: &'a [u8],
    hdr: &SharedPackHeader,
) -> Option<(
    &'a [PackTriggerVolume],
    &'a [PackCameraPoint],
    &'a [PackBspSwitch],
    &'a [PackScriptEntry],
)> {
    if hdr.scripts_offset == 0 {
        return None;
    }
    let off = hdr.scripts_offset as usize;
    let sh_sz = core::mem::size_of::<PackScriptsHeader>();
    if off.checked_add(sh_sz)? > bytes.len() {
        return None;
    }
    let sh: &PackScriptsHeader = bytemuck::try_from_bytes(&bytes[off..off + sh_sz]).ok()?;

    let t_s = sh.triggers_offset as usize;
    let t_e = t_s.checked_add((sh.trigger_count as usize).checked_mul(core::mem::size_of::<PackTriggerVolume>())?)?;
    let c_s = sh.cameras_offset as usize;
    let c_e = c_s.checked_add((sh.camera_count as usize).checked_mul(core::mem::size_of::<PackCameraPoint>())?)?;
    let w_s = sh.switches_offset as usize;
    let w_e = w_s.checked_add((sh.switch_count as usize).checked_mul(core::mem::size_of::<PackBspSwitch>())?)?;
    let r_s = sh.scripts_offset as usize;
    let r_e = r_s.checked_add((sh.script_count as usize).checked_mul(core::mem::size_of::<PackScriptEntry>())?)?;
    if t_e > bytes.len() || c_e > bytes.len() || w_e > bytes.len() || r_e > bytes.len() {
        return None;
    }

    let triggers = bytemuck::try_cast_slice(&bytes[t_s..t_e]).ok()?;
    let cameras = bytemuck::try_cast_slice(&bytes[c_s..c_e]).ok()?;
    let switches = bytemuck::try_cast_slice(&bytes[w_s..w_e]).ok()?;
    let scripts = bytemuck::try_cast_slice(&bytes[r_s..r_e]).ok()?;
    Some((triggers, cameras, switches, scripts))
}

#[cfg(test)]
mod phase5_format_tests {
    use super::*;

    #[test]
    fn phase5_structs_are_aligned() {
        assert_eq!(core::mem::size_of::<SharedPackHeader>(), 32);
        assert_eq!(core::mem::size_of::<PackScriptsHeader>(), 32);
        assert_eq!(core::mem::size_of::<PackTriggerVolume>(), 80);
        assert_eq!(core::mem::size_of::<PackCameraPoint>(), 32);
        assert_eq!(core::mem::size_of::<PackBspSwitch>(), 32);
        assert_eq!(core::mem::size_of::<PackScriptEntry>(), 32);
    }
}
