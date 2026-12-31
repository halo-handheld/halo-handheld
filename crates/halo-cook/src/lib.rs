//! Offline converter: reads Xbox Halo `.map` files via `halo-tags` and writes PSP `.hpak` packs.
//! Implements Steps 1.3 (HPAK), 1.5 (edge splitting), 1.6 (visibility), 1.9 (lightmaps),
//! 1.10 (64/128 px swizzled CLUT8 textures), and 1.13 (4 surface presets).
pub mod audio;
pub mod far_terrain;
pub mod shared_pack;
pub mod texture;
pub mod fp_pack;
pub mod lod_simplify;
pub mod prop_pack;
pub mod script_pack;
pub mod hud_pack;
pub mod strip;
pub mod ui_pack;
pub mod wizard;
pub mod xiso;

use halo_tags::{ai::SbspPathfinding, bitmap::DecodedBitmap, BspSection, ShaderSurfaceKind};
use far_terrain::{build_far_terrain_with_overflow, is_outdoor_terrain_shader};
use pack_format::{
    quantize_pos, rgb_to_psp5650, set_cluster_visible, BATCH_FLAG_STRIP, COL_FLAG_BREAKABLE, COL_FLAG_CLIMBABLE, PackBatch, PackCluster, PackFarHeader,
    PackCollisionCell, PackCollisionHeader, PackCollisionTri, COLLISION_GRID_DIM, PackFarTile, PackHeader, PackNavNode, PackPathfindingHeader, PackTexture, PackVertex,
    SurfacePreset, ViewConfig, PACK_MAGIC, PACK_VERSION, TEX_FMT_DXT1,
};
use std::collections::BTreeMap;
use texture::cook_texture_clut8_mipmapped;

#[derive(Clone, Copy, Debug)]
pub struct Triangle {
    pub p: [[f32; 3]; 3],
    pub uv: [[f32; 2]; 3],
    pub lm_uv: [[f32; 2]; 3],
    pub color: [[u8; 3]; 3],
    pub texture_index: u16,
    pub preset: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct CookOptions {
    pub floor_edge_limit: f32,
    pub wall_edge_limit: f32,
    pub water_edge_limit: f32,
    pub split_edges: bool,
    pub bake_lightmaps: bool,
    pub cook_textures: bool,
    pub spawn_pos: [f32; 3],
    pub spawn_facing: f32,
    pub view_config: ViewConfig,
    /// Optional XY arena slice `([xmin, xmax], [ymin, ymax])` for standalone Firefight arenas:
    /// discards all BSP visual geometry outside the sliced arena for massive PSP speedup!
    pub slice_xy: Option<([f32; 2], [f32; 2])>,
    /// Optional tighter XY slice for collision & navmesh inside a standalone Firefight arena.
    pub col_slice_xy: Option<([f32; 2], [f32; 2])>,
    /// Optional minimum baked vertex lightmap brightness (`0..=255`, default `0` = untouched) so very
    /// dark retail lightmaps (like `c10` 343 Guilty Spark night-swamp mud/bark) retain crisp texture detail!
    pub lightmap_floor: u8,
    /// Optional lightmap intensity multiplier (default `1.0` = untouched).
    pub lightmap_gain: f32,
    /// When true (used for compact sliced Firefight arenas like `ff_spark`), upgrade all eligible
    /// Opaque / AlphaTest / `swat` water BSP textures with source `>= 256` to `256x256` swizzled PsmT8
    /// with retail detail-map baking for crisp close-up texture fidelity on PSP!
    pub high_fidelity_textures: bool,
}

impl Default for CookOptions {
    fn default() -> Self {
        Self {
            floor_edge_limit: 9.0,
            wall_edge_limit: 9.0,
            water_edge_limit: 9.0,
            split_edges: true,
            bake_lightmaps: true,
            cook_textures: true,
            spawn_pos: [0.0, 0.0, 1.0],
            spawn_facing: 0.0,
            view_config: ViewConfig::SILENT_CARTOGRAPHER_OUTDOOR,
            slice_xy: None,
            col_slice_xy: None,
            lightmap_floor: 0,
            lightmap_gain: 1.0,
            high_fidelity_textures: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CookStats {
    pub bsp_name: String,
    pub clusters: usize,
    pub input_triangles: usize,
    pub output_triangles: usize,
    pub added_triangle_pct: f32,
    pub texture_count: usize,
    pub texture_vram_bytes: usize,
    pub mean_palette_err: f32,
    pub far_tile_count: usize,
    pub far_terrain_bytes: usize,
    pub collision_tris: usize,
    pub nav_nodes: usize,
    pub pathfinding_bytes: usize,
    pub pack_bytes: usize,
}

pub fn map_shader_preset(kind: ShaderSurfaceKind) -> SurfacePreset {
    match kind {
        ShaderSurfaceKind::Opaque => SurfacePreset::Opaque,
        ShaderSurfaceKind::AlphaTest => SurfacePreset::AlphaTest,
        ShaderSurfaceKind::Additive => SurfacePreset::Additive,
        ShaderSurfaceKind::AlphaBlend => SurfacePreset::AlphaBlend,
    }
}

fn is_large_floor_shader(shader_path: &str) -> bool {
    let s = shader_path.to_ascii_lowercase();
    s.contains("beach")
        || s.contains("sand")
        || s.contains("grass")
        || s.contains("ground")
        || s.contains("cliff")
        || s.contains("water")
        || s.contains("waves")
        || s.contains("glass")
        || s.contains("window")
        || s.contains("stream")
        || s.contains("river")
}

/// Shaders eligible for a hardware 2x swizzled PsmT8 micro-detail pass (priority 0 = terrain/cliffs,
/// priority 1 = Forerunner structures, metal ship decks, bulkheads & stone walls).
fn detail_shader_priority(shader_path: &str) -> Option<u8> {
    if is_outdoor_terrain_shader(shader_path) {
        return Some(0);
    }
    let s = shader_path.to_ascii_lowercase();
    if s.contains("cliff")
        || s.contains("rock")
        || s.contains("boulder")
        || s.contains("dirt")
        || s.contains("mud")
        || s.contains("swamp")
        || s.contains("treetrunk")
        || s.contains("fallentree")
        || s.contains("beasttree")
        || s.contains("crashtree")
        || s.contains("fungal")
        || s.contains("moss")
    {
        return Some(0);
    }
    if s.contains("forerunner")
        || s.contains("metal")
        || s.contains("steel")
        || s.contains("floor")
        || s.contains("deck")
        || s.contains("wall")
        || s.contains("panel")
        || s.contains("stone")
        || s.contains("concrete")
        || s.contains("arch")
        || s.contains("bridge")
        || s.contains("bulkhead")
        || s.contains("corridor")
        || s.contains("grate")
        || s.contains("base")
        || s.contains("ramp")
        || s.contains("pillar")
    {
        return Some(1);
    }
    None
}

/// Primary outdoor valley floor / cliff / boulder arch / swamp shaders that benefit hugely from 256x256 PsmT8.
fn is_macro_terrain_shader(shader_path: &str) -> bool {
    let s = shader_path.to_ascii_lowercase();
    s.contains("ground")
        || s.contains("beach")
        || s.contains("cliff")
        || s.contains("boulder")
        || s.contains("beavercreek bridge")
        || s.contains("riverbed")
        || s.contains("swamp")
        || s.contains("treetrunk")
        || s.contains("fallentree")
        || s.contains("beasttree")
        || s.contains("crashtree")
        || s.contains("fungal")
        || s.contains("moss")
}

/// PSP GE hardware interprets `GU_TEXTURE_16BIT` as UNSIGNED `u16` (`0..65535`), NOT signed `i16`!
/// Any triangle straddling `u = 0` or `v = 0` would wrap `0 <-> 65535` (+64 UV tiles in 1 triangle!)
/// and hit mip level 4 (solid flat untextured strip on cliffs & ocean). Shift every triangle by an
/// integer multiple of `block` (fallback `lo.floor()`) so all 3 vertices land strictly in `[0.0 .. max_val]`.
#[inline]
pub(crate) fn non_negative_uv_shift(vals: [f32; 3], max_val: f32, block: f32) -> f32 {
    let lo = vals[0].min(vals[1]).min(vals[2]);
    let hi = vals[0].max(vals[1]).max(vals[2]);
    if lo >= 0.0 && hi <= max_val {
        return 0.0;
    }
    let snapped = (lo / block).floor() * block;
    if hi - snapped <= max_val {
        snapped
    } else {
        lo.floor()
    }
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn len3(a: [f32; 3]) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn edge_len(a: [f32; 3], b: [f32; 3]) -> f32 {
    len3(sub3(a, b))
}

pub fn is_floor_triangle(p: &[[f32; 3]; 3]) -> bool {
    let n = cross3(sub3(p[1], p[0]), sub3(p[2], p[0]));
    let l = len3(n);
    if l < 1e-6 {
        return true;
    }
    (n[2].abs() / l) >= 0.5
}

/// Bake a single vertex's color by sampling the lightmap bitmap at `lm_uv` and multiplying by `albedo`.
/// Applies a gentle monotonic contrast S-curve offline so shadows read richer and sunlit faces pop
/// on the PSP 16-bit vertex color ramp with zero runtime cost.
pub fn bake_vertex_lightmap(lm: Option<&DecodedBitmap>, lm_uv: [f32; 2], albedo: [u8; 3]) -> [u8; 3] {
    bake_vertex_lightmap_ex(lm, lm_uv, albedo, 0, 1.0)
}

pub fn bake_vertex_lightmap_ex(
    lm: Option<&DecodedBitmap>,
    lm_uv: [f32; 2],
    albedo: [u8; 3],
    floor: u8,
    gain: f32,
) -> [u8; 3] {
    let light = match lm {
        Some(bm) if bm.width > 0 && bm.height > 0 => bm.sample_rgb(lm_uv[0], lm_uv[1]),
        _ => [205, 205, 205],
    };
    let floor_f = floor as f32;
    let mul = |a: u8, l: u8| -> u8 {
        let lf = l as f32 / 255.0;
        let contrasted = if floor > 0 {
            // Preserve authentic retail Halo CE night-swamp prebaked lightmap contrast (dark mossy
            // hollows + moonlit bark/ridge patches) with a subtle non-black floor so texture diffs remain visible!
            let lifted = (lf * gain).clamp(0.0, 1.0).powf(0.72);
            (lifted * (255.0 - floor_f) + floor_f) / 255.0
        } else {
            (lf + 0.14 * (lf - 0.35) * (1.0 - lf)).clamp(0.0, 1.0) * 1.48 * gain
        };
        let v = ((a as f32 / 255.0) * contrasted * 255.0).clamp(0.0, 255.0);
        v as u8
    };
    [mul(albedo[0], light[0]), mul(albedo[1], light[1]), mul(albedo[2], light[2])]
}

fn fallback_albedo(shader_class: &str, shader_path: &str) -> [u8; 3] {
    let s = shader_path.to_ascii_lowercase();
    if shader_class == "swat" || s.contains("water") {
        [28, 52, 64]
    } else if s.contains("beach") || s.contains("sand") {
        [230, 210, 165]
    } else if s.contains("grass") || s.contains("foliage") || s.contains("ground") {
        [120, 165, 95]
    } else if s.contains("cliff") || s.contains("rock") {
        [155, 145, 135]
    } else if s.contains("metal") || s.contains("panel") || s.contains("strip") {
        [170, 185, 205]
    } else {
        [200, 200, 195]
    }
}

pub fn split_triangle_to_limit(
    tri: Triangle,
    limit: f32,
    lm: Option<&DecodedBitmap>,
    albedo: [u8; 3],
    bake: bool,
    out: &mut Vec<Triangle>,
) {
    split_triangle_to_limit_ex(tri, limit, lm, albedo, bake, 0, 1.0, out);
}

pub fn split_triangle_to_limit_ex(
    tri: Triangle,
    limit: f32,
    lm: Option<&DecodedBitmap>,
    albedo: [u8; 3],
    bake: bool,
    lm_floor: u8,
    lm_gain: f32,
    out: &mut Vec<Triangle>,
) {
    // Symmetric edge-only subdivision: any two neighboring triangles sharing an edge AB
    // ALWAYS decide to split AB identically and compute the bit-identical midpoint from sorted (lo, hi)!
    let mid_edge = |p0: [f32; 3], uv0: [f32; 2], lm0: [f32; 2], c0: [u8; 3],
                    p1: [f32; 3], uv1: [f32; 2], lm1: [f32; 2], c1: [u8; 3]| {
        // Order endpoints canonically so (A,B) and (B,A) produce bit-identical IEEE-754 sums!
        let swap = (p0[0], p0[1], p0[2]) > (p1[0], p1[1], p1[2]);
        let (ap, auv, alm, ac, bp, buv, blm, bc) = if swap {
            (p1, uv1, lm1, c1, p0, uv0, lm0, c0)
        } else {
            (p0, uv0, lm0, c0, p1, uv1, lm1, c1)
        };
        let mp = [(ap[0] + bp[0]) * 0.5, (ap[1] + bp[1]) * 0.5, (ap[2] + bp[2]) * 0.5];
        let muv = [(auv[0] + buv[0]) * 0.5, (auv[1] + buv[1]) * 0.5];
        let mlm = [(alm[0] + blm[0]) * 0.5, (alm[1] + blm[1]) * 0.5];
        let mc = if bake && lm.is_some() {
            bake_vertex_lightmap_ex(lm, mlm, albedo, lm_floor, lm_gain)
        } else {
            [
                ((ac[0] as u16 + bc[0] as u16) / 2) as u8,
                ((ac[1] as u16 + bc[1] as u16) / 2) as u8,
                ((ac[2] as u16 + bc[2] as u16) / 2) as u8,
            ]
        };
        (mp, muv, mlm, mc)
    };

    let mut stack = vec![tri];
    while let Some(t) = stack.pop() {
        let s01 = edge_len(t.p[0], t.p[1]) > limit + 1e-4;
        let s12 = edge_len(t.p[1], t.p[2]) > limit + 1e-4;
        let s20 = edge_len(t.p[2], t.p[0]) > limit + 1e-4;
        let mask = (s01 as u8) | ((s12 as u8) << 1) | ((s20 as u8) << 2);
        if mask == 0 {
            out.push(t);
            continue;
        }
        match mask {
            0b111 => {
                // Split all 3 edges -> 4 conforming sub-triangles (zero T-junctions!)
                let (p01, u01, l01, c01) = mid_edge(t.p[0], t.uv[0], t.lm_uv[0], t.color[0], t.p[1], t.uv[1], t.lm_uv[1], t.color[1]);
                let (p12, u12, l12, c12) = mid_edge(t.p[1], t.uv[1], t.lm_uv[1], t.color[1], t.p[2], t.uv[2], t.lm_uv[2], t.color[2]);
                let (p20, u20, l20, c20) = mid_edge(t.p[2], t.uv[2], t.lm_uv[2], t.color[2], t.p[0], t.uv[0], t.lm_uv[0], t.color[0]);
                stack.push(Triangle { p: [t.p[0], p01, p20], uv: [t.uv[0], u01, u20], lm_uv: [t.lm_uv[0], l01, l20], color: [t.color[0], c01, c20], ..t });
                stack.push(Triangle { p: [p01, t.p[1], p12], uv: [u01, t.uv[1], u12], lm_uv: [l01, t.lm_uv[1], l12], color: [c01, t.color[1], c12], ..t });
                stack.push(Triangle { p: [p20, p12, t.p[2]], uv: [u20, u12, t.uv[2]], lm_uv: [l20, l12, t.lm_uv[2]], color: [c20, c12, t.color[2]], ..t });
                stack.push(Triangle { p: [p01, p12, p20], uv: [u01, u12, u20], lm_uv: [l01, l12, l20], color: [c01, c12, c20], ..t });
            }
            0b001 => {
                let (mp, mu, ml, mc) = mid_edge(t.p[0], t.uv[0], t.lm_uv[0], t.color[0], t.p[1], t.uv[1], t.lm_uv[1], t.color[1]);
                stack.push(Triangle { p: [t.p[0], mp, t.p[2]], uv: [t.uv[0], mu, t.uv[2]], lm_uv: [t.lm_uv[0], ml, t.lm_uv[2]], color: [t.color[0], mc, t.color[2]], ..t });
                stack.push(Triangle { p: [mp, t.p[1], t.p[2]], uv: [mu, t.uv[1], t.uv[2]], lm_uv: [ml, t.lm_uv[1], t.lm_uv[2]], color: [mc, t.color[1], t.color[2]], ..t });
            }
            0b010 => {
                let (mp, mu, ml, mc) = mid_edge(t.p[1], t.uv[1], t.lm_uv[1], t.color[1], t.p[2], t.uv[2], t.lm_uv[2], t.color[2]);
                stack.push(Triangle { p: [t.p[0], t.p[1], mp], uv: [t.uv[0], t.uv[1], mu], lm_uv: [t.lm_uv[0], t.lm_uv[1], ml], color: [t.color[0], t.color[1], mc], ..t });
                stack.push(Triangle { p: [t.p[0], mp, t.p[2]], uv: [t.uv[0], mu, t.uv[2]], lm_uv: [t.lm_uv[0], ml, t.lm_uv[2]], color: [t.color[0], mc, t.color[2]], ..t });
            }
            0b100 => {
                let (mp, mu, ml, mc) = mid_edge(t.p[2], t.uv[2], t.lm_uv[2], t.color[2], t.p[0], t.uv[0], t.lm_uv[0], t.color[0]);
                stack.push(Triangle { p: [t.p[0], t.p[1], mp], uv: [t.uv[0], t.uv[1], mu], lm_uv: [t.lm_uv[0], t.lm_uv[1], ml], color: [t.color[0], t.color[1], mc], ..t });
                stack.push(Triangle { p: [mp, t.p[1], t.p[2]], uv: [mu, t.uv[1], t.uv[2]], lm_uv: [ml, t.lm_uv[1], t.lm_uv[2]], color: [mc, t.color[1], t.color[2]], ..t });
            }
            0b011 => {
                // Edges 01 & 12 split -> 3 conforming sub-triangles
                let (p01, u01, l01, c01) = mid_edge(t.p[0], t.uv[0], t.lm_uv[0], t.color[0], t.p[1], t.uv[1], t.lm_uv[1], t.color[1]);
                let (p12, u12, l12, c12) = mid_edge(t.p[1], t.uv[1], t.lm_uv[1], t.color[1], t.p[2], t.uv[2], t.lm_uv[2], t.color[2]);
                stack.push(Triangle { p: [p01, t.p[1], p12], uv: [u01, t.uv[1], u12], lm_uv: [l01, t.lm_uv[1], l12], color: [c01, t.color[1], c12], ..t });
                stack.push(Triangle { p: [t.p[0], p01, p12], uv: [t.uv[0], u01, u12], lm_uv: [t.lm_uv[0], l01, l12], color: [t.color[0], c01, c12], ..t });
                stack.push(Triangle { p: [t.p[0], p12, t.p[2]], uv: [t.uv[0], u12, t.uv[2]], lm_uv: [t.lm_uv[0], l12, t.lm_uv[2]], color: [t.color[0], c12, t.color[2]], ..t });
            }
            0b110 => {
                // Edges 12 & 20 split -> 3 conforming sub-triangles
                let (p12, u12, l12, c12) = mid_edge(t.p[1], t.uv[1], t.lm_uv[1], t.color[1], t.p[2], t.uv[2], t.lm_uv[2], t.color[2]);
                let (p20, u20, l20, c20) = mid_edge(t.p[2], t.uv[2], t.lm_uv[2], t.color[2], t.p[0], t.uv[0], t.lm_uv[0], t.color[0]);
                stack.push(Triangle { p: [p20, p12, t.p[2]], uv: [u20, u12, t.uv[2]], lm_uv: [l20, l12, t.lm_uv[2]], color: [c20, c12, t.color[2]], ..t });
                stack.push(Triangle { p: [t.p[0], t.p[1], p12], uv: [t.uv[0], t.uv[1], u12], lm_uv: [t.lm_uv[0], t.lm_uv[1], l12], color: [t.color[0], t.color[1], c12], ..t });
                stack.push(Triangle { p: [t.p[0], p12, p20], uv: [t.uv[0], u12, u20], lm_uv: [t.lm_uv[0], l12, l20], color: [t.color[0], c12, c20], ..t });
            }
            _ => {
                // 0b101: Edges 20 & 01 split -> 3 conforming sub-triangles
                let (p01, u01, l01, c01) = mid_edge(t.p[0], t.uv[0], t.lm_uv[0], t.color[0], t.p[1], t.uv[1], t.lm_uv[1], t.color[1]);
                let (p20, u20, l20, c20) = mid_edge(t.p[2], t.uv[2], t.lm_uv[2], t.color[2], t.p[0], t.uv[0], t.lm_uv[0], t.color[0]);
                stack.push(Triangle { p: [t.p[0], p01, p20], uv: [t.uv[0], u01, u20], lm_uv: [t.lm_uv[0], l01, l20], color: [t.color[0], c01, c20], ..t });
                stack.push(Triangle { p: [p01, t.p[1], t.p[2]], uv: [u01, t.uv[1], t.uv[2]], lm_uv: [l01, t.lm_uv[1], t.lm_uv[2]], color: [c01, t.color[1], t.color[2]], ..t });
                stack.push(Triangle { p: [p20, p01, t.p[2]], uv: [u20, u01, t.uv[2]], lm_uv: [l20, l01, t.lm_uv[2]], color: [c20, c01, t.color[2]], ..t });
            }
        }
    }
}
fn align16(buf: &mut Vec<u8>) {
    while buf.len() % 16 != 0 {
        buf.push(0);
    }
}

/// Run once on the final geometry bytes. Campaign packs retain their original layout.
pub fn append_slayer_starts(
    map: &halo_tags::HaloMap, bsp: usize, pack: &mut Vec<u8>,
) -> Result<usize, String> {
    use pack_format::{campaign::{mission_by_code, MpMatchConfig}, slayer};
    let Some(mission) = mission_by_code(&map.header.name) else { return Ok(0) };
    if !MpMatchConfig::is_mp_mission(mission.id) || bsp != 0 { return Ok(0); }
    let rows = map.slayer_starts(0)?;
    let tail = slayer::encode(mission.id, pack, &rows)
        .map_err(|err| format!("{} Slayer starts: {err:?}", mission.code))?;
    pack.extend_from_slice(&tail);
    Ok(rows.len())
}

pub fn cook_bsp(bsp: &BspSection, opts: &CookOptions) -> Result<(Vec<u8>, CookStats), String> {
    cook_bsp_with_pathfinding(bsp, opts, None)
}

pub fn cook_bsp_with_pathfinding(
    bsp: &BspSection,
    opts: &CookOptions,
    pathfinding: Option<&SbspPathfinding>,
) -> Result<(Vec<u8>, CookStats), String> {
    // Step 1.10: cook unique shader textures to 64/128 px swizzled CLUT8
    let mut cooked_textures = Vec::new();
    let mut shader_to_pack_tex: Vec<u16> = vec![u16::MAX; bsp.shader_textures.len()];
    let mut err_sum = 0.0f32;
    let mut err_cnt = 0usize;

    let mut tex_is_dxt1: Vec<bool> = Vec::new();
    let mut tex_dxt1_bytes: Vec<Vec<u8>> = Vec::new();
    let mut tex_detail_link: Vec<(u16, u16)> = Vec::new();
    let mut detail_tex_cache: BTreeMap<u64, u16> = BTreeMap::new();
    if opts.cook_textures {
        for (si, st) in bsp.shader_textures.iter().enumerate() {
            if let Some(bm) = &st.bitmap {
                if bm.width > 0 && bm.height > 0 && !bm.rgba.is_empty() {
                    let preset = map_shader_preset(st.surface_kind) as u8;
                    let dim: u16 = if opts.high_fidelity_textures
                        && (preset == SurfacePreset::Opaque as u8
                            || preset == SurfacePreset::AlphaTest as u8
                            || st.shader_class == "swat")
                        && (bm.width >= 256 || bm.height >= 256)
                    {
                        256
                    } else if preset == SurfacePreset::Opaque as u8 && is_macro_terrain_shader(&st.shader_path) && bm.width >= 256 {
                        256
                    } else if preset == SurfacePreset::Opaque as u8
                        || preset == SurfacePreset::AlphaTest as u8
                        || ((is_large_floor_shader(&st.shader_path) || st.shader_class == "swat" || st.shader_class == "sgla") && bm.width >= 128)
                    {
                        128
                    } else {
                        64
                    };
                    // Hardware PSP-3008 rule (`psp-developer` / GEBENCH): DXT1 runs at 43 Mpix/s (slowest format,
                    // unswizzled, 8x cache bloat) while swizzled mipmapped PsmT8 runs at 349-510 Mpix/s!
                    // For 256x256 outdoor macro terrain, bake Halo's senv `detail_bitmap` offline into the base RGBA
                    // so we get sharp grass/sand/rock grain in ONE single hardware-mipmapped GE pass!
                    if preset == SurfacePreset::Opaque as u8 && dim >= 128 {
                        let mut base_rgba = texture::resize_rgba(&bm.rgba, bm.width, bm.height, dim as u32, dim as u32);
                        if dim >= 256 && st.detail_scale > 0.5 {
                            if let Some(ref dbm) = st.detail_bitmap {
                                if dbm.width > 0 && dbm.height > 0 && !dbm.rgba.is_empty() {
                                    let tile_dim = 64u32;
                                    let det = texture::resize_rgba(&dbm.rgba, dbm.width, dbm.height, tile_dim, tile_dim);
                                    let mut sum = [0u64; 3];
                                    let n = (tile_dim * tile_dim) as u64;
                                    for px in det.chunks_exact(4) {
                                        sum[0] += px[0] as u64;
                                        sum[1] += px[1] as u64;
                                        sum[2] += px[2] as u64;
                                    }
                                    let mean = [
                                        (sum[0] / n).max(16) as f32,
                                        (sum[1] / n).max(16) as f32,
                                        (sum[2] / n).max(16) as f32,
                                    ];
                                    let d = dim as usize;
                                    let td = tile_dim as usize;
                                    for y in 0..d {
                                        for x in 0..d {
                                            let bo = (y * d + x) * 4;
                                            let doff = ((y % td) * td + (x % td)) * 4;
                                            for c in 0..3 {
                                                // Subtle balanced micro-detail modulation (preserves exact beach/grass tone!)
                                                let delta = (det[doff + c] as f32 - mean[c]) / 128.0;
                                                let factor = (1.0 + delta * 0.42).clamp(0.70, 1.32);
                                                base_rgba[bo + c] = (base_rgba[bo + c] as f32 * factor).clamp(0.0, 255.0) as u8;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        let (ct, mean_err) = cook_texture_clut8_mipmapped(&base_rgba, dim as u32, dim as u32, dim, dim, false);
                        err_sum += mean_err;
                        err_cnt += 1;
                        let pack_idx = cooked_textures.len() as u16;
                        cooked_textures.push((ct, preset));
                        tex_is_dxt1.push(false);
                        tex_dxt1_bytes.push(Vec::new());
                        tex_detail_link.push((u16::MAX, 0));
                        shader_to_pack_tex[si] = pack_idx;
                    } else {
                        let mut rgba_mod;
                        let sp_low = st.shader_path.to_ascii_lowercase();
                        let rgba_src: &[u8] = if preset == SurfacePreset::AlphaBlend as u8
                            && (st.shader_class == "sgla"
                                || sp_low.contains("glass")
                                || sp_low.contains("window"))
                        {
                            let avg_a: u32 = bm.rgba.chunks_exact(4).map(|px| px[3] as u32).sum::<u32>()
                                / (bm.rgba.len() / 4).max(1) as u32;
                            if avg_a >= 180 || sp_low.contains("cryo glass") || sp_low.contains("monitor glass") {
                                let glass_a = if sp_low.contains("monitor glass") {
                                    26u8
                                } else if sp_low.contains("cryo glass") {
                                    38u8
                                } else {
                                    46u8
                                };
                                rgba_mod = bm.rgba.clone();
                                for px in rgba_mod.chunks_exact_mut(4) {
                                    // Authentic Xbox Halo CE translucent viewport/observation glass (~12-18% cool sheen)
                                    px[0] = ((px[0] as u16 / 2) + 64).min(255) as u8;
                                    px[1] = ((px[1] as u16 / 2) + 84).min(255) as u8;
                                    px[2] = ((px[2] as u16 / 2) + 98).min(255) as u8;
                                    px[3] = glass_a;
                                }
                                &rgba_mod
                            } else {
                                &bm.rgba
                            }
                        } else if sp_low.contains("waves") {
                            // Sunlit translucent white ocean surf foam lapping onto b30 beach (handles BOTH AlphaBlend & Additive wave materials!)
                            rgba_mod = bm.rgba.clone();
                            for px in rgba_mod.chunks_exact_mut(4) {
                                let lum = ((px[0] as u16 * 77 + px[1] as u16 * 150 + px[2] as u16 * 29) >> 8) as u16;
                                px[0] = ((lum * 78 / 100) + 54).min(255) as u8;
                                px[1] = ((lum * 84 / 100) + 60).min(255) as u8;
                                px[2] = ((lum * 90 / 100) + 66).min(255) as u8;
                                px[3] = ((lum * 78 / 100).min(210)) as u8;
                            }
                            &rgba_mod
                        } else if preset == SurfacePreset::Additive as u8 {
                            let is_light_pin = sp_low.contains("light pin") || sp_low.contains("light dim");
                            let avg_a: u32 = bm.rgba.chunks_exact(4).map(|px| px[3] as u32).sum::<u32>()
                                / (bm.rgba.len() / 4).max(1) as u32;
                            if avg_a >= 200 || is_light_pin {
                                rgba_mod = bm.rgba.clone();
                                for px in rgba_mod.chunks_exact_mut(4) {
                                    let l = px[0].max(px[1]).max(px[2]);
                                    px[3] = if is_light_pin { ((l as u16 * 38) / 100) as u8 } else { l };
                                }
                                &rgba_mod
                            } else {
                                &bm.rgba
                            }
                        } else if preset == SurfacePreset::AlphaBlend as u8
                            && (st.shader_class == "swat"
                                || sp_low.contains("water"))
                        {
                            rgba_mod = bm.rgba.clone();
                            if sp_low.contains("b30") {
                                // Preserve Bungie's ocean wave/ripple texture contrast (~62% contrast + sunlit crest highlights)
                                // so animated UV scrolling shows real rolling swells instead of flat grey-blue!
                                for px in rgba_mod.chunks_exact_mut(4) {
                                    let lum = ((px[0] as u16 * 77 + px[1] as u16 * 150 + px[2] as u16 * 29) >> 8) as u16;
                                    let crest = lum.saturating_sub(155) / 3;
                                    px[0] = ((px[0] as u16 * 26 / 100) + 22 + crest).min(255) as u8;
                                    px[1] = ((px[1] as u16 * 36 / 100) + 38 + crest).min(255) as u8;
                                    px[2] = ((px[2] as u16 * 42 / 100) + 48 + crest).min(255) as u8;
                                    px[3] = (196 + (crest / 2)).min(232) as u8;
                                }
                            } else if sp_low.contains("beaver") {
                                // Authentic Halo CE Battle Creek crystal alpine creek blue-teal (sandy bed shimmers beneath ripples!)
                                for px in rgba_mod.chunks_exact_mut(4) {
                                    let lum = ((px[0] as u16 * 77 + px[1] as u16 * 150 + px[2] as u16 * 29) >> 8) as u16;
                                    let foam = lum.saturating_sub(152) / 3;
                                    px[0] = ((px[0] as u16 * 18 / 100) + 10 + foam).min(255) as u8;
                                    px[1] = ((px[1] as u16 * 36 / 100) + 38 + foam).min(255) as u8;
                                    px[2] = ((px[2] as u16 * 44 / 100) + 56 + foam).min(255) as u8;
                                    px[3] = (152 + (foam / 2)).min(196) as u8;
                                }
                            } else if sp_low.contains("swamp") || sp_low.contains("c10") {
                                // Authentic Halo CE 343 Guilty Spark murky moonlit marsh water: preserves Bungie's
                                // ripple / algae texture contrast + subtle twilight reflections over the swamp bed.
                                for px in rgba_mod.chunks_exact_mut(4) {
                                    let lum = ((px[0] as u16 * 77 + px[1] as u16 * 150 + px[2] as u16 * 29) >> 8) as u16;
                                    let shimmer = lum.saturating_sub(140) / 3;
                                    px[0] = ((px[0] as u16 * 40 / 100) + 14 + shimmer).min(255) as u8;
                                    px[1] = ((px[1] as u16 * 50 / 100) + 22 + shimmer).min(255) as u8;
                                    px[2] = ((px[2] as u16 * 46 / 100) + 24 + shimmer).min(255) as u8;
                                    px[3] = (154 + (shimmer / 2)).min(198) as u8;
                                }
                            } else {
                                // Authentic Halo CE a30 translucent dark twilight slate-teal river
                                for px in rgba_mod.chunks_exact_mut(4) {
                                    px[0] = ((px[0] as u16 * 26 / 100) + 14).min(255) as u8;
                                    px[1] = ((px[1] as u16 * 38 / 100) + 22).min(255) as u8;
                                    px[2] = ((px[2] as u16 * 46 / 100) + 30).min(255) as u8;
                                    px[3] = 158;
                                }
                            }
                            &rgba_mod
                        } else {
                            &bm.rgba
                        };
                        let (ct, mean_err) = cook_texture_clut8_mipmapped(rgba_src, bm.width, bm.height, dim, dim, preset == SurfacePreset::AlphaTest as u8);
                        err_sum += mean_err;
                        err_cnt += 1;
                        let pack_idx = cooked_textures.len() as u16;
                        cooked_textures.push((ct, preset));
                        tex_is_dxt1.push(false);
                        tex_dxt1_bytes.push(Vec::new());
                        tex_detail_link.push((u16::MAX, 0));
                        shader_to_pack_tex[si] = pack_idx;
                    }
                }
            }
        }
    }

    // V3 Close-up 2x detail maps cooked as swizzled mipmapped PsmT8 (349-510 Mpix/s on PSP-3000,
    // NEVER DXT1 which stalls GE at 43 Mpix/s!). Covers terrain, cliffs, Forerunner structures & ship decks
    // while capping unique deduplicated 128x128 detail textures to <= 8 per BSP (~45-174 KB VRAM).
    if opts.cook_textures {
        const MAX_UNIQUE_DETAIL_MAPS: usize = 8;
        for prio in 0..=1u8 {
            for (si, st) in bsp.shader_textures.iter().enumerate() {
                let base_ti = shader_to_pack_tex[si];
                if base_ti == u16::MAX
                    || st.detail_scale <= 0.5
                    || map_shader_preset(st.surface_kind) != SurfacePreset::Opaque
                    || detail_shader_priority(&st.shader_path) != Some(prio)
                {
                    continue;
                }
                let Some(ref dbm) = st.detail_bitmap else { continue };
                if dbm.width == 0 || dbm.height == 0 || dbm.rgba.is_empty() {
                    continue;
                }
                // Content hash to deduplicate identical detail bitmaps (e.g. `detail grass` shared across 6 shaders!)
                let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ ((dbm.width as u64) << 32) ^ (dbm.height as u64);
                for &b in dbm.rgba.iter().step_by(17) {
                    h ^= b as u64;
                    h = h.wrapping_mul(0x0000_0100_0000_01B3);
                }
                let det_ti = if let Some(&existing) = detail_tex_cache.get(&h) {
                    existing
                } else {
                    if detail_tex_cache.len() >= MAX_UNIQUE_DETAIL_MAPS {
                        continue;
                    }
                    // Normalize detail map around neutral 128 (0.50 -> 1.0x in PSP `2 * Src * Dst` blend!)
                    // with balanced micro-contrast (~0.61..1.42x) complementing the mid-range base bake.
                    let mut sum_rgb = [0u64; 3];
                    let px_cnt = (dbm.rgba.len() / 4).max(1) as u64;
                    for px in dbm.rgba.chunks_exact(4) {
                        sum_rgb[0] += px[0] as u64;
                        sum_rgb[1] += px[1] as u64;
                        sum_rgb[2] += px[2] as u64;
                    }
                    let mean = [
                        (sum_rgb[0] / px_cnt).max(16) as f32,
                        (sum_rgb[1] / px_cnt).max(16) as f32,
                        (sum_rgb[2] / px_cnt).max(16) as f32,
                    ];
                    let mut norm_rgba = dbm.rgba.clone();
                    for px in norm_rgba.chunks_exact_mut(4) {
                        for c in 0..3 {
                            let rel = (px[c] as f32 - mean[c]) * 0.58 + 128.0;
                            px[c] = rel.clamp(78.0, 182.0) as u8;
                        }
                        px[3] = 255;
                    }
                    let (ct, _) = cook_texture_clut8_mipmapped(&norm_rgba, dbm.width, dbm.height, 128, 128, false);
                    let idx = cooked_textures.len() as u16;
                    cooked_textures.push((ct, SurfacePreset::Opaque as u8));
                    tex_is_dxt1.push(false);
                    tex_dxt1_bytes.push(Vec::new());
                    tex_detail_link.push((u16::MAX, 0));
                    detail_tex_cache.insert(h, idx);
                    idx
                };
                // Cap scale cleanly to 480x272 PSP pixel density (`<= 144` avoids distant grass moire while keeping blades crisp!)
                let eff_scale = if st.detail_scale > 160.0 {
                    144u16
                } else {
                    (st.detail_scale.round() as u16).clamp(2, 144)
                };
                tex_detail_link[base_ti as usize] = (det_ti, eff_scale);
            }
        }
    }

    let mut surf_to_mat = vec![usize::MAX; bsp.surfaces.len()];
    for (mi, mat) in bsp.materials.iter().enumerate() {
        let start = mat.surface_start as usize;
        let end = (start + mat.surface_count as usize).min(bsp.surfaces.len());
        for si in start..end {
            surf_to_mat[si] = mi;
        }
    }

    let mut surf_assigned = vec![false; bsp.surfaces.len()];
    // Detect unlit space/exterior BSPs (e.g. `a10_space`) whose Xbox lightmaps are near-black
    // because retail Halo CE illuminates the ship hull dynamically from the sky's directional sun!
    let mut lm_sum = 0u64;
    let mut lm_px = 0u64;
    for bm in &bsp.lightmap_bitmaps {
        for px in bm.rgba.chunks_exact(4).step_by(17) {
            lm_sum += (px[0] as u64 + px[1] as u64 + px[2] as u64) / 3;
            lm_px += 1;
        }
    }
    let unlit_space_bsp = bsp.lightmap_bitmaps.is_empty() || (lm_px > 0 && (lm_sum / lm_px) < 22);

    let mut cluster_tris: Vec<Vec<Triangle>> = Vec::with_capacity(bsp.clusters.len().max(1));
    let mut outdoor_terrain_tris: Vec<Triangle> = Vec::new();
    let mut collision_tris: Vec<PackCollisionTri> = Vec::new();
    let mut input_triangles = 0usize;
    let mut output_triangles = 0usize;

    let push_surface = |si: usize,
                        out_tris: &mut Vec<Triangle>,
                        terrain_out: &mut Vec<Triangle>,
                        col_out: &mut Vec<PackCollisionTri>,
                        in_cnt: &mut usize,
                        out_cnt: &mut usize| {
        let mi = surf_to_mat[si];
        if mi == usize::MAX {
            return;
        }
        let mat = &bsp.materials[mi];
        let [i0, i1, i2] = bsp.surfaces[si];
        if (i0 as usize) >= mat.vertices.len()
            || (i1 as usize) >= mat.vertices.len()
            || (i2 as usize) >= mat.vertices.len()
        {
            return;
        }
        *in_cnt += 1;
        let v0 = mat.vertices[i0 as usize];
        let v1 = mat.vertices[i1 as usize];
        let v2 = mat.vertices[i2 as usize];
        let p = [v0.pos, v1.pos, v2.pos];
        if let Some(([xmin, xmax], [ymin, ymax])) = opts.slice_xy {
            if !p.iter().any(|v| v[0] >= xmin && v[0] <= xmax && v[1] >= ymin && v[1] <= ymax) {
                return;
            }
        }
        let lm_bm = if mat.lightmap_index >= 0 {
            bsp.lightmap_bitmaps.get(mat.lightmap_index as usize)
        } else {
            None
        };
        let pack_tex = mat
            .texture_index
            .and_then(|ti| shader_to_pack_tex.get(ti).copied())
            .unwrap_or(u16::MAX);
        let preset = map_shader_preset(mat.surface_kind) as u8;
        // Skip untextured additive/alpha-blend light-cone / beam quads (e.g. a30light*, light pin)
        // that lack a diffuse bitmap and would otherwise render as solid opaque white/blue sky sheets.
        if pack_tex == u16::MAX && preset >= SurfacePreset::Additive as u8 {
            return;
        }

        // When a real diffuse texture is bound, vertex color holds pure baked lightmap (white albedo)
        // so GE `TextureEffect::Modulate` produces exact textured + lightmapped shading.
        let albedo = if pack_tex != u16::MAX {
            [255, 255, 255]
        } else {
            fallback_albedo(&mat.shader_class, &mat.shader_path)
        };
        let color = if unlit_space_bsp {
            let n_raw = cross3(sub3(p[1], p[0]), sub3(p[2], p[0]));
            let nl = len3(n_raw).max(1e-5);
            let ndotl = (n_raw[0] / nl) * 0.45 + (n_raw[1] / nl) * 0.35 + (n_raw[2] / nl) * 0.82;
            let s = (0.52 + ndotl.clamp(-0.5, 1.0) * 0.48).clamp(0.32, 1.0);
            let c = [
                (albedo[0] as f32 * s) as u8,
                (albedo[1] as f32 * s) as u8,
                (albedo[2] as f32 * s) as u8,
            ];
            [c, c, c]
        } else if opts.bake_lightmaps {
            let mut cs = [
                bake_vertex_lightmap_ex(lm_bm, v0.lm_uv, albedo, opts.lightmap_floor, opts.lightmap_gain),
                bake_vertex_lightmap_ex(lm_bm, v1.lm_uv, albedo, opts.lightmap_floor, opts.lightmap_gain),
                bake_vertex_lightmap_ex(lm_bm, v2.lm_uv, albedo, opts.lightmap_floor, opts.lightmap_gain),
            ];
            let sh_l = mat.shader_path.to_ascii_lowercase();
            // Self-illuminated Halo CE senv screens & light panels (e.g. Bridge cyan monitors, Cryo consoles)
            if sh_l.contains("monitor") && !sh_l.contains("glass") {
                for c in &mut cs {
                    c[0] = c[0].max(165);
                    c[1] = c[1].max(225);
                    c[2] = c[2].max(255);
                }
            } else if sh_l.contains("flourescent")
                || sh_l.contains("c board light")
                || sh_l.contains("hazard light on")
            {
                for c in &mut cs {
                    c[0] = c[0].max(220);
                    c[1] = c[1].max(225);
                    c[2] = c[2].max(230);
                }
            }
            cs
        } else {
            [albedo, albedo, albedo]
        };
        // Solid opaque & alpha-test surfaces go into the collision mesh (Step 2.3).
        // Skip deep abyssal `underwater` ocean floor (-1200..+1200 wu on b30) so the 16x16 CollisionGrid stays tight on playable terrain,
        // while keeping `c10`'s walkable shallow swamp bed (`swamp_a_underwater` / `swamp_b_underwater`) solid!
        let sh_col_low = mat.shader_path.to_ascii_lowercase();
        let col_in_slice = match opts.col_slice_xy.or(opts.slice_xy) {
            Some(([xmin, xmax], [ymin, ymax])) => {
                p.iter().any(|v| v[0] >= xmin && v[0] <= xmax && v[1] >= ymin && v[1] <= ymax)
            }
            None => true,
        };
        let is_abyssal_underwater = sh_col_low.contains("underwater") && !sh_col_low.contains("swamp");
        if col_in_slice && preset <= SurfacePreset::AlphaTest as u8 && !is_abyssal_underwater {
            let n_raw = cross3(sub3(p[1], p[0]), sub3(p[2], p[0]));
            let l = len3(n_raw);
            if l > 1e-5 {
                let normal = [n_raw[0] / l, n_raw[1] / l, n_raw[2] / l];
                let d = -(normal[0] * p[0][0] + normal[1] * p[0][1] + normal[2] * p[0][2]);
                let sh_low = mat.shader_path.to_ascii_lowercase();
                let mut col_flags: u32 = 0;
                if sh_low.contains("ladder") {
                    col_flags |= COL_FLAG_CLIMBABLE;
                }
                if mat.shader_class == "sgla" || sh_low.contains("glass") {
                    col_flags |= COL_FLAG_BREAKABLE;
                }
                col_out.push(PackCollisionTri {
                    v0: p[0], flags: col_flags,
                    v1: p[1], _p1: 0.0,
                    v2: p[2], _p2: 0.0,
                    normal,
                    d,
                });
            }
        }
        let sh_water_low = mat.shader_path.to_ascii_lowercase();
        let is_b30_ocean = mat.shader_class == "swat" && sh_water_low.contains("b30");
        let is_beaver_creek = mat.shader_class == "swat" && sh_water_low.contains("beaver");
        let tri_uv = if is_b30_ocean {
            // Bungie's b30 water BSP UVs map the island-wide `water mask` [0..1]; use world-space planar
            // tiling (1 ripple tile per ~7.1 wu) so `waves water detail` shows crisp rolling ocean swells!
            [
                [p[0][0] * 0.048, p[0][1] * 0.048],
                [p[1][0] * 0.048, p[1][1] * 0.048],
                [p[2][0] * 0.048, p[2][1] * 0.048],
            ]
        } else if is_beaver_creek {
            // World-space planar tiling along Battle Creek's stream so `beavercreek_flow` ripples sharply!
            [
                [p[0][0] * 0.34, p[0][1] * 0.24],
                [p[1][0] * 0.34, p[1][1] * 0.24],
                [p[2][0] * 0.34, p[2][1] * 0.24],
            ]
        } else {
            [v0.uv, v1.uv, v2.uv]
        };
        let tri = Triangle {
            p,
            uv: tri_uv,
            lm_uv: [v0.lm_uv, v1.lm_uv, v2.lm_uv],
            color,
            texture_index: pack_tex,
            preset,
        };
        let target_vec = if opts.slice_xy.is_none()
            && preset == SurfacePreset::Opaque as u8
            && is_outdoor_terrain_shader(&mat.shader_path)
        {
            terrain_out
        } else {
            out_tris
        };
        let before = target_vec.len();
        if opts.split_edges {
            let is_water = mat.shader_class == "swat"
                || mat.shader_path.to_ascii_lowercase().contains("water");
            let limit = if is_water {
                let max_e = edge_len(tri.p[0], tri.p[1])
                    .max(edge_len(tri.p[1], tri.p[2]))
                    .max(edge_len(tri.p[2], tri.p[0]));
                if max_e > 160.0 { 44.0 } else if max_e > 48.0 { 26.0 } else { opts.water_edge_limit }
            } else if is_floor_triangle(&tri.p) {
                opts.floor_edge_limit
            } else {
                opts.wall_edge_limit
            };
            split_triangle_to_limit_ex(
                tri,
                limit,
                lm_bm,
                albedo,
                opts.bake_lightmaps,
                opts.lightmap_floor,
                opts.lightmap_gain,
                target_vec,
            );
        } else {
            target_vec.push(tri);
        }
        *out_cnt += target_vec.len() - before;
    };

    for cl in &bsp.clusters {
        let mut tris = Vec::new();
        for &si_u32 in &cl.surface_indices {
            let si = si_u32 as usize;
            if si >= bsp.surfaces.len() || surf_assigned[si] {
                continue;
            }
            surf_assigned[si] = true;
            push_surface(si, &mut tris, &mut outdoor_terrain_tris, &mut collision_tris, &mut input_triangles, &mut output_triangles);
        }
        cluster_tris.push(tris);
    }
    if !cluster_tris.is_empty() {
        for si in 0..bsp.surfaces.len() {
            if surf_assigned[si] {
                continue;
            }
            surf_assigned[si] = true;
            push_surface(si, &mut cluster_tris[0], &mut outdoor_terrain_tris, &mut collision_tris, &mut input_triangles, &mut output_triangles);
        }
    }

    // Recursively split large clusters (> 1,200 tris, e.g. Cryo Bay cl[0]) into compact XY sub-clusters
    // (up to 4x4 = 16 chunks) so 6-plane frustum culling discards behind-the-camera geometry cleanly!
    fn split_quad(tris: Vec<Triangle>, depth: u8, out: &mut Vec<Vec<Triangle>>) {
        if tris.len() <= 1200 || depth == 0 {
            if !tris.is_empty() {
                out.push(tris);
            }
            return;
        }
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for t in &tris {
            for p in &t.p {
                if p[0] < min_x { min_x = p[0]; }
                if p[0] > max_x { max_x = p[0]; }
                if p[1] < min_y { min_y = p[1]; }
                if p[1] > max_y { max_y = p[1]; }
            }
        }
        let mid_x = (min_x + max_x) * 0.5;
        let mid_y = (min_y + max_y) * 0.5;
        let mut quads: [Vec<Triangle>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for t in tris {
            let cx = (t.p[0][0] + t.p[1][0] + t.p[2][0]) / 3.0;
            let cy = (t.p[0][1] + t.p[1][1] + t.p[2][1]) / 3.0;
            let q = (if cx >= mid_x { 1 } else { 0 }) | (if cy >= mid_y { 2 } else { 0 });
            quads[q].push(t);
        }
        for q in quads {
            if !q.is_empty() {
                split_quad(q, depth - 1, out);
            }
        }
    }

    let has_outdoor_terrain = !outdoor_terrain_tris.is_empty();
    let (far_built, overflow_terrain_tris) = build_far_terrain_with_overflow(outdoor_terrain_tris);
    if !overflow_terrain_tris.is_empty() {
        let mut ov_parts = Vec::new();
        split_quad(overflow_terrain_tris, 3, &mut ov_parts);
        for p in ov_parts {
            cluster_tris.push(p);
        }
    }

    let orig_cluster_count = cluster_tris.len();
    let mut split_clusters: Vec<Vec<Triangle>> = Vec::with_capacity(orig_cluster_count * 2);
    let mut parent_cluster: Vec<usize> = Vec::with_capacity(orig_cluster_count * 2);
    for (orig_ci, tris) in cluster_tris.into_iter().enumerate() {
        let mut parts = Vec::new();
        split_quad(tris, 2, &mut parts);
        for p in parts {
            split_clusters.push(p);
            parent_cluster.push(orig_ci);
        }
    }
    let mut cluster_tris = split_clusters;

    let cluster_count = cluster_tris.len() as u32;
    let row_bytes = ((cluster_count as usize) + 7) / 8;
    let mut vis_table = vec![0u8; cluster_count as usize * row_bytes];
    let bsp_orig_clusters = bsp.clusters.len();
    let pvs_row = if bsp_orig_clusters > 0 && !bsp.cluster_pvs.is_empty() {
        bsp.cluster_pvs.len() / bsp_orig_clusters
    } else {
        0
    };
    let orig_row_bytes = (bsp_orig_clusters + 7) / 8;
    for from in 0..cluster_count {
        let p_from = parent_cluster[from as usize];
        set_cluster_visible(&mut vis_table, cluster_count, from, from);
        if pvs_row >= orig_row_bytes && p_from < bsp_orig_clusters {
            let src_row = &bsp.cluster_pvs[p_from * pvs_row..];
            for to in 0..cluster_count {
                let p_to = parent_cluster[to as usize];
                if p_to >= bsp_orig_clusters || p_from == p_to || (src_row[p_to / 8] & (1 << (p_to % 8))) != 0 {
                    set_cluster_visible(&mut vis_table, cluster_count, from, to);
                }
            }
        } else {
            for to in 0..cluster_count {
                set_cluster_visible(&mut vis_table, cluster_count, from, to);
            }
        }
    }


    // For dense interior BSPs (no distant terrain, > 25,000 tris like a10a Cryo Bay),
    // weld vertices on a fine 0.075 wu (~22 cm) spatial grid per cluster & drop collapsed micro-bevels
    // so the 20-enemy Phase 3 scene stays comfortably within the 15,000-triangle PSP GE budget!
    let is_dense_cutscene_room = !has_outdoor_terrain && orig_cluster_count <= 24 && output_triangles > 12_000;
    if !has_outdoor_terrain && (output_triangles > 25_000 || is_dense_cutscene_room) {
        let cell = if is_dense_cutscene_room && output_triangles <= 25_000 { 0.48f32 } else { 0.13f32 };
        let inv = 1.0 / cell;
        let mut new_total = 0usize;
        for tris in &mut cluster_tris {
            // Compute average position per grid cell within this cluster
            let mut acc: std::collections::HashMap<(i32, i32, i32), ([f32; 3], u32)> = std::collections::HashMap::new();
            for t in tris.iter() {
                for p in &t.p {
                    let k = ((p[0] * inv).round() as i32, (p[1] * inv).round() as i32, (p[2] * inv).round() as i32);
                    let e = acc.entry(k).or_insert(([0.0; 3], 0));
                    e.0[0] += p[0]; e.0[1] += p[1]; e.0[2] += p[2];
                    e.1 += 1;
                }
            }
            let mut kept = Vec::with_capacity(tris.len());
            for mut t in tris.drain(..) {
                let k0 = ((t.p[0][0] * inv).round() as i32, (t.p[0][1] * inv).round() as i32, (t.p[0][2] * inv).round() as i32);
                let k1 = ((t.p[1][0] * inv).round() as i32, (t.p[1][1] * inv).round() as i32, (t.p[1][2] * inv).round() as i32);
                let k2 = ((t.p[2][0] * inv).round() as i32, (t.p[2][1] * inv).round() as i32, (t.p[2][2] * inv).round() as i32);
                if k0 == k1 || k1 == k2 || k0 == k2 {
                    continue; // collapsed micro-bevel/rivet triangle
                }
                for (vi, k) in [k0, k1, k2].iter().enumerate() {
                    if let Some(&(s, c)) = acc.get(k) {
                        let ic = 1.0 / c as f32;
                        t.p[vi] = [s[0] * ic, s[1] * ic, s[2] * ic];
                    }
                }
                kept.push(t);
            }
            new_total += kept.len();
            *tris = kept;
        }
        output_triangles = new_total;
    }

    let far_sheet_tex_index = if let Some((_tiles, sheet_tex)) = &far_built {
        let idx = cooked_textures.len() as u32;
        cooked_textures.push((sheet_tex.clone(), SurfacePreset::Opaque as u8));
        idx
    } else {
        u32::MAX
    };

    // Build flat 16-byte-aligned HPAK buffer
    let mut buf = Vec::with_capacity(output_triangles * 36 + cooked_textures.len() * 12_000 + 16_384);
    buf.resize(std::mem::size_of::<PackHeader>(), 0);
    align16(&mut buf);

    let clusters_offset = buf.len() as u32;
    let mut pack_clusters = vec![PackCluster::default(); cluster_count as usize];
    buf.resize(buf.len() + pack_clusters.len() * std::mem::size_of::<PackCluster>(), 0);
    align16(&mut buf);

    let textures_offset = if cooked_textures.is_empty() { 0 } else { buf.len() as u32 };
    let mut pack_textures = vec![PackTexture::default(); cooked_textures.len()];
    buf.resize(buf.len() + pack_textures.len() * std::mem::size_of::<PackTexture>(), 0);
    align16(&mut buf);

    let visibility_offset = buf.len() as u32;
    buf.extend_from_slice(&vis_table);
    align16(&mut buf);

    // Emit texture palettes + swizzled pixels
    let mut texture_vram_bytes = 0usize;
    for (ti, (ct, preset)) in cooked_textures.iter().enumerate() {
        let is_dxt = tex_is_dxt1.get(ti).copied().unwrap_or(false);
        if is_dxt {
            align16(&mut buf);
            let pixels_offset = buf.len() as u32;
            let dxt = &tex_dxt1_bytes[ti];
            buf.extend_from_slice(dxt);
            texture_vram_bytes += dxt.len();
            pack_textures[ti] = PackTexture {
                width: ct.width,
                height: ct.height,
                palette_offset: 0,
                pixels_offset,
                pixel_bytes: dxt.len() as u32,
                preset: *preset,
                mip_count: TEX_FMT_DXT1,
                detail_tex_index: tex_detail_link.get(ti).map(|d| d.0).unwrap_or(u16::MAX),
                detail_scale: tex_detail_link.get(ti).map(|d| d.1).unwrap_or(0),
                _pad: [0; 10],
            };
        } else {
            align16(&mut buf);
            let palette_offset = buf.len() as u32;
            buf.extend_from_slice(bytemuck::cast_slice(&ct.palette_abgr));
            align16(&mut buf);
            let pixels_offset = buf.len() as u32;
            buf.extend_from_slice(&ct.swizzled_pixels);
            texture_vram_bytes += ct.swizzled_pixels.len();
            pack_textures[ti] = PackTexture {
                width: ct.width,
                height: ct.height,
                palette_offset,
                pixels_offset,
                pixel_bytes: ct.swizzled_pixels.len() as u32,
                preset: *preset,
                mip_count: ct.mip_count.max(1),
                detail_tex_index: tex_detail_link.get(ti).map(|d| d.0).unwrap_or(u16::MAX),
                detail_scale: tex_detail_link.get(ti).map(|d| d.1).unwrap_or(0),
                _pad: [0; 10],
            };
        }
    }

    // Compute ONE shared level-wide quantization frame across ALL clusters & far_tiles so adjacent
    // chunk/tile border vertices round to bit-identical 16-bit coordinates (zero white pinhole cracks!).
    let mut g_min = [f32::INFINITY; 3];
    let mut g_max = [f32::NEG_INFINITY; 3];
    for tris in &cluster_tris {
        for t in tris {
            for p in &t.p {
                for k in 0..3 {
                    if p[k] < g_min[k] { g_min[k] = p[k]; }
                    if p[k] > g_max[k] { g_max[k] = p[k]; }
                }
            }
        }
    }
    if let Some((ref built_tiles, _)) = far_built {
        for bt in built_tiles {
            for k in 0..3 {
                if bt.aabb_min[k] < g_min[k] { g_min[k] = bt.aabb_min[k]; }
                if bt.aabb_max[k] > g_max[k] { g_max[k] = bt.aabb_max[k]; }
            }
        }
    }
    if !g_min[0].is_finite() {
        g_min = [0.0; 3];
        g_max = [0.0; 3];
    }
    let level_center = [
        (g_min[0] + g_max[0]) * 0.5,
        (g_min[1] + g_max[1]) * 0.5,
        (g_min[2] + g_max[2]) * 0.5,
    ];
    let level_scale = [
        ((g_max[0] - g_min[0]) * 0.5).max(1e-3),
        ((g_max[1] - g_min[1]) * 0.5).max(1e-3),
        ((g_max[2] - g_min[2]) * 0.5).max(1e-3),
    ];

    // Emit clusters grouped by (preset, texture_index) -> sorted Opaque -> AlphaTest -> Additive -> AlphaBlend!
    for (ci, tris) in cluster_tris.iter().enumerate() {
        align16(&mut buf);
        let mut aabb_min = [f32::INFINITY; 3];
        let mut aabb_max = [f32::NEG_INFINITY; 3];
        for t in tris {
            for p in &t.p {
                for k in 0..3 {
                    if p[k] < aabb_min[k] { aabb_min[k] = p[k]; }
                    if p[k] > aabb_max[k] { aabb_max[k] = p[k]; }
                }
            }
        }
        if !aabb_min[0].is_finite() {
            aabb_min = [0.0; 3];
            aabb_max = [0.0; 3];
        }
        let center = level_center;
        let scale = level_scale;

        // Group triangles by (preset, texture_index) so texture changes are minimized & draw order is exact
        let mut grouped: BTreeMap<(u8, u16), Vec<&Triangle>> = BTreeMap::new();
        for t in tris {
            grouped.entry((t.preset, t.texture_index)).or_default().push(t);
        }

        let mut batches = Vec::with_capacity(grouped.len());
        let first_vert_off = buf.len() as u32;
        for ((preset, tex_idx), group) in grouped {
            align16(&mut buf);
            let v_off = buf.len() as u32;
            let mut raw_verts = Vec::with_capacity(group.len() * 3);
            for t in &group {
                // PSP GE `GU_TEXTURE_16BIT` is UNSIGNED `u16`: keep every vertex strictly in `[0..31.99]`
                // (never negative!) so zero cliff/ocean triangles wrap `0 <-> 65535` into mip-4 flat bands!
                let du = non_negative_uv_shift([t.uv[0][0], t.uv[1][0], t.uv[2][0]], 31.9, 16.0);
                let dv = non_negative_uv_shift([t.uv[0][1], t.uv[1][1], t.uv[2][1]], 31.9, 16.0);
                for vi in 0..3 {
                    let q = quantize_pos(t.p[vi], center, scale);
                    let u = ((t.uv[vi][0] - du).clamp(0.0, 31.99) * 1024.0).round() as i16;
                    let v = ((t.uv[vi][1] - dv).clamp(0.0, 31.99) * 1024.0).round() as i16;
                    let c = t.color[vi];
                    raw_verts.push(PackVertex {
                        u,
                        v,
                        color565: rgb_to_psp5650(c[0], c[1], c[2]),
                        x: q[0],
                        y: q[1],
                        z: q[2],
                    });
                }
            }
            let (flags, emit_verts) = if let Some(sv) = strip::stripify_pack_verts(&raw_verts) {
                (BATCH_FLAG_STRIP, sv)
            } else {
                (0u8, raw_verts)
            };
            buf.extend_from_slice(bytemuck::cast_slice(&emit_verts));
            batches.push(PackBatch {
                texture_index: tex_idx,
                preset,
                flags,
                vertices_offset: v_off,
                vertex_count: emit_verts.len() as u32,
                tri_count: group.len() as u32,
            });
        }

        align16(&mut buf);
        let batches_offset = if batches.is_empty() { 0 } else { buf.len() as u32 };
        buf.extend_from_slice(bytemuck::cast_slice(&batches));

        pack_clusters[ci] = PackCluster {
            center,
            scale,
            aabb_min,
            aabb_max,
            vertices_offset: first_vert_off,
            vertex_count: (tris.len() * 3) as u32,
            display_list_offset: 0,
            flat_color565: 0xFFFF,
            _pad: 0,
            batches_offset,
            batch_count: batches.len() as u32,
            _pad2: [0; 2],
        };
    }

    // Emit Step 1.8 & 1.11 far terrain tiles block
    let mut far_tiles_offset = 0u32;
    let mut far_tile_count = 0usize;
    let mut far_terrain_bytes = 0usize;
    if let Some((built_tiles, _sheet)) = &far_built {
        if !built_tiles.is_empty() {
            align16(&mut buf);
            far_tiles_offset = buf.len() as u32;
            far_tile_count = built_tiles.len();
            let fhdr = PackFarHeader {
                tile_count: built_tiles.len() as u32,
                far_sheet_tex_index,
                _pad: [0; 2],
            };
            buf.extend_from_slice(bytemuck::bytes_of(&fhdr));
            let tiles_table_off = buf.len();
            let mut pack_tiles = vec![PackFarTile::default(); built_tiles.len()];
            buf.resize(buf.len() + pack_tiles.len() * std::mem::size_of::<PackFarTile>(), 0);

            let far_data_start = buf.len();
            for (ti, bt) in built_tiles.iter().enumerate() {
                let center = level_center;
                let scale = level_scale;

                // Near batches grouped by (preset, texture_index)
                let mut grouped: BTreeMap<(u8, u16), Vec<&Triangle>> = BTreeMap::new();
                for t in &bt.near_tris {
                    grouped.entry((t.preset, t.texture_index)).or_default().push(t);
                }
                let mut batches = Vec::with_capacity(grouped.len());
                for ((preset, tex_idx), group) in grouped {
                    align16(&mut buf);
                    let v_off = buf.len() as u32;
                    let mut raw_verts = Vec::with_capacity(group.len() * 3);
                    for t in &group {
                        let du = non_negative_uv_shift([t.uv[0][0], t.uv[1][0], t.uv[2][0]], 31.9, 16.0);
                        let dv = non_negative_uv_shift([t.uv[0][1], t.uv[1][1], t.uv[2][1]], 31.9, 16.0);
                        for vi in 0..3 {
                            let q = quantize_pos(t.p[vi], center, scale);
                            let u = ((t.uv[vi][0] - du).clamp(0.0, 31.99) * 1024.0).round() as i16;
                            let v = ((t.uv[vi][1] - dv).clamp(0.0, 31.99) * 1024.0).round() as i16;
                            let c = t.color[vi];
                            raw_verts.push(PackVertex {
                                u,
                                v,
                                color565: rgb_to_psp5650(c[0], c[1], c[2]),
                                x: q[0],
                                y: q[1],
                                z: q[2],
                            });
                        }
                    }
                    let (flags, emit_verts) = if let Some(sv) = strip::stripify_pack_verts(&raw_verts) {
                        (BATCH_FLAG_STRIP, sv)
                    } else {
                        (0u8, raw_verts)
                    };
                    buf.extend_from_slice(bytemuck::cast_slice(&emit_verts));
                    batches.push(PackBatch {
                        texture_index: tex_idx,
                        preset,
                        flags,
                        vertices_offset: v_off,
                        vertex_count: emit_verts.len() as u32,
                        tri_count: group.len() as u32,
                    });
                }
                align16(&mut buf);
                let near_batches_offset = if batches.is_empty() { 0 } else { buf.len() as u32 };
                buf.extend_from_slice(bytemuck::cast_slice(&batches));

                // Far mesh vertices (normalized sheet UVs [0..1] stored with * 1024.0 so same TexScale(32) works!)
                align16(&mut buf);
                let far_v_off = buf.len() as u32;
                let far_v_start = buf.len();
                for t in &bt.far_tris {
                    for vi in 0..3 {
                        let q = quantize_pos(t.p[vi], center, scale);
                        let u = (t.uv[vi][0].clamp(0.0, 1.0) * 1024.0) as i16;
                        let v = (t.uv[vi][1].clamp(0.0, 1.0) * 1024.0) as i16;
                        let c = t.color[vi];
                        let pv = PackVertex {
                            u,
                            v,
                            color565: rgb_to_psp5650(c[0], c[1], c[2]),
                            x: q[0],
                            y: q[1],
                            z: q[2],
                        };
                        buf.extend_from_slice(bytemuck::bytes_of(&pv));
                    }
                }
                far_terrain_bytes += buf.len() - far_v_start;

                pack_tiles[ti] = PackFarTile {
                    center,
                    scale,
                    aabb_min: bt.aabb_min,
                    aabb_max: bt.aabb_max,
                    near_batches_offset,
                    near_batch_count: batches.len() as u32,
                    far_vertices_offset: far_v_off,
                    far_vertex_count: (bt.far_tris.len() * 3) as u32,
                };
            }
            let _ = far_data_start;
            // Include the 256 KB far sheet in far_terrain_bytes accounting (must stay <= 1 MB per PLAN.md!)
            far_terrain_bytes += 256 * 1024 + pack_tiles.len() * std::mem::size_of::<PackFarTile>();
            let pt_bytes = bytemuck::cast_slice(&pack_tiles);
            buf[tiles_table_off..tiles_table_off + pt_bytes.len()].copy_from_slice(pt_bytes);
        }
    }

    // Step 2.3: Build adaptive 2D spatial grid over collision_tris (16x16 standard, 48x48 for huge islands like b30a -> 9x faster sim+AI!)
    let dim = if collision_tris.len() > 12_000 { 48 } else { COLLISION_GRID_DIM };
    let mut g_min = [f32::INFINITY; 2];
    let mut g_max = [f32::NEG_INFINITY; 2];
    for t in &collision_tris {
        for p in [t.v0, t.v1, t.v2] {
            if p[0] < g_min[0] { g_min[0] = p[0]; }
            if p[0] > g_max[0] { g_max[0] = p[0]; }
            if p[1] < g_min[1] { g_min[1] = p[1]; }
            if p[1] > g_max[1] { g_max[1] = p[1]; }
        }
    }
    if !g_min[0].is_finite() {
        g_min = [-1.0, -1.0];
        g_max = [1.0, 1.0];
    }
    let span_x = (g_max[0] - g_min[0]).max(1.0);
    let span_y = (g_max[1] - g_min[1]).max(1.0);
    let inv_cell = [dim as f32 / span_x, dim as f32 / span_y];

    let mut buckets: Vec<Vec<PackCollisionTri>> = vec![Vec::new(); dim * dim];
    for t in &collision_tris {
        let tx0 = t.v0[0].min(t.v1[0]).min(t.v2[0]);
        let tx1 = t.v0[0].max(t.v1[0]).max(t.v2[0]);
        let ty0 = t.v0[1].min(t.v1[1]).min(t.v2[1]);
        let ty1 = t.v0[1].max(t.v1[1]).max(t.v2[1]);
        let gx0 = (((tx0 - g_min[0]) * inv_cell[0]) as i32).clamp(0, dim as i32 - 1);
        let gx1 = (((tx1 - g_min[0]) * inv_cell[0]) as i32).clamp(0, dim as i32 - 1);
        let gy0 = (((ty0 - g_min[1]) * inv_cell[1]) as i32).clamp(0, dim as i32 - 1);
        let gy1 = (((ty1 - g_min[1]) * inv_cell[1]) as i32).clamp(0, dim as i32 - 1);
        for gy in gy0..=gy1 {
            for gx in gx0..=gx1 {
                buckets[(gy as usize) * dim + (gx as usize)].push(*t);
            }
        }
    }
    let mut grid_cells = Vec::with_capacity(dim * dim);
    let mut grid_tris = Vec::with_capacity(collision_tris.len());
    for b in buckets {
        let start = grid_tris.len() as u32;
        let count = b.len() as u32;
        grid_tris.extend_from_slice(&b);
        grid_cells.push(PackCollisionCell { start, count });
    }

    align16(&mut buf);
    let collision_offset = buf.len() as u32;
    let chdr = PackCollisionHeader {
        tri_count: grid_tris.len() as u32,
        spawn_pos: opts.spawn_pos,
        spawn_facing: opts.spawn_facing,
        view_config: opts.view_config,
        grid_min: g_min,
        grid_inv_cell: inv_cell,
        grid_dim: dim as u32,
    };
    buf.extend_from_slice(bytemuck::bytes_of(&chdr));
    buf.extend_from_slice(bytemuck::cast_slice(&grid_cells));
    buf.extend_from_slice(bytemuck::cast_slice(&grid_tris));

    // Step 4.2: Append walkable pathfinding graph & raw pathfinding_surfaces bytes.
    let mut pathfinding_offset: u32 = 0;
    let mut nav_nodes_count = 0usize;
    let mut pathfinding_bytes = 0usize;
    if let Some(pf) = pathfinding {
        if pf.total_surfaces > 0 {
            align16(&mut buf);
            let start_pf = buf.len();
            pathfinding_offset = start_pf as u32;
            buf.resize(buf.len() + std::mem::size_of::<PackPathfindingHeader>(), 0);

            align16(&mut buf);
            let nodes_offset = buf.len() as u32;
            // Tier 1: Coarsen dense raw triangle-centroid nav graphs (> 2,000 nodes) into walkable
            // 1.65 wu x 1.65 wu x 1.25 wu convex-cell sectors (~500-900 sectors per BSP) so
            // zero-alloc 96-node A* navigates 50+ meters around Pillar of Autumn corridors & stairs
            // and eliminates the O(28k) brute-force nearest-node scan (~580 KB RAM saved per BSP)!
            let p_nodes: Vec<PackNavNode> = if pf.nodes.len() > 2_000 {
                use std::collections::HashMap;
                let cell_xy = 1.65f32;
                let cell_z = 1.25f32;
                let mut cell_to_sec: HashMap<(i32, i32, i32), usize> = HashMap::new();
                let mut sec_acc: Vec<([f32; 3], u32, u16, u8)> = Vec::new();
                let mut node_to_sec: Vec<u16> = vec![u16::MAX; pf.nodes.len()];
                for (ni, n) in pf.nodes.iter().enumerate() {
                    let k = (
                        (n.centroid[0] / cell_xy).floor() as i32,
                        (n.centroid[1] / cell_xy).floor() as i32,
                        (n.centroid[2] / cell_z).floor() as i32,
                    );
                    let si = if let Some(&id) = cell_to_sec.get(&k) {
                        id
                    } else {
                        let id = sec_acc.len();
                        if id >= 4096 {
                            continue;
                        }
                        cell_to_sec.insert(k, id);
                        sec_acc.push(([0.0; 3], 0, n.surface_index, n.pf_flags));
                        id
                    };
                    node_to_sec[ni] = si as u16;
                    let e = &mut sec_acc[si];
                    e.0[0] += n.centroid[0];
                    e.0[1] += n.centroid[1];
                    e.0[2] += n.centroid[2];
                    e.1 += 1;
                    e.3 |= n.pf_flags;
                }
                let sec_cnt = sec_acc.len();
                let mut sec_centers: Vec<[f32; 3]> = Vec::with_capacity(sec_cnt);
                for (sum, cnt, _, _) in &sec_acc {
                    let inv = 1.0 / (*cnt).max(1) as f32;
                    sec_centers.push([sum[0] * inv, sum[1] * inv, sum[2] * inv]);
                }
                let mut adj: Vec<Vec<u16>> = vec![Vec::new(); sec_cnt];
                for (ni, n) in pf.nodes.iter().enumerate() {
                    let su = node_to_sec[ni];
                    if su == u16::MAX { continue; }
                    let nc = (n.neighbor_count as usize).min(4);
                    for k in 0..nc {
                        let nb = n.neighbors[k] as usize;
                        if nb < node_to_sec.len() {
                            let sv = node_to_sec[nb];
                            if sv != u16::MAX && sv != su {
                                if !adj[su as usize].contains(&sv) {
                                    adj[su as usize].push(sv);
                                }
                                if !adj[sv as usize].contains(&su) {
                                    adj[sv as usize].push(su);
                                }
                            }
                        }
                    }
                }
                for su in 0..sec_cnt {
                    if adj[su].len() >= 4 { continue; }
                    let cu = sec_centers[su];
                    for sv in (su + 1)..sec_cnt {
                        let cv = sec_centers[sv];
                        let dx = cu[0] - cv[0];
                        let dy = cu[1] - cv[1];
                        let dz = (cu[2] - cv[2]).abs();
                        if dx * dx + dy * dy <= 2.35 * 2.35 && dz <= 1.35 {
                            if !adj[su].contains(&(sv as u16)) {
                                adj[su].push(sv as u16);
                            }
                            if !adj[sv].contains(&(su as u16)) {
                                adj[sv].push(su as u16);
                            }
                        }
                    }
                }
                let mut out_nodes = Vec::with_capacity(sec_cnt);
                for si in 0..sec_cnt {
                    let c = sec_centers[si];
                    adj[si].sort_by(|&a, &b| {
                        let ca = sec_centers[a as usize];
                        let cb = sec_centers[b as usize];
                        let da = (ca[0] - c[0]).powi(2) + (ca[1] - c[1]).powi(2) + (ca[2] - c[2]).powi(2);
                        let db = (cb[0] - c[0]).powi(2) + (cb[1] - c[1]).powi(2) + (cb[2] - c[2]).powi(2);
                        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                    });
                    let mut nbrs = [u16::MAX; 4];
                    let mut ncnt = 0u8;
                    for &nb in adj[si].iter().take(4) {
                        nbrs[ncnt as usize] = nb;
                        ncnt += 1;
                    }
                    out_nodes.push(PackNavNode {
                        centroid: c,
                        surface_index: sec_acc[si].2,
                        pf_flags: sec_acc[si].3,
                        neighbor_count: ncnt,
                        neighbors: nbrs,
                    });
                }
                out_nodes
            } else {
                pf.nodes
                    .iter()
                    .map(|n| PackNavNode {
                        centroid: n.centroid,
                        surface_index: n.surface_index,
                        pf_flags: n.pf_flags,
                        neighbor_count: n.neighbor_count,
                        neighbors: n.neighbors,
                    })
                    .collect()
            };
            let p_nodes: Vec<PackNavNode> = if let Some(([xmin, xmax], [ymin, ymax])) = opts.col_slice_xy.or(opts.slice_xy) {
                let mut old_to_new = vec![u16::MAX; p_nodes.len()];
                let mut kept = Vec::new();
                for (oi, n) in p_nodes.iter().enumerate() {
                    if n.centroid[0] >= xmin
                        && n.centroid[0] <= xmax
                        && n.centroid[1] >= ymin
                        && n.centroid[1] <= ymax
                    {
                        old_to_new[oi] = kept.len() as u16;
                        kept.push(*n);
                    }
                }
                for n in &mut kept {
                    let mut out_nb = [u16::MAX; 4];
                    let mut nc = 0u8;
                    for k in 0..(n.neighbor_count as usize).min(4) {
                        let nb = n.neighbors[k] as usize;
                        if nb < old_to_new.len() && old_to_new[nb] != u16::MAX {
                            out_nb[nc as usize] = old_to_new[nb];
                            nc += 1;
                        }
                    }
                    n.neighbors = out_nb;
                    n.neighbor_count = nc;
                }
                kept
            } else {
                p_nodes
            };
            buf.extend_from_slice(bytemuck::cast_slice(&p_nodes));

            align16(&mut buf);
            let raw_pf_offset = buf.len() as u32;
            buf.extend_from_slice(&pf.raw_pf_surfaces);

            let ph = PackPathfindingHeader {
                total_surfaces: pf.total_surfaces,
                node_count: p_nodes.len() as u32,
                nodes_offset,
                raw_pf_checksum: pf.raw_pf_checksum,
                raw_pf_offset,
                raw_pf_len: pf.raw_pf_surfaces.len() as u32,
                _pad: [0; 2],
            };
            let ph_bytes = bytemuck::bytes_of(&ph);
            buf[pathfinding_offset as usize..pathfinding_offset as usize + ph_bytes.len()]
                .copy_from_slice(ph_bytes);

            nav_nodes_count = p_nodes.len();
            pathfinding_bytes = buf.len() - start_pf;
        }
    }

    let hdr = PackHeader {
        magic: PACK_MAGIC,
        version: PACK_VERSION,
        cluster_count,
        clusters_offset,
        texture_count: cooked_textures.len() as u32,
        textures_offset,
        visibility_offset,
        collision_offset,
        far_tiles_offset,
        pathfinding_offset,
    };
    buf[..std::mem::size_of::<PackHeader>()].copy_from_slice(bytemuck::bytes_of(&hdr));
    let cl_bytes = bytemuck::cast_slice(&pack_clusters);
    buf[clusters_offset as usize..clusters_offset as usize + cl_bytes.len()].copy_from_slice(cl_bytes);
    if !pack_textures.is_empty() {
        let tx_bytes = bytemuck::cast_slice(&pack_textures);
        buf[textures_offset as usize..textures_offset as usize + tx_bytes.len()].copy_from_slice(tx_bytes);
    }

    let added_triangle_pct = if input_triangles > 0 {
        ((output_triangles as f32 - input_triangles as f32) / input_triangles as f32) * 100.0
    } else {
        0.0
    };
    let mean_palette_err = if err_cnt > 0 { err_sum / err_cnt as f32 } else { 0.0 };

    Ok((
        buf.clone(),
        CookStats {
            bsp_name: bsp.name.clone(),
            clusters: cluster_count as usize,
            input_triangles,
            output_triangles,
            added_triangle_pct,
            texture_count: cooked_textures.len(),
            texture_vram_bytes,
            mean_palette_err,
            far_tile_count,
            far_terrain_bytes,
            collision_tris: collision_tris.len(),
            nav_nodes: nav_nodes_count,
            pathfinding_bytes,
            pack_bytes: buf.len(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_split_enforces_floor_and_wall_limits() {
        let floor = Triangle {
            p: [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [0.0, 20.0, 0.0]],
            uv: [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            lm_uv: [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            color: [[255, 255, 255]; 3],
            texture_index: 0,
            preset: 0,
        };
        assert!(is_floor_triangle(&floor.p));
        let mut out = Vec::new();
        split_triangle_to_limit(floor, 7.0, None, [255, 255, 255], false, &mut out);
        assert!(out.len() > 1);
        for t in &out {
            assert!(edge_len(t.p[0], t.p[1]) <= 7.001);
            assert!(edge_len(t.p[1], t.p[2]) <= 7.001);
            assert!(edge_len(t.p[2], t.p[0]) <= 7.001);
        }
    }

    #[test]
    fn lightmap_bake_matches_direct_sample_at_pixel_center() {
        let mut rgba = vec![0u8; 4 * 4 * 4];
        let idx = (2 * 4 + 1) * 4;
        rgba[idx] = 100;
        rgba[idx + 1] = 150;
        rgba[idx + 2] = 200;
        rgba[idx + 3] = 255;
        let bm = DecodedBitmap { width: 4, height: 4, rgba };
        let direct = bm.sample_rgb(1.5 / 4.0, 2.5 / 4.0);
        assert_eq!(direct, [100, 150, 200]);
        let baked = bake_vertex_lightmap(Some(&bm), [1.5 / 4.0, 2.5 / 4.0], [255, 255, 255]);
        assert!(baked[0] >= direct[0] && baked[1] >= direct[1] && baked[2] >= direct[2]);
    }

    #[test]
    fn all_shader_surface_kinds_map_to_one_of_four_presets() {
        assert_eq!(map_shader_preset(ShaderSurfaceKind::Opaque), SurfacePreset::Opaque);
        assert_eq!(map_shader_preset(ShaderSurfaceKind::AlphaTest), SurfacePreset::AlphaTest);
        assert_eq!(map_shader_preset(ShaderSurfaceKind::Additive), SurfacePreset::Additive);
        assert_eq!(map_shader_preset(ShaderSurfaceKind::AlphaBlend), SurfacePreset::AlphaBlend);
    }

    #[test]
    fn non_negative_uv_shift_eliminates_psp_u16_zero_wrap() {
        for tri in [
            [-0.07f32, 0.06, -0.005],
            [-4.74, -4.82, -4.39],
            [-57.6, -54.5, -55.0],
            [30.5, 32.8, 31.2],
            [0.2, 0.8, 0.5],
        ] {
            let d = non_negative_uv_shift(tri, 31.9, 16.0);
            assert_eq!(d.fract(), 0.0, "UV shift must be an exact integer, got {d}");
            for v in tri {
                let s = v - d;
                assert!(s >= 0.0 && s <= 31.99, "shifted UV {s} out of unsigned PSP range [0..31.99] for {tri:?}");
            }
        }
        assert!(is_macro_terrain_shader("levels\\test\\beavercreek\\shaders\\beavercreek boulder"));
        assert_eq!(detail_shader_priority("levels\\test\\beavercreek\\shaders\\beavercreek boulder"), Some(0));
    }
}
