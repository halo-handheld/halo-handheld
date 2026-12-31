//! Pack layout shared by `halo-cook` (writer) and `halo-psp` (reader).
#![no_std]

pub mod adpcm;
pub mod campaign;
pub mod fp_pack;
pub mod prop_pack;
pub mod script_pack;
pub mod slayer;
pub mod hud_pack;
pub mod ui_pack;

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
    /// Optional index into `PackTexture` table for PSP hardware 2x detail-map overlay (`u16::MAX` if none).
    pub detail_tex_index: u16,
    /// UV multiplier for the near-field hardware 2x detail-map pass (`0` = disabled).
    pub detail_scale: u16,
    pub _pad: [u8; 10],
}

/// `PackBatch::flags` bit 0: vertex buffer is a stitched `GuPrimitive::TriangleStrip`.
pub const BATCH_FLAG_STRIP: u8 = 1 << 0;

/// One material draw batch inside a cluster (16 bytes, sorted opaque/alpha-test -> additive/blend).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackBatch {
    /// Index into `PackTexture` table (`u16::MAX` = untextured vertex color only).
    pub texture_index: u16,
    /// `SurfacePreset` as u8.
    pub preset: u8,
    /// Batch flags (`BATCH_FLAG_STRIP` = non-indexed `GuPrimitive::TriangleStrip`).
    pub flags: u8,
    /// Byte offset from start of pack to `PackVertex` array (16-byte aligned).
    pub vertices_offset: u32,
    /// Number of vertices (3 per triangle for `Triangles`, or stitched strip vertex count).
    pub vertex_count: u32,
    /// Non-degenerate triangle count (`0` in legacy packs -> `vertex_count / 3`).
    pub tri_count: u32,
}

impl PackBatch {
    #[inline]
    pub const fn is_strip(&self) -> bool {
        (self.flags & BATCH_FLAG_STRIP) != 0
    }

    #[inline]
    pub const fn real_tri_count(&self) -> u32 {
        if self.tri_count > 0 {
            self.tri_count
        } else if self.is_strip() {
            self.vertex_count.saturating_sub(2)
        } else {
            self.vertex_count / 3
        }
    }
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

/// Check the ranges consumed by the GE and collision loop once, before publishing
/// a slot. Several draw paths pass pointers directly to the PSP GPU.
pub fn validate_bsp(bytes: &[u8]) -> Result<&PackHeader, &'static str> {
    let h = parse_header(bytes).ok_or("INVALID BSP HEADER")?;
    let textures = pack_textures(bytes, h).ok_or("INVALID BSP TEXTURES")?;
    if textures.len() != h.texture_count as usize {
        return Err("INVALID BSP TEXTURES");
    }
    for t in textures {
        let compressed = t.mip_count == TEX_FMT_DXT1;
        let size = (t.width as u32 * t.height as u32) / if compressed { 2 } else { 1 };
        let in_range = |offset: u32, length: u32| {
            offset != 0 && offset.is_multiple_of(16)
                && offset.checked_add(length).is_some_and(|end| end as usize <= bytes.len())
        };
        if !t.width.is_power_of_two() || !t.height.is_power_of_two()
            || t.width > 512 || t.height > 512 || t.pixel_bytes < size
            || !in_range(t.pixels_offset, t.pixel_bytes)
            || (!compressed && !in_range(t.palette_offset, 1024))
        {
            return Err("INVALID BSP TEXELS");
        }
    }
    let check_batches = |batches: Option<&[PackBatch]>, count: u32| {
        batches.is_some_and(|bs| bs.len() == count as usize && bs.iter().all(|b| {
            (b.texture_index == u16::MAX || (b.texture_index as usize) < textures.len())
                && (b.vertex_count == 0 || b.vertices_offset != 0)
                && batch_vertices(bytes, b).is_some()
        }))
    };
    for c in pack_clusters(bytes, h).ok_or("INVALID BSP CLUSTERS")? {
        if !check_batches(cluster_batches(bytes, c), c.batch_count)
            || (c.batch_count == 0 && c.vertex_count > 0 &&
                (c.vertices_offset == 0 || cluster_vertices(bytes, c).is_none()))
        {
            return Err("INVALID BSP MESH");
        }
    }
    if h.far_tiles_offset != 0 {
        let (far, tiles) = pack_far_tiles(bytes, h).ok_or("INVALID BSP TILES")?;
        if textures.get(far.far_sheet_tex_index as usize).is_some_and(|t| t.mip_count == TEX_FMT_DXT1) {
            return Err("INVALID FAR TEXTURE");
        }
        for t in tiles {
            if !check_batches(far_tile_near_batches(bytes, t), t.near_batch_count)
                || far_tile_far_vertices(bytes, t).is_none_or(|v| v.len() != t.far_vertex_count as usize)
            {
                return Err("INVALID BSP TILE MESH");
            }
        }
    }
    {
        let (_, cells, tris) = pack_collision(bytes, h).ok_or("INVALID BSP COLLISION")?;
        for c in cells {
            if c.start.checked_add(c.count).is_none_or(|n| n as usize > tris.len()) {
                return Err("INVALID BSP CELL");
            }
        }
    }
    if h.pathfinding_offset != 0 && pack_pathfinding(bytes, h).is_none() {
        return Err("INVALID BSP NAVIGATION");
    }
    Ok(h)
}

/// Load-time only. Keep the per-tick shared_encounters lookup constant time.
pub fn valid_scenario_groups(bytes: &[u8], h: &SharedPackHeader, capacity: usize) -> bool {
    let Some((encounters, squads, spawns, positions)) = shared_encounters(bytes, h) else {
        return false;
    };
    squads.len() <= capacity
        && encounters.iter().all(|e| {
            e.squad_offset as usize + e.squad_count as usize <= squads.len()
                && e.firing_pos_offset as usize + e.firing_pos_count as usize <= positions.len()
        })
        && squads.iter().all(|s| {
            s.has_group_data <= 1
                && s.start_offset as usize + s.start_count as usize <= spawns.len()
        })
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
    if off.checked_add(fhdr_sz)? > bytes.len() {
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
    if start.checked_add(len)? > bytes.len() {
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
    if start.checked_add(len)? > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..start + len]).ok()
}

impl ViewConfig {
    /// The Pillar of Autumn (`a10`): interior ship corridors with smooth UNSC slate-blue haze hiding far cutoff.
    pub const PILLAR_OF_AUTUMN: Self = Self {
        fog_start: 26.0,
        far_plane: 76.0,
        far_switch_out: 60.0,
        far_switch_in: 50.0,
        sky_color_abgr: 0xFF28_201A,
        distant_terrain: 0,
    };

    /// Covenant ship interior (`chillout`): moody indigo-violet haze for crisp indoor sightlines.
    pub const COVENANT_INTERIOR: Self = Self {
        fog_start: 28.0,
        far_plane: 80.0,
        far_switch_out: 64.0,
        far_switch_in: 54.0,
        sky_color_abgr: 0xFF2C_1822,
        distant_terrain: 0,
    };

    /// Halo (`a30`): open ring valley with classic PSP/Minecraft atmospheric horizon mist hiding view distance.
    pub const HALO_OUTDOOR: Self = Self {
        fog_start: 55.0,
        far_plane: 183.0,
        far_switch_out: 135.0,
        far_switch_in: 115.0,
        sky_color_abgr: 0xFFDC_B686,
        distant_terrain: 1,
    };

    /// 343 Guilty Spark (`ff_spark`): eerie mist-choked dark teal-green swamp fog hiding far cutoff.
    pub const SWAMP_OUTDOOR: Self = Self {
        fog_start: 14.0,
        far_plane: 66.0,
        far_switch_out: 56.0,
        far_switch_in: 48.0,
        sky_color_abgr: 0xFF3A_4836,
        distant_terrain: 0,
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
pub const COL_FLAG_CLIMBABLE: u32 = 1 << 0;
pub const COL_FLAG_BREAKABLE: u32 = 1 << 1;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackCollisionTri {
    pub v0: [f32; 3],
    pub flags: u32,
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
    if off.checked_add(chdr_sz)? > bytes.len() {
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
pub const SHARED_VERSION: u32 = 2;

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
    Crewman = 10,
    Jackal = 11,
    Captain = 12,
    MarineUnarmored = 13,
    Cyborg = 14,
    Hunter = 15,
    Ghost = 16,
    /// Sergeant Avery Johnson (`marine_armored` permutation `sgt_johnson-100`: cap, face, bare tattooed arms).
    SergeantJohnson = 17,
    /// M808B Scorpion Main Battle Tank (`vehicles\scorpion\scorpion_mp\scorpion_mp` or `vehicles\scorpion\scorpion`).
    Scorpion = 18,
    /// Oddball Skull 3P/floor prop (`weapons\ball\ball`).
    Oddball = 19,
    /// Flood Human Combat Form (`characters\floodcombat_human\floodcombat_human`).
    FloodCombatHuman = 20,
    /// Flood Elite Combat Form (`characters\floodcombat elite\floodcombat elite`).
    FloodCombatElite = 21,
    /// Flood Carrier Form (`characters\floodcarrier\floodcarrier`).
    FloodCarrier = 22,
    /// Flood Infection Form (`characters\flood_infection\flood_infection`).
    FloodInfection = 23,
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
    pub anim_count: u32,
    pub anims_offset: u32,
    /// Optional simplified distant LOD (`lod1`: real Halo CE lowest LOD or ~25% mesh) for zero-pop persistence!
    pub lod1_part_count: u32,
    pub lod1_parts_offset: u32,
    pub lod1_triangles: u32,
    /// On-screen size threshold in PSP pixels (272p): drop from `lod0` to `lod1` when `< lod1_min_px`,
    /// return to `lod0` only when `> lod1_min_px * 1.1`.
    pub lod1_min_px: f32,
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
    pub flags: u32,
    pub _pad: [u32; 2],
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


pub const PART_FLAG_SKINNED: u32 = 1 << 0;
/// V5 Hardware Lighting flag: rigid parts store 16-byte `PackLitVertex` and skinned parts store
/// 24-byte `PackLitSkinnedVertex` (both carrying Bungie's artist-authored `NORMAL_8BIT` normals).
pub const PART_FLAG_NORMALS: u32 = 1 << 1;
/// Scorpion independent turret yaw assembly (`frame turret rotator`, `frame turret`).
pub const PART_FLAG_TURRET: u32 = 1 << 2;
/// Scorpion independent 90mm cannon + coaxial MG pitch/yaw assembly (`frame aiming gun`, `frame cannon`).
pub const PART_FLAG_CANNON: u32 = 1 << 3;
/// Articulated vehicle part-group high bits (4-bit group ID `0..=15` in bits `2..=5`,
/// 100% backwards-compatible with Scorpion/Banshee `0..=3` using `TURRET`/`CANNON`).
pub const PART_FLAG_GROUP_BIT2: u32 = 1 << 4;
pub const PART_FLAG_GROUP_BIT3: u32 = 1 << 5;
pub const PART_GROUP_FLAG_MASK: u32 =
    PART_FLAG_TURRET | PART_FLAG_CANNON | PART_FLAG_GROUP_BIT2 | PART_FLAG_GROUP_BIT3;

#[inline]
pub const fn part_group_to_flags(group: u8) -> u32 {
    ((group as u32) & 0x0F) << 2
}

pub const ANIM_CLIP_IDLE: u8 = 0;
pub const ANIM_CLIP_WALK: u8 = 1;
pub const ANIM_CLIP_FIRE: u8 = 2;
pub const ANIM_CLIP_DIE: u8 = 3;
/// Retail Bungie `stand airborne-dead` arms-flailing explosion flight animation.
pub const ANIM_CLIP_AIRBORNE_DEAD: u8 = 4;
/// Retail Bungie `G-driver unarmed idle` seated Covenant Ghost pilot pose.
pub const ANIM_CLIP_SEAT_GHOST: u8 = 5;
/// Retail Bungie `W-driver unarmed idle` seated Warthog/Scorpion driver pose.
pub const ANIM_CLIP_SEAT_WARTHOG: u8 = 6;
/// Retail Bungie `W-gunner fixed idle` Warthog LAAG turret gunner pose.
pub const ANIM_CLIP_SEAT_GUNNER: u8 = 7;
/// Authentic 3P Spartan directional movement, jump/land, crouch, weapon-stance, grenade & death clips (`characters\cyborg\cyborg`).
pub const ANIM_CLIP_MOVE_BACK: u8 = 8;
pub const ANIM_CLIP_MOVE_LEFT: u8 = 9;
pub const ANIM_CLIP_MOVE_RIGHT: u8 = 10;
pub const ANIM_CLIP_AIRBORNE: u8 = 11;
pub const ANIM_CLIP_CROUCH_IDLE: u8 = 12;
pub const ANIM_CLIP_CROUCH_FRONT: u8 = 13;
pub const ANIM_CLIP_CROUCH_BACK: u8 = 14;
pub const ANIM_CLIP_CROUCH_LEFT: u8 = 15;
pub const ANIM_CLIP_CROUCH_RIGHT: u8 = 16;
pub const ANIM_CLIP_CROUCH_AIRBORNE: u8 = 17;
pub const ANIM_CLIP_PISTOL_IDLE: u8 = 18;
pub const ANIM_CLIP_PISTOL_MOVE: u8 = 19;
pub const ANIM_CLIP_MISSILE_IDLE: u8 = 20;
pub const ANIM_CLIP_MISSILE_MOVE: u8 = 21;
pub const ANIM_CLIP_THROW_GRENADE: u8 = 22;
pub const ANIM_CLIP_SEAT_PASSENGER: u8 = 23;
pub const ANIM_CLIP_SEAT_BANSHEE: u8 = 24;
pub const ANIM_CLIP_DIE_GUT: u8 = 25;
pub const ANIM_CLIP_DIE_HEAD: u8 = 26;
pub const ANIM_CLIP_DIE_BACK: u8 = 27;
pub const ANIM_CLIP_LAND_SOFT: u8 = 28;
pub const ANIM_CLIP_TURN_LEFT: u8 = 29;
pub const ANIM_CLIP_TURN_RIGHT: u8 = 30;
pub const ANIM_CLIP_LAND_HARD: u8 = 31;
pub const ANIM_CLIP_CROUCH_PISTOL_IDLE: u8 = 32;
pub const ANIM_CLIP_CROUCH_MISSILE_IDLE: u8 = 33;
pub const ANIM_CLIP_SEAT_SCORPION: u8 = 34;
/// Retail Bungie `anim_type == 2` upper-body replacement clips (`characters\cyborg\cyborg`).
pub const ANIM_CLIP_RELOAD_RIFLE: u8 = 35;
pub const ANIM_CLIP_RELOAD_PISTOL: u8 = 36;
pub const ANIM_CLIP_RELOAD_MISSILE: u8 = 37;
pub const ANIM_CLIP_MELEE_RIFLE: u8 = 38;
pub const ANIM_CLIP_MELEE_PISTOL: u8 = 39;
pub const ANIM_CLIP_MELEE_FLAG: u8 = 40;
pub const ANIM_CLIP_MELEE_BALL: u8 = 41;
pub const ANIM_CLIP_WEAPON_READY: u8 = 42;
pub const ANIM_CLIP_SEAT_PASSENGER_PISTOL: u8 = 43;
pub const ANIM_CLIP_SEAT_PASSENGER_MISSILE: u8 = 44;
/// Retail Bungie Covenant signature clips (`characters\{elite,grunt,jackal}`).
pub const ANIM_CLIP_FLEE: u8 = 45;
pub const ANIM_CLIP_EVADE_LEFT: u8 = 46;
pub const ANIM_CLIP_EVADE_RIGHT: u8 = 47;
pub const ANIM_CLIP_DIVE_FRONT: u8 = 48;
pub const ANIM_CLIP_BERSERK: u8 = 49;
pub const ANIM_CLIP_FLINCH_FRONT: u8 = 50;
pub const ANIM_CLIP_FLINCH_HAND: u8 = 51;
pub const ANIM_CLIP_DIE_LEFT: u8 = 52;
/// Retail Bungie weapon-specific 3P Spartan melee clips (`characters\cyborg\cyborg`).
pub const ANIM_CLIP_MELEE_MISSILE: u8 = 53;
pub const ANIM_CLIP_MELEE_SHOTGUN: u8 = 54;
pub const ANIM_CLIP_MELEE_SNIPER: u8 = 55;
pub const ANIM_CLIP_MELEE_PLASMA_RIFLE: u8 = 56;
pub const ANIM_CLIP_MELEE_PLASMA_PISTOL: u8 = 57;
pub const ANIM_CLIP_MELEE_NEEDLER: u8 = 58;
/// Retail Bungie Flood signature leap, airborne-melee & resurrection clips (`characters\floodcombat*`).
pub const ANIM_CLIP_LEAP_START: u8 = 59;
pub const ANIM_CLIP_LEAP_AIRBORNE: u8 = 60;
pub const ANIM_CLIP_LEAP_MELEE: u8 = 61;
pub const ANIM_CLIP_MELEE_AIRBORNE: u8 = 62;
pub const ANIM_CLIP_RESURRECT: u8 = 63;

/// PSP GE hardware-lit rigid model vertex (`TEXTURE_16BIT | COLOR_5650 | NORMAL_8BIT | VERTEX_16BIT`, 16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackLitVertex {
    pub u: i16,
    pub v: i16,
    pub color565: u16,
    pub nx: i8,
    pub ny: i8,
    pub nz: i8,
    pub _pad: u8,
    pub x: i16,
    pub y: i16,
    pub z: i16,
}

/// PSP GE hardware 8-bone skinned + hardware-lit vertex
/// (`WEIGHT_8BIT | WEIGHTS8 | TEXTURE_16BIT | COLOR_5650 | NORMAL_8BIT | VERTEX_16BIT`, 24 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackLitSkinnedVertex {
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

/// PSP GE hardware 8-bone skinned vertex (`WEIGHT_8BIT | WEIGHTS8 | TEXTURE_16BIT | COLOR_5650 | VERTEX_16BIT`, 20 bytes).
/// Weights are unsigned `0..=128` where `128 == 1.0`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackSkinnedVertex {
    pub weights: [u8; 8],
    pub u: i16,
    pub v: i16,
    pub color: u16,
    pub x: i16,
    pub y: i16,
    pub z: i16,
}

/// Cooked Halo CE `antr` skeletal animation clip header (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackAnimClip {
    pub clip_kind: u8,
    pub frame_count: u8,
    pub node_count: u8,
    pub fps: u8,
    pub looping: u8,
    pub _pad: [u8; 3],
    pub poses_offset: u32,
    pub _pad2: u32,
}

/// One bone local pose in a cooked `antr` keyframe (20 bytes).
/// Quaternion is Bungie Halo CE conjugate convention (`xyzw / 32767.0`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct PackBonePose {
    pub rot: [i16; 4],
    pub pos: [f32; 3],
}

pub fn model_part_skinned_vertices<'a>(bytes: &'a [u8], part: &PackModelPart) -> Option<&'a [PackSkinnedVertex]> {
    if (part.flags & PART_FLAG_SKINNED) == 0 {
        return None;
    }
    let start = part.vertices_offset as usize;
    let len = (part.vertex_count as usize).checked_mul(core::mem::size_of::<PackSkinnedVertex>())?;
    if start.checked_add(len)? > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..start + len]).ok()
}

pub fn model_nodes<'a>(bytes: &'a [u8], model: &PackModel) -> Option<&'a [PackBoneNode]> {
    if model.node_count == 0 || model.nodes_offset == 0 {
        return None;
    }
    let start = model.nodes_offset as usize;
    let len = (model.node_count as usize).checked_mul(core::mem::size_of::<PackBoneNode>())?;
    if start.checked_add(len)? > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..start + len]).ok()
}

pub fn model_anims<'a>(bytes: &'a [u8], model: &PackModel) -> Option<&'a [PackAnimClip]> {
    if model.anim_count == 0 || model.anims_offset == 0 {
        return None;
    }
    let start = model.anims_offset as usize;
    let len = (model.anim_count as usize).checked_mul(core::mem::size_of::<PackAnimClip>())?;
    if start.checked_add(len)? > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..start + len]).ok()
}

pub fn anim_clip_poses<'a>(bytes: &'a [u8], clip: &PackAnimClip) -> Option<&'a [PackBonePose]> {
    let count = (clip.frame_count as usize).checked_mul(clip.node_count as usize)?;
    if count == 0 || clip.poses_offset == 0 {
        return None;
    }
    let start = clip.poses_offset as usize;
    let len = count.checked_mul(core::mem::size_of::<PackBonePose>())?;
    if start.checked_add(len)? > bytes.len() {
        return None;
    }
    bytemuck::try_cast_slice(&bytes[start..start + len]).ok()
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

pub fn model_lod1_parts<'a>(bytes: &'a [u8], m: &PackModel) -> Option<&'a [PackModelPart]> {
    if m.lod1_part_count == 0 || m.lod1_parts_offset == 0 {
        return model_parts(bytes, m);
    }
    let start = m.lod1_parts_offset as usize;
    let len = (m.lod1_part_count as usize).checked_mul(core::mem::size_of::<PackModelPart>())?;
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

pub fn model_part_lit_vertices<'a>(bytes: &'a [u8], part: &PackModelPart) -> Option<&'a [PackLitVertex]> {
    if (part.flags & PART_FLAG_NORMALS) == 0 || (part.flags & PART_FLAG_SKINNED) != 0 {
        return None;
    }
    let start = part.vertices_offset as usize;
    let len = (part.vertex_count as usize).checked_mul(core::mem::size_of::<PackLitVertex>())?;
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
        assert_eq!(core::mem::size_of::<PackModel>(), 80);
        assert_eq!(core::mem::size_of::<PackModelPart>(), 32);
        assert_eq!(core::mem::size_of::<PackBoneNode>(), 32);
        assert_eq!(core::mem::size_of::<PackLitVertex>(), 16);
        assert_eq!(core::mem::size_of::<PackLitSkinnedVertex>(), 24);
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
    // Previously six zero padding bytes. Old packs retain the Normal count.
    pub platoon_index: i16,
    pub max_count: u8,
    pub has_group_data: u8,
    pub _pad: u16,
}

impl PackSquad {
    pub fn population(&self, difficulty: campaign::Difficulty) -> usize {
        let min = self.normal_count as usize;
        if self.has_group_data == 0 {
            return min;
        }
        match difficulty {
            campaign::Difficulty::Easy | campaign::Difficulty::Normal => min,
            campaign::Difficulty::Heroic => (min + self.max_count as usize) / 2,
            campaign::Difficulty::Legendary => self.max_count as usize,
        }
    }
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


// ============================================================================
// Phase 7: Audio Sound Bank (`sounds.hbnk`) & Stream (`*.hstr`) Formats
// ============================================================================

pub const SOUND_BANK_MAGIC: [u8; 4] = *b"HBNK";
pub const SOUND_BANK_VERSION: u16 = 1;
pub const STREAM_MAGIC: [u8; 4] = *b"HSTR";
pub const STREAM_VERSION: u16 = 1;

/// Step 7.11 hard audio memory budget: sound bank + all stream ring buffers <= 5,120 KB (5 MB).
pub const AUDIO_BUDGET_KB: u32 = 5_120;
/// Step 7.9 default length threshold: sounds longer than 5,000 ms stream from Memory Stick.
pub const DEFAULT_STREAM_LENGTH_LIMIT_MS: u32 = 5_000;
/// Stream ring buffer size per active stream (32 KB music + 32 KB dialogue = 64 KB total).
pub const STREAM_RING_BUF_BYTES: usize = 32 * 1024;
pub const STREAM_SLOT_COUNT: usize = 2;
pub const STREAM_TOTAL_BUF_KB: u32 = ((STREAM_RING_BUF_BYTES * STREAM_SLOT_COUNT) / 1024) as u32;

pub const SOUND_FLAG_STREAM: u16 = 1 << 0;
pub const SOUND_FLAG_LOOPING: u16 = 1 << 1;

/// Canonical mission sound IDs (Phase 7.5).
#[repr(u16)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundId {
    AssaultRifleFire = 0,
    AssaultRifleDryFire = 1,
    AssaultRifleReload = 2,
    AssaultRifleReady = 3,
    PistolFire = 4,
    PistolReload = 5,
    PlasmaRifleFire = 6,
    PlasmaRifleHit = 7,
    PlasmaPistolFire = 8,
    FragThrow = 9,
    FragBounce = 10,
    FragExplode = 11,
    MeleeImpact = 12,
    BulletImpact = 13,
    ShieldHit = 14,
    ShieldLow = 15,
    ShieldDepleted = 16,
    ShieldCharge = 17,
    Footstep = 18,
    ElitePain = 19,
    EliteDeath = 20,
    GruntPain = 21,
    GruntFlee = 22,
    MarinePain = 23,
    WarthogEngine = 24,
    WarthogChaingun = 25,
    BansheeEngine = 26,
    PelicanEngine = 27,
    MusicLoop = 28,
    DialogIntro = 29,
    DialogCombat = 30,
    SniperFire = 31,
    GruntDeath = 32,
    JackalPain = 33,
    JackalDeath = 34,
    HunterPain = 35,
    HunterDeath = 36,
    NeedlerFire = 37,
    NeedlerSupercombine = 38,
    RocketFire = 39,
    /// External 3D shield-pop burst when another Spartan/Elite/Jackal's shield breaks (never 2D HUD beep!).
    ShieldPopExt = 40,
    /// Authentic Halo CE Overshield pickup chime (`sound\sfx\ui\pickup_dbl_shield`).
    OvershieldPickup = 41,
    /// Authentic Halo CE Health Pack pickup chime (`sound\sfx\ui\pickup_health`).
    HealthPackPickup = 42,
    /// Retail Halo CE Jeff Steitzer multiplayer announcer lines (`sound\dialog\multiplayer1\*`).
    AnnSlayer = 43,
    AnnTeamSlayer = 44,
    AnnDoubleKill = 45,
    AnnTripleKill = 46,
    AnnKilltacular = 47,
    AnnKillingSpree = 48,
    AnnRunningRiot = 49,
    AnnGameOver = 50,
    /// Retail Halo CE Master Chief explosive/violent death scream (`sound\dialog\chief\deathviolent`).
    ChiefDeathViolent = 51,
    /// Retail Halo CE Master Chief bullet/quiet death groan (`sound\dialog\chief\deathquiet`).
    ChiefDeathQuiet = 52,
    /// Retail Halo CE Warthog engine ignition (`sound\sfx\vehicles\warthog_7_in`).
    WarthogEnter = 53,
    /// Retail Halo CE Warthog engine spool-down (`sound\sfx\vehicles\warthog_7_out`).
    WarthogExit = 54,
    /// Retail Halo CE Warthog gravel/dirt tire powerslide skid (`sound\sfx\impulse\impacts\dirt_skid`).
    WarthogSkid = 55,
    /// Retail Halo CE Warthog landing / heavy bump suspension clunk (`sound\sfx\impulse\impacts\warthog_suspension`).
    WarthogSuspension = 56,
    /// Retail Halo CE Warthog metallic collision thud (`sound\sfx\impulse\impacts\jeep_hit_solid`).
    WarthogImpact = 57,
    /// Retail Halo CE Ghost continuous hover hum (`sound\sfx\vehicles\ghost_lp`).
    GhostEngine = 58,
    /// Retail Halo CE Multiplayer teleporter warp activation (`sound\sfx\ui\teleporter_activate`).
    TeleporterActivate = 59,
    /// Retail Halo CE M90 Shotgun blast (`sound\sfx\weapons\shotgun\fire`).
    ShotgunFire = 60,
    /// Retail Halo CE M90 Shotgun shell reload (`sound\sfx\weapons\weapon_anims\shotgun_reload1_1`).
    ShotgunReload = 61,
    /// Retail Halo CE Active Camouflage pickup chime (`sound\sfx\ui\pickup_invis`).
    ActiveCamoPickup = 62,
    /// Retail Halo CE MP respawn countdown beep (`sound\sfx\ui\countdown_for_respawn`).
    RespawnCountdown = 63,
    /// Retail Halo CE MP player respawn chime (`sound\sfx\ui\player_respawn`).
    PlayerRespawn = 64,
    /// Retail Halo CE match/round start countdown beep (`sound\sfx\ui\countdown_timer`).
    MatchCountdown = 65,
    /// Retail Halo CE match/round start final countdown beep (`sound\sfx\ui\countdown_timer_end`).
    MatchCountdownEnd = 66,
    /// Retail Halo CE crisp UI confirm chime for kill-confirm feedback (`sound\sfx\ui\forward`).
    HitmarkerKill = 67,
    /// Retail Halo CE chime for skill medals without voice lines (`sound\sfx\ui\hill_move`).
    MedalChime = 68,
    /// Retail Halo CE Jeff Steitzer CTF & King of the Hill announcer lines (`sound\dialog\multiplayer1\*`).
    AnnCtf = 69,
    AnnFlagTakenRed = 70,
    AnnFlagTakenBlue = 71,
    AnnFlagReturnedRed = 72,
    AnnFlagReturnedBlue = 73,
    AnnRedScore = 74,
    AnnBlueScore = 75,
    AnnFlagDropped = 76,
    AnnKoth = 77,
    AnnHillControlled = 78,
    AnnHillContested = 79,
    AnnHillMoved = 80,
    /// Retail Halo CE Scorpion 90mm tank cannon boom (`sound\sfx\impulse\impacts\scorpion_projectile`).
    ScorpionCannon = 81,
    /// Retail Halo CE Banshee / Hunter Fuel Rod Cannon fire (`sound\sfx\weapons\fuel rod gun\fire`).
    FuelRodFire = 82,
    /// Retail Halo CE CTF Flag melee swing (`sound\sfx\weapons\weapon_anims\flag_melee`).
    FlagMelee = 83,
    /// Retail Halo CE CTF Flag pickup / ready (`sound\sfx\weapons\weapon_anims\flag_ready`).
    FlagReady = 84,
    /// Retail Halo CE Jeff Steitzer Oddball announcer lines (`sound\dialog\multiplayer1\*`).
    AnnOddball = 85,
    AnnTeamOddball = 86,
    AnnPlayBall = 87,
    /// Authentic Halo CE Covenant vocalizations & Spirit Dropship arrival audio (`a30.map` `snd!`).
    EliteAlert = 88,
    EliteBerserk = 89,
    EliteGrenade = 90,
    EliteMelee = 91,
    GruntAlert = 92,
    GruntGrenade = 93,
    JackalAlert = 94,
    CovenantDropship = 95,
    /// Authentic Halo CE Flood vocalizations, spore pops, and 343 Guilty Spark swamp audio (`c10.map` / `c20.map`).
    FloodCombatAlert = 96,
    FloodCombatLeap = 97,
    FloodCombatMelee = 98,
    FloodCombatPain = 99,
    FloodCombatDeath = 100,
    FloodCarrierAlert = 101,
    FloodCarrierSwell = 102,
    FloodCarrierPop = 103,
    FloodInfectionMove = 104,
    FloodInfectionMelee = 105,
    FloodInfectionPop = 106,
    /// Creepy 343 Guilty Spark Flood music loop (`sound\music\nightmare\loops` -> `ff_spark_music.hstr`).
    FirefightSparkMusic = 107,
    /// Eerie 343 Guilty Spark misty swamp ambient loop (`sound\sfx\ambience\exteriors\loops\daymarsh2` -> `ff_spark_ambience.hstr`).
    FirefightSparkAmbience = 108,
}

impl SoundId {
    pub const COUNT: usize = 109;

    pub const fn from_u16(v: u16) -> Option<Self> {
        match v {
            0 => Some(Self::AssaultRifleFire),
            1 => Some(Self::AssaultRifleDryFire),
            2 => Some(Self::AssaultRifleReload),
            3 => Some(Self::AssaultRifleReady),
            4 => Some(Self::PistolFire),
            5 => Some(Self::PistolReload),
            6 => Some(Self::PlasmaRifleFire),
            7 => Some(Self::PlasmaRifleHit),
            8 => Some(Self::PlasmaPistolFire),
            9 => Some(Self::FragThrow),
            10 => Some(Self::FragBounce),
            11 => Some(Self::FragExplode),
            12 => Some(Self::MeleeImpact),
            13 => Some(Self::BulletImpact),
            14 => Some(Self::ShieldHit),
            15 => Some(Self::ShieldLow),
            16 => Some(Self::ShieldDepleted),
            17 => Some(Self::ShieldCharge),
            18 => Some(Self::Footstep),
            19 => Some(Self::ElitePain),
            20 => Some(Self::EliteDeath),
            21 => Some(Self::GruntPain),
            22 => Some(Self::GruntFlee),
            23 => Some(Self::MarinePain),
            24 => Some(Self::WarthogEngine),
            25 => Some(Self::WarthogChaingun),
            26 => Some(Self::BansheeEngine),
            27 => Some(Self::PelicanEngine),
            28 => Some(Self::MusicLoop),
            29 => Some(Self::DialogIntro),
            30 => Some(Self::DialogCombat),
            31 => Some(Self::SniperFire),
            32 => Some(Self::GruntDeath),
            33 => Some(Self::JackalPain),
            34 => Some(Self::JackalDeath),
            35 => Some(Self::HunterPain),
            36 => Some(Self::HunterDeath),
            37 => Some(Self::NeedlerFire),
            38 => Some(Self::NeedlerSupercombine),
            39 => Some(Self::RocketFire),
            40 => Some(Self::ShieldPopExt),
            41 => Some(Self::OvershieldPickup),
            42 => Some(Self::HealthPackPickup),
            43 => Some(Self::AnnSlayer),
            44 => Some(Self::AnnTeamSlayer),
            45 => Some(Self::AnnDoubleKill),
            46 => Some(Self::AnnTripleKill),
            47 => Some(Self::AnnKilltacular),
            48 => Some(Self::AnnKillingSpree),
            49 => Some(Self::AnnRunningRiot),
            50 => Some(Self::AnnGameOver),
            51 => Some(Self::ChiefDeathViolent),
            52 => Some(Self::ChiefDeathQuiet),
            53 => Some(Self::WarthogEnter),
            54 => Some(Self::WarthogExit),
            55 => Some(Self::WarthogSkid),
            56 => Some(Self::WarthogSuspension),
            57 => Some(Self::WarthogImpact),
            58 => Some(Self::GhostEngine),
            59 => Some(Self::TeleporterActivate),
            60 => Some(Self::ShotgunFire),
            61 => Some(Self::ShotgunReload),
            62 => Some(Self::ActiveCamoPickup),
            63 => Some(Self::RespawnCountdown),
            64 => Some(Self::PlayerRespawn),
            65 => Some(Self::MatchCountdown),
            66 => Some(Self::MatchCountdownEnd),
            67 => Some(Self::HitmarkerKill),
            68 => Some(Self::MedalChime),
            69 => Some(Self::AnnCtf),
            70 => Some(Self::AnnFlagTakenRed),
            71 => Some(Self::AnnFlagTakenBlue),
            72 => Some(Self::AnnFlagReturnedRed),
            73 => Some(Self::AnnFlagReturnedBlue),
            74 => Some(Self::AnnRedScore),
            75 => Some(Self::AnnBlueScore),
            76 => Some(Self::AnnFlagDropped),
            77 => Some(Self::AnnKoth),
            78 => Some(Self::AnnHillControlled),
            79 => Some(Self::AnnHillContested),
            80 => Some(Self::AnnHillMoved),
            81 => Some(Self::ScorpionCannon),
            82 => Some(Self::FuelRodFire),
            83 => Some(Self::FlagMelee),
            84 => Some(Self::FlagReady),
            85 => Some(Self::AnnOddball),
            86 => Some(Self::AnnTeamOddball),
            87 => Some(Self::AnnPlayBall),
            88 => Some(Self::EliteAlert),
            89 => Some(Self::EliteBerserk),
            90 => Some(Self::EliteGrenade),
            91 => Some(Self::EliteMelee),
            92 => Some(Self::GruntAlert),
            93 => Some(Self::GruntGrenade),
            94 => Some(Self::JackalAlert),
            95 => Some(Self::CovenantDropship),
            96 => Some(Self::FloodCombatAlert),
            97 => Some(Self::FloodCombatLeap),
            98 => Some(Self::FloodCombatMelee),
            99 => Some(Self::FloodCombatPain),
            100 => Some(Self::FloodCombatDeath),
            101 => Some(Self::FloodCarrierAlert),
            102 => Some(Self::FloodCarrierSwell),
            103 => Some(Self::FloodCarrierPop),
            104 => Some(Self::FloodInfectionMove),
            105 => Some(Self::FloodInfectionMelee),
            106 => Some(Self::FloodInfectionPop),
            107 => Some(Self::FirefightSparkMusic),
            108 => Some(Self::FirefightSparkAmbience),
            _ => None,
        }
    }

    pub const fn default_class(self) -> SoundClass {
        match self {
            Self::DialogIntro
            | Self::DialogCombat
            | Self::AnnSlayer
            | Self::AnnTeamSlayer
            | Self::AnnDoubleKill
            | Self::AnnTripleKill
            | Self::AnnKilltacular
            | Self::AnnKillingSpree
            | Self::AnnRunningRiot
            | Self::AnnGameOver
            | Self::AnnCtf
            | Self::AnnFlagTakenRed
            | Self::AnnFlagTakenBlue
            | Self::AnnFlagReturnedRed
            | Self::AnnFlagReturnedBlue
            | Self::AnnRedScore
            | Self::AnnBlueScore
            | Self::AnnKoth
            | Self::AnnHillControlled
            | Self::AnnHillContested
            | Self::AnnOddball
            | Self::AnnTeamOddball
            | Self::AnnPlayBall => SoundClass::Dialogue,
            Self::MusicLoop
            | Self::FirefightSparkMusic
            | Self::FirefightSparkAmbience => SoundClass::Music,
            Self::AssaultRifleFire
            | Self::AssaultRifleDryFire
            | Self::AssaultRifleReload
            | Self::AssaultRifleReady
            | Self::PistolFire
            | Self::PistolReload
            | Self::FragThrow
            | Self::WarthogChaingun
            | Self::SniperFire
            | Self::RocketFire
            | Self::ScorpionCannon
            | Self::FuelRodFire
            | Self::FlagMelee
            | Self::FlagReady
            | Self::ShotgunFire
            | Self::ShotgunReload => SoundClass::PlayerWeapon,
            Self::ShieldHit
            | Self::ShieldLow
            | Self::ShieldDepleted
            | Self::ShieldCharge
            | Self::OvershieldPickup
            | Self::ActiveCamoPickup
            | Self::HealthPackPickup
            | Self::TeleporterActivate
            | Self::RespawnCountdown
            | Self::PlayerRespawn
            | Self::MatchCountdown
            | Self::MatchCountdownEnd
            | Self::HitmarkerKill
            | Self::MedalChime
            | Self::AnnFlagDropped
            | Self::AnnHillMoved => SoundClass::UiShield,
            Self::FragExplode | Self::NeedlerSupercombine | Self::FloodCarrierPop => SoundClass::Explosion,
            Self::WarthogEngine
            | Self::WarthogEnter
            | Self::WarthogExit
            | Self::WarthogSkid
            | Self::WarthogSuspension
            | Self::WarthogImpact
            | Self::GhostEngine
            | Self::BansheeEngine
            | Self::PelicanEngine
            | Self::CovenantDropship => SoundClass::Vehicle,
            Self::PlasmaRifleFire | Self::PlasmaPistolFire | Self::NeedlerFire => SoundClass::AiWeapon,
            Self::ElitePain
            | Self::EliteDeath
            | Self::EliteAlert
            | Self::EliteBerserk
            | Self::EliteGrenade
            | Self::EliteMelee
            | Self::GruntPain
            | Self::GruntDeath
            | Self::GruntFlee
            | Self::GruntAlert
            | Self::GruntGrenade
            | Self::JackalPain
            | Self::JackalDeath
            | Self::JackalAlert
            | Self::HunterPain
            | Self::HunterDeath
            | Self::MarinePain
            | Self::ChiefDeathViolent
            | Self::ChiefDeathQuiet
            | Self::FloodCombatAlert
            | Self::FloodCombatLeap
            | Self::FloodCombatMelee
            | Self::FloodCombatPain
            | Self::FloodCombatDeath
            | Self::FloodCarrierAlert
            | Self::FloodCarrierSwell
            | Self::FloodInfectionMove
            | Self::FloodInfectionMelee => SoundClass::AiSpeech,
            Self::PlasmaRifleHit
            | Self::FragBounce
            | Self::MeleeImpact
            | Self::BulletImpact
            | Self::ShieldPopExt
            | Self::FloodInfectionPop => SoundClass::Impact,
            Self::Footstep => SoundClass::Footstep,
        }
    }

    /// Default 3D attenuation range `(min_dist, max_dist)` in Halo world units (meters)
    /// when a `snd!` tag leaves `min_dist == 0 && max_dist == 0`.
    pub const fn default_range(self) -> (f32, f32) {
        match self {
            Self::MusicLoop
            | Self::FirefightSparkMusic
            | Self::FirefightSparkAmbience
            | Self::DialogIntro
            | Self::DialogCombat
            | Self::AnnSlayer
            | Self::AnnTeamSlayer
            | Self::AnnDoubleKill
            | Self::AnnTripleKill
            | Self::AnnKilltacular
            | Self::AnnKillingSpree
            | Self::AnnRunningRiot
            | Self::AnnGameOver
            | Self::AnnOddball
            | Self::AnnTeamOddball
            | Self::AnnPlayBall => (0.0, 0.0),
            Self::ShieldLow
            | Self::ShieldCharge
            | Self::OvershieldPickup
            | Self::ActiveCamoPickup
            | Self::HealthPackPickup => (0.0, 0.0),
            Self::ShieldPopExt => (3.0, 24.0),
            Self::ShieldHit | Self::ShieldDepleted => (2.5, 22.0),
            Self::FragExplode | Self::NeedlerSupercombine | Self::FloodCarrierPop => (6.0, 55.0),
            Self::SniperFire => (5.0, 95.0),
            Self::RocketFire | Self::ScorpionCannon => (6.0, 95.0),
            Self::FuelRodFire => (5.0, 70.0),
            Self::PelicanEngine | Self::CovenantDropship => (15.0, 85.0),
            Self::BansheeEngine => (5.0, 45.0),
            Self::WarthogEngine | Self::GhostEngine => (5.0, 42.0),
            Self::WarthogEnter | Self::WarthogExit => (4.0, 28.0),
            Self::TeleporterActivate => (4.0, 32.0),
            Self::WarthogSkid | Self::WarthogSuspension | Self::WarthogImpact => (4.0, 32.0),
            Self::WarthogChaingun
            | Self::AssaultRifleFire
            | Self::PistolFire
            | Self::PlasmaRifleFire
            | Self::PlasmaPistolFire
            | Self::NeedlerFire
            | Self::ShotgunFire => (3.0, 40.0),
            Self::ElitePain
            | Self::EliteDeath
            | Self::EliteAlert
            | Self::EliteBerserk
            | Self::EliteGrenade
            | Self::EliteMelee
            | Self::GruntPain
            | Self::GruntDeath
            | Self::GruntFlee
            | Self::GruntAlert
            | Self::GruntGrenade
            | Self::JackalPain
            | Self::JackalDeath
            | Self::JackalAlert
            | Self::HunterPain
            | Self::HunterDeath
            | Self::MarinePain
            | Self::ChiefDeathViolent
            | Self::ChiefDeathQuiet
            | Self::FloodCombatAlert
            | Self::FloodCombatLeap
            | Self::FloodCombatMelee
            | Self::FloodCombatPain
            | Self::FloodCombatDeath
            | Self::FloodCarrierAlert
            | Self::FloodCarrierSwell => (3.0, 32.0),
            Self::FloodInfectionMove
            | Self::FloodInfectionMelee
            | Self::FloodInfectionPop => (2.0, 22.0),
            Self::Footstep => (1.0, 12.0),
            _ => (2.0, 22.0),
        }
    }
}

/// Sound priority class (lower numeric value = higher priority; Dialogue & Music streams are never evicted).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SoundClass {
    Dialogue = 0,
    Music = 1,
    PlayerWeapon = 2,
    UiShield = 3,
    Explosion = 4,
    Vehicle = 5,
    AiWeapon = 6,
    AiSpeech = 7,
    Impact = 8,
    Footstep = 9,
}

impl SoundClass {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Dialogue,
            1 => Self::Music,
            2 => Self::PlayerWeapon,
            3 => Self::UiShield,
            4 => Self::Explosion,
            5 => Self::Vehicle,
            6 => Self::AiWeapon,
            7 => Self::AiSpeech,
            8 => Self::Impact,
            _ => Self::Footstep,
        }
    }

    /// Higher return value = higher priority in voice allocation (Step 7.7).
    pub const fn priority_rank(self) -> u8 {
        match self {
            Self::Dialogue => 100,
            Self::Music => 95,
            Self::PlayerWeapon => 80,
            Self::UiShield => 75,
            Self::Explosion => 70,
            Self::Vehicle => 60,
            Self::AiWeapon => 50,
            Self::AiSpeech => 40,
            Self::Impact => 30,
            Self::Footstep => 20,
        }
    }

    pub const fn is_protected_stream(self) -> bool {
        matches!(self, Self::Dialogue | Self::Music)
    }
}

/// Maximum resident `sounds.hbnk` size guaranteed to fit in the PSP `mission_arena` audio slab (`1.75 MiB`).
/// Shared between `halo-cook` (hard cap at cook time) and `halo-psp` (`audio_bank_cap`) so a map bank can never silently fail to load.
pub const SOUND_BANK_MAX_BYTES: usize = 1792 * 1024;

/// Header at offset 0 of `sounds.hbnk` (24 bytes, 4-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SoundBankHeader {
    pub magic: [u8; 4],
    pub version: u16,
    pub entry_count: u16,
    pub stream_count: u16,
    pub stream_buf_budget_kb: u16,
    pub length_limit_ms: u32,
    pub total_bytes: u32,
    pub _pad: u32,
}

/// One sound table entry inside `sounds.hbnk` (28 bytes, 4-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct PackSoundEntry {
    pub sound_id: u16,
    pub class: u8,
    pub channels: u8,
    pub sample_rate: u16,
    pub flags: u16,
    pub min_dist: f32,
    pub max_dist: f32,
    pub data_offset: u32,
    pub data_bytes: u32,
    pub duration_ms: u32,
}

/// Header at offset 0 of each `.hstr` ADPCM stream file (20 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct StreamHeader {
    pub magic: [u8; 4],
    pub version: u16,
    pub sound_id: u16,
    pub channels: u8,
    pub is_looping: u8,
    pub sample_rate: u16,
    pub data_bytes: u32,
    pub duration_ms: u32,
}

pub const SCRIPT_AUDIO_MAGIC: [u8; 4] = *b"HSAU";
pub const SCRIPT_AUDIO_VERSION: u32 = 1;

/// Header at offset 0 of `packs/<map>/script_audio.hpak` (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ScriptAudioHeader {
    pub magic: [u8; 4],
    pub version: u32,
    pub entry_count: u32,
    pub entries_off: u32,
}

/// One indexed retail HaloScript dialogue/music sub-stream in `script_audio.hpak` (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ScriptAudioEntry {
    /// FNV-1a lowercase hash of the retail sound/looping_sound tag path.
    pub name_hash: u32,
    /// Byte offset inside `script_audio.hpak` pointing to an embedded `StreamHeader` + IMA-ADPCM payload.
    pub sub_offset: u32,
    /// Total byte length of embedded `StreamHeader` + IMA-ADPCM payload.
    pub sub_bytes: u32,
    pub channels: u8,
    pub is_loop: u8,
    /// Exact playback duration in 30 Hz ticks (for `sound_impulse_time` & pacing).
    pub duration_ticks: u16,
}

pub fn parse_script_audio_header(bytes: &[u8]) -> Option<(&ScriptAudioHeader, &[ScriptAudioEntry])> {
    let hdr_sz = core::mem::size_of::<ScriptAudioHeader>();
    if bytes.len() < hdr_sz {
        return None;
    }
    let hdr: &ScriptAudioHeader = bytemuck::try_from_bytes(&bytes[..hdr_sz]).ok()?;
    if hdr.magic != SCRIPT_AUDIO_MAGIC || hdr.version != SCRIPT_AUDIO_VERSION {
        return None;
    }
    let ent_sz = core::mem::size_of::<ScriptAudioEntry>();
    let start = hdr.entries_off as usize;
    let end = start.checked_add((hdr.entry_count as usize).checked_mul(ent_sz)?)?;
    if end > bytes.len() {
        return None;
    }
    let entries: &[ScriptAudioEntry] = bytemuck::try_cast_slice(&bytes[start..end]).ok()?;
    Some((hdr, entries))
}

pub fn parse_sound_bank(bytes: &[u8]) -> Option<(&SoundBankHeader, &[PackSoundEntry])> {
    let hdr_sz = core::mem::size_of::<SoundBankHeader>();
    if bytes.len() < hdr_sz {
        return None;
    }
    let hdr: &SoundBankHeader = bytemuck::try_from_bytes(&bytes[..hdr_sz]).ok()?;
    if hdr.magic != SOUND_BANK_MAGIC || hdr.version != SOUND_BANK_VERSION {
        return None;
    }
    let ent_sz = core::mem::size_of::<PackSoundEntry>();
    let tbl_end = hdr_sz.checked_add((hdr.entry_count as usize).checked_mul(ent_sz)?)?;
    if tbl_end > bytes.len() {
        return None;
    }
    let entries: &[PackSoundEntry] = bytemuck::try_cast_slice(&bytes[hdr_sz..tbl_end]).ok()?;
    Some((hdr, entries))
}

pub fn parse_stream_header(bytes: &[u8]) -> Option<&StreamHeader> {
    let hdr_sz = core::mem::size_of::<StreamHeader>();
    if bytes.len() < hdr_sz {
        return None;
    }
    let hdr: &StreamHeader = bytemuck::try_from_bytes(&bytes[..hdr_sz]).ok()?;
    if hdr.magic != STREAM_MAGIC || hdr.version != STREAM_VERSION {
        return None;
    }
    Some(hdr)
}

#[cfg(test)]
mod phase7_audio_format_tests {
    use super::*;

    #[test]
    fn phase7_structs_are_aligned() {
        assert_eq!(core::mem::size_of::<SoundBankHeader>(), 24);
        assert_eq!(core::mem::size_of::<PackSoundEntry>(), 28);
        assert_eq!(core::mem::size_of::<StreamHeader>(), 20);
    }

    #[test]
    fn adpcm_mono_and_stereo_roundtrip_high_snr() {
        // Generate a 10-block (650 samples) 440 Hz + 880 Hz signal at 22,050 Hz
        let mut orig = [0i16; adpcm::XBOX_ADPCM_BLOCK_SAMPLES * 10];
        for (i, s) in orig.iter_mut().enumerate() {
            let t = i as f32 / 22050.0;
            let v = ((2.0 * core::f32::consts::PI * 440.0 * t).sin() * 0.6
                + (2.0 * core::f32::consts::PI * 880.0 * t).sin() * 0.3)
                * 24000.0;
            *s = v as i16;
        }
        let mut idx = 0i32;
        let mut sig_pow = 0.0f64;
        let mut err_pow = 0.0f64;
        for blk_i in 0..10 {
            let mut in_blk = [0i16; adpcm::XBOX_ADPCM_BLOCK_SAMPLES];
            in_blk.copy_from_slice(&orig[blk_i * 65..(blk_i + 1) * 65]);
            let mut enc = [0u8; adpcm::XBOX_ADPCM_MONO_BLOCK_BYTES];
            adpcm::encode_mono_block(&in_blk, &mut idx, &mut enc);
            let mut dec = [0i16; adpcm::XBOX_ADPCM_BLOCK_SAMPLES];
            adpcm::decode_mono_block(&enc, &mut dec);
            for j in 0..65 {
                let s = in_blk[j] as f64;
                let e = (in_blk[j] as f64) - (dec[j] as f64);
                sig_pow += s * s;
                err_pow += e * e;
            }
        }
        let snr_db = 10.0 * (sig_pow / err_pow.max(1e-9)).log10();
        // IMA ADPCM 4-bit standard SNR on mid-band tone is ~28-38 dB
        assert!(snr_db >= 25.0, "mono ADPCM SNR too low: {snr_db:.2} dB");

        // Stereo block round-trip
        let mut orig_l = [0i16; 65];
        let mut orig_r = [0i16; 65];
        for j in 0..65 {
            let t = j as f32 / 22050.0;
            orig_l[j] = ((2.0 * core::f32::consts::PI * 330.0 * t).sin() * 20000.0) as i16;
            orig_r[j] = ((2.0 * core::f32::consts::PI * 660.0 * t).cos() * 18000.0) as i16;
        }
        let mut il = 0i32;
        let mut ir = 0i32;
        let mut enc_st = [0u8; adpcm::XBOX_ADPCM_STEREO_BLOCK_BYTES];
        adpcm::encode_stereo_block(&orig_l, &orig_r, &mut il, &mut ir, &mut enc_st);
        let mut dec_l = [0i16; 65];
        let mut dec_r = [0i16; 65];
        adpcm::decode_stereo_block(&enc_st, &mut dec_l, &mut dec_r);
        let mut sp = 0.0f64;
        let mut ep = 0.0f64;
        for j in 0..65 {
            let dl = (orig_l[j] as f64) - (dec_l[j] as f64);
            let dr = (orig_r[j] as f64) - (dec_r[j] as f64);
            sp += (orig_l[j] as f64).powi(2) + (orig_r[j] as f64).powi(2);
            ep += dl * dl + dr * dr;
        }
        let st_snr = 10.0 * (sp / ep.max(1e-9)).log10();
        assert!(st_snr >= 22.0, "stereo ADPCM SNR too low: {st_snr:.2} dB");
    }

    #[test]
    fn firefight_spark_contract_and_sound_ids_roundtrip() {
        use crate::campaign::{
            mission_by_code, mission_by_id, MpMatchConfig, SlayerStart, CAMPAIGN_MISSION_COUNT,
            FIREFIGHT_HALO_MISSION_ID, FIREFIGHT_SPARK_MISSION_ID,
        };
        assert_eq!(FIREFIGHT_SPARK_MISSION_ID, 18);
        assert_eq!(CAMPAIGN_MISSION_COUNT, 19);
        assert!(MpMatchConfig::is_firefight_mission(FIREFIGHT_HALO_MISSION_ID));
        assert!(MpMatchConfig::is_firefight_mission(FIREFIGHT_SPARK_MISSION_ID));
        assert!(!MpMatchConfig::is_campaign_mission(FIREFIGHT_SPARK_MISSION_ID));
        assert!(!MpMatchConfig::is_mp_mission(FIREFIGHT_SPARK_MISSION_ID));
        assert!(MpMatchConfig::is_networkable_mission(FIREFIGHT_SPARK_MISSION_ID));
        let m = mission_by_id(FIREFIGHT_SPARK_MISSION_ID);
        assert_eq!(m.code, "ff_spark");
        assert_eq!(mission_by_code("ff_spark").unwrap().id, FIREFIGHT_SPARK_MISSION_ID);

        assert_eq!(ModelId::FloodCombatHuman as u32, 20);
        assert_eq!(ModelId::FloodCombatElite as u32, 21);
        assert_eq!(ModelId::FloodCarrier as u32, 22);
        assert_eq!(ModelId::FloodInfection as u32, 23);

        for raw in 0..SoundId::COUNT {
            let sid = SoundId::from_u16(raw as u16).expect("valid SoundId");
            assert_eq!(sid as usize, raw);
        }
        assert_eq!(SoundId::from_u16(SoundId::COUNT as u16), None);
        assert_eq!(SoundId::FirefightSparkMusic as u16, 107);
        assert_eq!(SoundId::FirefightSparkAmbience as u16, 108);

        let a = SlayerStart { position: [-120.0, -20.0, 38.55], facing: 0.80 };
        let b = SlayerStart { position: [-118.4, -18.6, 38.55], facing: 0.80 };
        let tail = crate::slayer::encode(FIREFIGHT_SPARK_MISSION_ID, b"HPAK", &[a, b]).unwrap();
        let mut buf = [0u8; 4 + crate::slayer::TAIL_BYTES];
        buf[..4].copy_from_slice(b"HPAK");
        buf[4..].copy_from_slice(&tail);
        assert_eq!(crate::slayer::split(FIREFIGHT_SPARK_MISSION_ID, &buf).unwrap().1.iter().len(), 2);
    }
}
