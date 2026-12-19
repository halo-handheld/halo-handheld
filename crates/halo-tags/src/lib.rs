//! Xbox Halo CE (version 5) `.map` file reader and `sbsp` level section extractor (Steps 1.1–1.2).
pub mod ai;
pub mod anim;
pub mod audio;
pub mod bitmap;
pub mod font;
pub mod gameplay;
pub mod model;
pub mod script;
pub mod sha256;

use bitmap::{decode_xbox_bitmap, DecodedBitmap};

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

pub const MAP_HEADER_SIZE: usize = 2048;
pub const MAP_MAGIC_HEAD: [u8; 4] = *b"daeh";
pub const MAP_MAGIC_FOOT: [u8; 4] = *b"toof";
pub const XBOX_VERSION: u32 = 5;
pub const XBOX_INDEX_HEADER_SIZE: usize = 36;
pub const XBOX_TAG_ENTRY_SIZE: usize = 32;

#[derive(Clone, Debug)]
pub struct MapHeader {
    pub version: u32,
    pub decompressed_len: u32,
    pub tag_index_offset: u32,
    pub tag_metadata_size: u32,
    pub name: String,
    pub build: String,
    pub map_type: u32,
}

#[derive(Clone, Debug)]
pub struct TagEntry {
    pub class: [u8; 4],
    pub id: u32,
    pub path: String,
    pub data_va: u32,
}

impl TagEntry {
    pub fn class_str(&self) -> String {
        // On-disk fourcc is reversed little-endian (e.g. "rncs" -> "scnr").
        let rev = [self.class[3], self.class[2], self.class[1], self.class[0]];
        String::from_utf8_lossy(&rev).into_owned()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BspVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub lm_uv: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderSurfaceKind {
    Opaque,
    AlphaTest,
    Additive,
    AlphaBlend,
}

#[derive(Clone, Debug)]
pub struct BspShaderTexture {
    pub shader_class: String,
    pub shader_path: String,
    pub surface_kind: ShaderSurfaceKind,
    pub bitmap: Option<DecodedBitmap>,
    /// Optional real Halo CE `senv` detail map (`detail grass`, `detail cliff rock`, `detail sand`) for PSP 2x detail pass.
    pub detail_bitmap: Option<DecodedBitmap>,
    /// Retail `senv` detail UV multiplier (0.0 if none).
    pub detail_scale: f32,
}

#[derive(Clone, Debug)]
pub struct BspMaterial {
    pub shader_class: String,
    pub shader_path: String,
    pub texture_index: Option<usize>,
    pub surface_kind: ShaderSurfaceKind,
    pub lightmap_index: i16,
    pub surface_start: u32,
    pub surface_count: u32,
    pub vertices: Vec<BspVertex>,
}

#[derive(Clone, Debug)]
pub struct BspCluster {
    pub index: u32,
    pub surface_indices: Vec<u32>,
    pub portal_indices: Vec<u16>,
}

#[derive(Clone, Debug)]
pub struct BspSection {
    pub index: usize,
    pub name: String,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    pub ground_area: f32,
    pub surfaces: Vec<[u16; 3]>,
    pub materials: Vec<BspMaterial>,
    pub clusters: Vec<BspCluster>,
    pub portal_count: usize,
    /// Raw PVS visibility bytes from `sbsp.cluster_data` (padded row bytes per cluster).
    pub cluster_pvs: Vec<u8>,
    /// Decoded Xbox lightmap bitmap pages (indexed by `BspMaterial::lightmap_index`).
    pub lightmap_bitmaps: Vec<DecodedBitmap>,
    /// Deduplicated decoded diffuse textures for shaders used in this BSP.
    pub shader_textures: Vec<BspShaderTexture>,
}

pub struct HaloMap {
    pub header: MapHeader,
    pub data: Vec<u8>,
    pub scenario_tag_id: u32,
    pub magic_delta: u32,
    pub tags: Vec<TagEntry>,
}

fn read_u16(buf: &[u8], off: usize) -> Result<u16, String> {
    let b: [u8; 2] = buf
        .get(off..off + 2)
        .ok_or_else(|| format!("EOF reading u16 at 0x{:x}", off))?
        .try_into()
        .unwrap();
    Ok(u16::from_le_bytes(b))
}

fn read_i16(buf: &[u8], off: usize) -> Result<i16, String> {
    Ok(read_u16(buf, off)? as i16)
}

fn read_u32(buf: &[u8], off: usize) -> Result<u32, String> {
    let b: [u8; 4] = buf
        .get(off..off + 4)
        .ok_or_else(|| format!("EOF reading u32 at 0x{:x}", off))?
        .try_into()
        .unwrap();
    Ok(u32::from_le_bytes(b))
}

fn read_f32(buf: &[u8], off: usize) -> Result<f32, String> {
    Ok(f32::from_bits(read_u32(buf, off)?))
}

fn read_cstr(buf: &[u8], off: usize) -> Result<String, String> {
    if off >= buf.len() {
        return Err(format!("string offset 0x{:x} out of bounds", off));
    }
    let slice = &buf[off..];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    Ok(String::from_utf8_lossy(&slice[..end]).into_owned())
}

impl HaloMap {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, String> {
        let raw = fs::read(path.as_ref()).map_err(|e| format!("failed to read map: {}", e))?;
        Self::from_bytes(&raw)
    }

    pub fn from_bytes(raw: &[u8]) -> Result<Self, String> {
        if raw.len() < MAP_HEADER_SIZE {
            return Err("file smaller than 2048-byte Halo map header".into());
        }
        if raw[0..4] != MAP_MAGIC_HEAD {
            return Err(format!("bad map header magic: {:?}", &raw[0..4]));
        }
        if raw[2044..2048] != MAP_MAGIC_FOOT {
            return Err(format!("bad map header footer: {:?}", &raw[2044..2048]));
        }
        let version = read_u32(raw, 4)?;
        if version != XBOX_VERSION {
            return Err(format!("unsupported map version {} (expected Xbox v5)", version));
        }
        let decompressed_len = read_u32(raw, 8)?;
        let tag_index_offset = read_u32(raw, 16)?;
        let tag_metadata_size = read_u32(raw, 20)?;
        let name = read_cstr(&raw[32..64], 0)?;
        let build = read_cstr(&raw[64..96], 0)?;
        let map_type = read_u32(raw, 96)?;

        let header = MapHeader {
            version,
            decompressed_len,
            tag_index_offset,
            tag_metadata_size,
            name,
            build,
            map_type,
        };

        // Retail Xbox maps are zlib-compressed after the 2048-byte header (magic 0x78 ...).
        let data = if raw.len() < decompressed_len as usize
            && raw.len() > MAP_HEADER_SIZE + 2
            && raw[MAP_HEADER_SIZE] == 0x78
        {
            let body = miniz_oxide::inflate::decompress_to_vec_zlib(&raw[MAP_HEADER_SIZE..])
                .map_err(|e| format!("zlib inflate failed: {:?}", e))?;
            let mut full = Vec::with_capacity(MAP_HEADER_SIZE + body.len());
            full.extend_from_slice(&raw[..MAP_HEADER_SIZE]);
            full.extend_from_slice(&body);
            full
        } else {
            raw.to_vec()
        };

        let idx_off = tag_index_offset as usize;
        let tag_array_va = read_u32(&data, idx_off)?;
        let scenario_tag_id = read_u32(&data, idx_off + 4)?;
        let tag_count = read_u32(&data, idx_off + 12)? as usize;
        let sig = data
            .get(idx_off + 32..idx_off + 36)
            .ok_or("EOF reading tag index signature")?;
        if sig != b"sgat" {
            return Err(format!("bad tag index signature: {:?}", sig));
        }

        let tag_array_off = idx_off + XBOX_INDEX_HEADER_SIZE;
        let magic_delta = tag_array_va.wrapping_sub(tag_array_off as u32);

        let mut tags = Vec::with_capacity(tag_count);
        for i in 0..tag_count {
            let off = tag_array_off + i * XBOX_TAG_ENTRY_SIZE;
            let class: [u8; 4] = data[off..off + 4].try_into().unwrap();
            let id = read_u32(&data, off + 12)?;
            let name_va = read_u32(&data, off + 16)?;
            let data_va = read_u32(&data, off + 20)?;
            let name_off = name_va.wrapping_sub(magic_delta) as usize;
            let path = read_cstr(&data, name_off)?;
            tags.push(TagEntry {
                class,
                id,
                path,
                data_va,
            });
        }

        Ok(Self {
            header,
            data,
            scenario_tag_id,
            magic_delta,
            tags,
        })
    }

    /// SHA-256 hex digest of `<class> <path>\n` across all tags (Step 1.1 verification).
    pub fn tag_list_sha256(&self) -> String {
        let mut buf = String::with_capacity(self.tags.len() * 48);
        for (i, t) in self.tags.iter().enumerate() {
            if i > 0 {
                buf.push('\n');
            }
            buf.push_str(&t.class_str());
            buf.push(' ');
            buf.push_str(&t.path);
        }
        sha256::to_hex(&sha256::sha256(buf.as_bytes()))
    }


    /// Classify a Halo CE shader tag into one of the 4 PSP surface presets (Step 1.13)
    /// and find its primary diffuse `bitm` tag id.
    pub fn classify_shader(&self, shader_class: &str, shader_tag_id: u32) -> (ShaderSurfaceKind, Option<u32>) {
        let Some(tag) = self.tags.iter().find(|t| t.id == shader_tag_id) else {
            return (ShaderSurfaceKind::Opaque, None);
        };
        let off = tag.data_va.wrapping_sub(self.magic_delta) as usize;
        let read_ref_id = |rel: usize| -> Option<u32> {
            let p = off.checked_add(rel)?;
            if self.data.get(p..p + 4)? == b"mtib" {
                let tid = read_u32(&self.data, p + 12).ok()?;
                if tid != 0 && tid != u32::MAX {
                    return Some(tid);
                }
            }
            None
        };
        let tag_path_low = tag.path.to_ascii_lowercase();
        let is_aux_map = |tid: u32| -> bool {
            self.tags
                .iter()
                .find(|t| t.id == tid)
                .map(|t| {
                    let pl = t.path.to_ascii_lowercase();
                    pl.contains("cube map")
                        || pl.contains("cubemap")
                        || pl.contains("noise_mask")
                        || pl.contains("noise mask")
                        || pl.contains("_mask")
                        || pl.ends_with(" mask")
                        || pl.contains(" mask\\")
                        || pl.contains("reflection")
                })
                .unwrap_or(false)
        };
        let read_ref_at = |abs_off: usize| -> Option<u32> {
            if self.data.get(abs_off..abs_off + 4)? == b"mtib" {
                let tid = read_u32(&self.data, abs_off + 12).ok()?;
                if tid != 0 && tid != u32::MAX {
                    return Some(tid);
                }
            }
            None
        };
        match shader_class {
            "senv" => {
                // senv flags at +0x28: bit 0 = alpha_tested; base_map at +0x088, self_illum_map at +0x254
                let flags = read_u16(&self.data, off + 0x28).unwrap_or(0);
                let kind = if (flags & 1) != 0 {
                    ShaderSurfaceKind::AlphaTest
                } else {
                    ShaderSurfaceKind::Opaque
                };
                let tid = read_ref_id(0x088).or_else(|| read_ref_id(0x254));
                (kind, tid)
            }
            "sotr" | "schi" | "scex" => {
                // 1:1 ChupathingyCE shader_transparent_chicago/generic_definition:
                // +0x2A = first_map_type (0=2D, 1..3=cubemap), +0x2C = framebuffer_blend_function
                // (rasterizer_xbox.c:2091: 0=alpha_blend, 1=mult, 2=double_mult, 3=add, 4=rev_sub, 5=min, 6=max, 7=alpha_mult_add)
                let blend = read_u16(&self.data, off + 0x2C).unwrap_or(0);
                let is_glass_name = tag_path_low.contains("glass") || tag_path_low.contains("window");
                let kind = if (3..=6).contains(&blend) || (blend == 7 && !is_glass_name) {
                    ShaderSurfaceKind::Additive
                } else {
                    ShaderSurfaceKind::AlphaBlend
                };
                // Collect diffuse map refs from `maps` reflexive (+0x54) and header scan, skipping reflection cubemaps & noise masks!
                let mut candidates: Vec<u32> = Vec::new();
                if let (Ok(mcnt), Ok(mva)) = (read_u32(&self.data, off + 0x54), read_u32(&self.data, off + 0x58)) {
                    let mcnt = mcnt as usize;
                    if mcnt > 0 && mcnt <= 8 && mva >= self.magic_delta {
                        let mbase = (mva - self.magic_delta) as usize;
                        let mstride = if shader_class == "sotr" { 100usize } else { 220usize };
                        for mi in 0..mcnt {
                            let mo = mbase + mi * mstride;
                            for r in (0..mstride.saturating_sub(15)).step_by(4) {
                                if let Some(tid) = read_ref_at(mo + r) {
                                    candidates.push(tid);
                                }
                            }
                        }
                    }
                }
                for r in (0..0x240).step_by(4) {
                    if let Some(tid) = read_ref_id(r) {
                        candidates.push(tid);
                    }
                }
                let tid = candidates
                    .iter()
                    .copied()
                    .find(|&id| !is_aux_map(id))
                    .or_else(|| candidates.first().copied());
                (kind, tid)
            }
            "sgla" => {
                let tid = read_ref_id(0x158).or_else(|| read_ref_id(0x0AC));
                (ShaderSurfaceKind::AlphaBlend, tid)
            }
            "swat" => {
                // Halo CE `swat` base_map (+0x04C) is often a flat A8 `water mask` (e.g. b30)!
                // Prefer the map's real 2D water ripple/detail bitmap (e.g. `waves water detail`) when
                // base_map is missing or an auxiliary mask, so the ocean has real Bungie wave swells!
                let base = read_ref_id(0x04C);
                let tid = base
                    .filter(|&id| !is_aux_map(id))
                    .or_else(|| {
                        self.tags
                            .iter()
                            .find(|t| {
                                t.class == *b"mtib"
                                    && t.path.to_ascii_lowercase().contains("water detail")
                            })
                            .map(|t| t.id)
                    })
                    .or(base)
                    .or_else(|| read_ref_id(0x09C));
                (ShaderSurfaceKind::AlphaBlend, tid)
            }
            "spla" | "smet" => {
                let tid = (0..0x180).step_by(4).find_map(|r| read_ref_id(r));
                (ShaderSurfaceKind::Additive, tid)
            }
            _ => {
                let tid = (0..0x180).step_by(4).find_map(|r| read_ref_id(r));
                (ShaderSurfaceKind::Opaque, tid)
            }
        }
    }

    pub fn decode_bitmap_sub(&self, bitm_tag_id: u32, sub_index: usize) -> Option<DecodedBitmap> {
        let bm_tag = self.tags.iter().find(|t| t.id == bitm_tag_id)?;
        let bitm_off = bm_tag.data_va.wrapping_sub(self.magic_delta) as usize;
        let bd_cnt = read_u32(&self.data, bitm_off + 0x60).ok()? as usize;
        let bd_va = read_u32(&self.data, bitm_off + 0x64).ok()?;
        if sub_index >= bd_cnt || bd_va == 0 {
            return None;
        }
        let e = bd_va.wrapping_sub(self.magic_delta) as usize + sub_index * 48;
        let w = read_u16(&self.data, e + 4).ok()? as u32;
        let h = read_u16(&self.data, e + 6).ok()? as u32;
        let fmt = read_u16(&self.data, e + 12).ok()?;
        let flags = read_u16(&self.data, e + 14).ok()?;
        let poff = read_u32(&self.data, e + 24).ok()? as usize;
        let psize = read_u32(&self.data, e + 28).ok()? as usize;
        let swizzled = (flags & 0x08) != 0;
        let raw = self.data.get(poff..poff.saturating_add(psize))?;
        decode_xbox_bitmap(raw, w, h, fmt, swizzled)
    }

    pub fn decode_bitmap_by_path(&self, exact_path: &str, sub_index: usize) -> Option<DecodedBitmap> {
        let tag = self
            .tags
            .iter()
            .find(|t| t.class == *b"mtib" && t.path.eq_ignore_ascii_case(exact_path))?;
        self.decode_bitmap_sub(tag.id, sub_index)
    }

    /// 1:1 OpenCE `rasterizer_xbox_environment.c:751-765`: on Xbox Halo CE, `senv` shaders with
    /// `_shader_environment_alpha_tested_bit` (flags & 1) store their alpha cutout mask in `bump_map` (+0x128,
    /// often `fmt=17` `P8_BUMP` where palette entries 249..=255 have alpha=0, e.g. `a30` `trees_filler` / `treesclump_filler`)
    /// while `base_map` (+0x088) is opaque DXT1. Composite `bump_map` alpha onto `base_map` whenever `base_map` has no cutout!
    pub fn apply_senv_bump_alpha(&self, shader_tag_id: u32, base: &mut DecodedBitmap) {
        if base.rgba.chunks_exact(4).any(|px| px[3] < 128) {
            return;
        }
        let Some(sh_tag) = self.tags.iter().find(|t| t.id == shader_tag_id) else { return };
        let sh_off = sh_tag.data_va.wrapping_sub(self.magic_delta) as usize;
        let bump_ref_off = sh_off + 0x128;
        if self.data.get(bump_ref_off..bump_ref_off + 4) != Some(b"mtib") {
            return;
        }
        let Ok(btid) = read_u32(&self.data, bump_ref_off + 12) else { return };
        if btid == 0 || btid == u32::MAX {
            return;
        }
        let Some(bump) = self.decode_first_bitmap(btid) else { return };
        if bump.width == 0 || bump.height == 0 || !bump.rgba.chunks_exact(4).any(|px| px[3] < 128) {
            return;
        }
        let bw = base.width as usize;
        let bh = base.height as usize;
        let mw = bump.width as usize;
        let mh = bump.height as usize;
        for y in 0..bh {
            let my = (y * mh) / bh.max(1);
            for x in 0..bw {
                let mx = (x * mw) / bw.max(1);
                base.rgba[(y * bw + x) * 4 + 3] = bump.rgba[(my * mw + mx) * 4 + 3];
            }
        }
    }

    /// Extract placed scenery entries `(palette_tag_path, pos, ypr)` from `scnr`.
    pub fn extract_scenery_placements(&self) -> Vec<(String, [f32; 3], [f32; 3])> {
        let Some(scnr) = self.tags.iter().find(|t| t.id == self.scenario_tag_id) else {
            return Vec::new();
        };
        let scnr_off = scnr.data_va.wrapping_sub(self.magic_delta) as usize;
        let sc_cnt = read_u32(&self.data, scnr_off + 0x210).unwrap_or(0) as usize;
        let sc_va = read_u32(&self.data, scnr_off + 0x214).unwrap_or(0);
        let sp_cnt = read_u32(&self.data, scnr_off + 0x21C).unwrap_or(0) as usize;
        let sp_va = read_u32(&self.data, scnr_off + 0x220).unwrap_or(0);
        if sc_cnt == 0 || sc_va < self.magic_delta || sp_cnt == 0 || sp_va < self.magic_delta {
            return Vec::new();
        }
        let sp_off = (sp_va - self.magic_delta) as usize;
        let mut pal = Vec::with_capacity(sp_cnt);
        for i in 0..sp_cnt {
            let tid = read_u32(&self.data, sp_off + i * 48 + 12).unwrap_or(0);
            let name = self
                .tags
                .iter()
                .find(|t| t.id == tid)
                .map(|t| t.path.clone())
                .unwrap_or_default();
            pal.push(name);
        }
        let sc_off = (sc_va - self.magic_delta) as usize;
        let mut out = Vec::with_capacity(sc_cnt);
        for i in 0..sc_cnt {
            let eo = sc_off + i * 72;
            if eo + 32 > self.data.len() {
                break;
            }
            let typ = read_u16(&self.data, eo).unwrap_or(0xFFFF) as i16;
            if typ < 0 || (typ as usize) >= pal.len() {
                continue;
            }
            let pos = [
                read_f32(&self.data, eo + 8).unwrap_or(0.0),
                read_f32(&self.data, eo + 12).unwrap_or(0.0),
                read_f32(&self.data, eo + 16).unwrap_or(0.0),
            ];
            let ypr = [
                read_f32(&self.data, eo + 20).unwrap_or(0.0),
                read_f32(&self.data, eo + 24).unwrap_or(0.0),
                read_f32(&self.data, eo + 28).unwrap_or(0.0),
            ];
            out.push((pal[typ as usize].clone(), pos, ypr));
        }
        out
    }

    /// Extract `scnr.cutscene_camera_points` `(name, pos, ypr, fov)` (`+0x4F0`, 104 bytes each).
    pub fn extract_cutscene_cameras(&self) -> Vec<(String, [f32; 3], [f32; 3], f32)> {
        let Some(scnr) = self.tags.iter().find(|t| t.id == self.scenario_tag_id) else {
            return Vec::new();
        };
        let scnr_off = scnr.data_va.wrapping_sub(self.magic_delta) as usize;
        let cnt = read_u32(&self.data, scnr_off + 0x4F0).unwrap_or(0) as usize;
        let va = read_u32(&self.data, scnr_off + 0x4F4).unwrap_or(0);
        if cnt == 0 || va < self.magic_delta {
            return Vec::new();
        }
        let base = (va - self.magic_delta) as usize;
        let mut out = Vec::with_capacity(cnt);
        for i in 0..cnt {
            let eo = base + i * 104;
            if eo + 68 > self.data.len() {
                break;
            }
            let nb = &self.data[eo + 4..eo + 36];
            let end = nb.iter().position(|&b| b == 0).unwrap_or(32);
            let name = String::from_utf8_lossy(&nb[..end]).to_string();
            let pos = [
                read_f32(&self.data, eo + 40).unwrap_or(0.0),
                read_f32(&self.data, eo + 44).unwrap_or(0.0),
                read_f32(&self.data, eo + 48).unwrap_or(0.0),
            ];
            let ypr = [
                read_f32(&self.data, eo + 52).unwrap_or(0.0),
                read_f32(&self.data, eo + 56).unwrap_or(0.0),
                read_f32(&self.data, eo + 60).unwrap_or(0.0),
            ];
            let fov = read_f32(&self.data, eo + 64).unwrap_or(1.222);
            out.push((name, pos, ypr, fov));
        }
        out
    }

    pub fn decode_first_bitmap(&self, bitm_tag_id: u32) -> Option<DecodedBitmap> {
        let bm_tag = self.tags.iter().find(|t| t.id == bitm_tag_id)?;
        let bitm_off = bm_tag.data_va.wrapping_sub(self.magic_delta) as usize;
        let bd_cnt = read_u32(&self.data, bitm_off + 0x60).ok()? as usize;
        let bd_va = read_u32(&self.data, bitm_off + 0x64).ok()?;
        if bd_cnt == 0 || bd_va == 0 {
            return None;
        }
        let e = bd_va.wrapping_sub(self.magic_delta) as usize;
        let w = read_u16(&self.data, e + 4).ok()? as u32;
        let h = read_u16(&self.data, e + 6).ok()? as u32;
        let fmt = read_u16(&self.data, e + 12).ok()?;
        let flags = read_u16(&self.data, e + 14).ok()?;
        let poff = read_u32(&self.data, e + 24).ok()? as usize;
        let psize = read_u32(&self.data, e + 28).ok()? as usize;
        let swizzled = (flags & 0x08) != 0;
        let raw = self.data.get(poff..poff.saturating_add(psize))?;
        decode_xbox_bitmap(raw, w, h, fmt, swizzled)
    }


    // scenario_definitions.h, player_starting_location. Check the entire block
    // before exposing any rows so a truncated map cannot yield a partial pool.
    fn player_locations(&self) -> Result<&[u8], String> {
        let scnr = self.tags.iter().find(|t| t.id == self.scenario_tag_id)
            .ok_or("missing scenario")?;
        let off = scnr.data_va.checked_sub(self.magic_delta).ok_or("invalid scenario VA")? as usize;
        let scenario = self.data.get(off..).ok_or("missing scenario data")?;
        let count = read_u32(scenario, 0x354)? as usize;
        if count == 0 { return Ok(&[]); }
        let start = read_u32(scenario, 0x358)?.checked_sub(self.magic_delta)
            .ok_or("invalid player locations VA")? as usize;
        let len = count.checked_mul(52).ok_or("invalid player location count")?;
        self.data.get(start..).and_then(|data| data.get(..len))
            .ok_or_else(|| "truncated player locations".into())
    }

    /// Campaign uses the first entry regardless of multiplayer game types.
    pub fn player_start(&self) -> Option<([f32; 3], f32)> {
        let row = self.player_locations().ok()?.get(..52)?;
        Some(([read_f32(row, 0).ok()?, read_f32(row, 4).ok()?, read_f32(row, 8).ok()?],
              read_f32(row, 12).ok()?))
    }

    pub fn slayer_starts(&self, bsp: i16) -> Result<Vec<pack_format::campaign::SlayerStart>, String> {
        let mut starts = Vec::new();
        for row in self.player_locations()?.chunks_exact(52) {
            // game_engine.c match_game_type checks all four entries. Slayer
            // matches explicit Slayer, all, all non-team, and all normal.
            if read_u16(row, 18)? as i16 != bsp { continue; }
            let mut eligible = false;
            for offset in [20, 22, 24, 26] {
                eligible |= matches!(read_u16(row, offset)?, 2 | 12..=14);
            }
            if !eligible { continue; }
            let position = [read_f32(row, 0)?, read_f32(row, 4)?, read_f32(row, 8)?];
            let facing = read_f32(row, 12)?;
            if !position.into_iter().all(f32::is_finite) || !facing.is_finite() {
                return Err("non-finite player location".into());
            }
            starts.push(pack_format::campaign::SlayerStart { position, facing });
        }
        Ok(starts)
    }

    /// Extract all `sbsp` level sections referenced by the map's `scnr` tag (Step 1.2).
    pub fn extract_bsps(&self) -> Result<Vec<BspSection>, String> {
        let scnr = self
            .tags
            .iter()
            .find(|t| t.id == self.scenario_tag_id)
            .ok_or("scenario tag not found in tag index")?;
        let scnr_off = scnr.data_va.wrapping_sub(self.magic_delta) as usize;
        let bsp_count = read_u32(&self.data, scnr_off + 0x5A4)? as usize;
        let bsp_va = read_u32(&self.data, scnr_off + 0x5A8)?;
        let bsp_ref_off = bsp_va.wrapping_sub(self.magic_delta) as usize;

        let mut sections = Vec::with_capacity(bsp_count);
        for bi in 0..bsp_count {
            let entry_off = bsp_ref_off + bi * 32;
            let bsp_start = read_u32(&self.data, entry_off)? as usize;
            let _bsp_size = read_u32(&self.data, entry_off + 4)? as usize;
            let bsp_va_base = read_u32(&self.data, entry_off + 8)?;
            let bsp_name_va = read_u32(&self.data, entry_off + 20)?;
            let bsp_name = read_cstr(&self.data, bsp_name_va.wrapping_sub(self.magic_delta) as usize)?;

            let sbsp_va = read_u32(&self.data, bsp_start)?;
            let sbsp_sig = &self.data[bsp_start + 20..bsp_start + 24];
            if sbsp_sig != b"psbs" {
                return Err(format!("BSP {} bad signature {:?}", bi, sbsp_sig));
            }
            let bsp_delta = bsp_va_base.wrapping_sub(bsp_start as u32);
            let sbsp_off = sbsp_va.wrapping_sub(bsp_delta) as usize;

            let bm_tid = read_u32(&self.data, sbsp_off + 12)?;
            let mut lightmap_bitmaps = Vec::new();
            if let Some(bm_tag) = self.tags.iter().find(|t| t.id == bm_tid) {
                let bitm_off = bm_tag.data_va.wrapping_sub(self.magic_delta) as usize;
                let bd_cnt = read_u32(&self.data, bitm_off + 0x60).unwrap_or(0) as usize;
                let bd_va = read_u32(&self.data, bitm_off + 0x64).unwrap_or(0);
                if bd_cnt > 0 && bd_va != 0 {
                    let bd_off = bd_va.wrapping_sub(self.magic_delta) as usize;
                    for bi_bm in 0..bd_cnt {
                        let e = bd_off + bi_bm * 48;
                        let w = read_u16(&self.data, e + 4).unwrap_or(0) as u32;
                        let h = read_u16(&self.data, e + 6).unwrap_or(0) as u32;
                        let fmt = read_u16(&self.data, e + 12).unwrap_or(0);
                        let flags = read_u16(&self.data, e + 14).unwrap_or(0);
                        let poff = read_u32(&self.data, e + 24).unwrap_or(0) as usize;
                        let psize = read_u32(&self.data, e + 28).unwrap_or(0) as usize;
                        let swizzled = (flags & 0x08) != 0;
                        let decoded = self
                            .data
                            .get(poff..poff.saturating_add(psize))
                            .and_then(|raw| decode_xbox_bitmap(raw, w, h, fmt, swizzled))
                            .unwrap_or(DecodedBitmap { width: 0, height: 0, rgba: Vec::new() });
                        lightmap_bitmaps.push(decoded);
                    }
                }
            }

            let min_x = read_f32(&self.data, sbsp_off + 0x0C8)?;
            let max_x = read_f32(&self.data, sbsp_off + 0x0CC)?;
            let min_y = read_f32(&self.data, sbsp_off + 0x0D0)?;
            let max_y = read_f32(&self.data, sbsp_off + 0x0D4)?;
            let min_z = read_f32(&self.data, sbsp_off + 0x0D8)?;
            let max_z = read_f32(&self.data, sbsp_off + 0x0DC)?;

            let surf_cnt = read_u32(&self.data, sbsp_off + 0x0F8)? as usize;
            let surf_va = read_u32(&self.data, sbsp_off + 0x0FC)?;
            let surf_off = surf_va.wrapping_sub(bsp_delta) as usize;
            let mut surfaces = Vec::with_capacity(surf_cnt);
            for si in 0..surf_cnt {
                let o = surf_off + si * 6;
                surfaces.push([
                    read_u16(&self.data, o)?,
                    read_u16(&self.data, o + 2)?,
                    read_u16(&self.data, o + 4)?,
                ]);
            }

            // Lightmaps -> Materials -> Xbox compressed vertices (32 bytes each)
            let lm_cnt = read_u32(&self.data, sbsp_off + 0x104)? as usize;
            let lm_va = read_u32(&self.data, sbsp_off + 0x108)?;
            let lm_off = lm_va.wrapping_sub(bsp_delta) as usize;
            let mut materials = Vec::new();
            let mut shader_textures: Vec<BspShaderTexture> = Vec::new();
            let mut shader_to_tex: HashMap<u32, usize> = HashMap::new();
            let mut actual_min = [f32::INFINITY; 3];
            let mut actual_max = [f32::NEG_INFINITY; 3];

            for li in 0..lm_cnt {
                let loff = lm_off + li * 32;
                let lightmap_index = read_i16(&self.data, loff)?;
                let mat_cnt = read_u32(&self.data, loff + 20)? as usize;
                let mat_va = read_u32(&self.data, loff + 24)?;
                let mat_base = mat_va.wrapping_sub(bsp_delta) as usize;

                for mi in 0..mat_cnt {
                    let moff = mat_base + mi * 256;
                    let sh_cls_raw: [u8; 4] = self.data[moff..moff + 4].try_into().unwrap();
                    let sh_cls_rev = [sh_cls_raw[3], sh_cls_raw[2], sh_cls_raw[1], sh_cls_raw[0]];
                    let shader_class = String::from_utf8_lossy(&sh_cls_rev).into_owned();
                    let sh_name_va = read_u32(&self.data, moff + 4)?;
                    let sh_tid = read_u32(&self.data, moff + 12)?;
                    let shader_path = if sh_name_va != 0 {
                        read_cstr(&self.data, sh_name_va.wrapping_sub(self.magic_delta) as usize)
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let (surface_kind, texture_index) = if let Some(&ti) = shader_to_tex.get(&sh_tid) {
                        (shader_textures[ti].surface_kind, Some(ti))
                    } else {
                        let (kind, bitm_tid) = self.classify_shader(&shader_class, sh_tid);
                        let mut bitmap = bitm_tid.and_then(|id| self.decode_first_bitmap(id));
                        if shader_class == "senv" && kind == ShaderSurfaceKind::AlphaTest {
                            if let Some(ref mut bm) = bitmap {
                                self.apply_senv_bump_alpha(sh_tid, bm);
                            }
                        }
                        // Halo CE `senv` outdoor terrain detail pipeline:
                        // 1. Read real `primary_detail_map (+0x0B8)` (rock/sand) and `secondary_detail_map (+0x0CC)` (grass).
                        // 2. Gently bake alpha-blended macro variation (d1 vs d2 via `base_map.alpha`) into the macro texture
                        //    so distant hillsides have rich grassy/rocky mottling instead of blurry solid smudges.
                        // 3. Export the primary near-field detail bitmap + retail UV scale for PSP GE 2x hardware detail pass!
                        let mut detail_bitmap: Option<DecodedBitmap> = None;
                        let mut detail_scale: f32 = 0.0;
                        let sp_low = shader_path.to_ascii_lowercase();
                        let is_terrain_senv = shader_class == "senv"
                            && kind == ShaderSurfaceKind::Opaque
                            && (sp_low.contains("ground")
                                || sp_low.contains("cliff")
                                || sp_low.contains("boulder")
                                || sp_low.contains("bridge")
                                || sp_low.contains("beach")
                                || sp_low.contains("riverbed")
                                || sp_low.contains("grass")
                                || sp_low.contains("sand")
                                || sp_low.contains("rock"));
                        if is_terrain_senv {
                            if let (Some(ref mut bm), Some(sh_tag)) =
                                (&mut bitmap, self.tags.iter().find(|t| t.id == sh_tid))
                            {
                                let sh_off = sh_tag.data_va.wrapping_sub(self.magic_delta) as usize;
                                let d1_sc = read_f32(&self.data, sh_off + 0x0B4).unwrap_or(0.0);
                                let d1_bm = if self.data.get(sh_off + 0x0B8..sh_off + 0x0BC) == Some(b"mtib") {
                                    read_u32(&self.data, sh_off + 0x0B8 + 12)
                                        .ok()
                                        .and_then(|id| self.decode_first_bitmap(id))
                                } else {
                                    None
                                };
                                let d2_sc = read_f32(&self.data, sh_off + 0x0C8).unwrap_or(0.0);
                                let d2_bm = if self.data.get(sh_off + 0x0CC..sh_off + 0x0D0) == Some(b"mtib") {
                                    read_u32(&self.data, sh_off + 0x0CC + 12)
                                        .ok()
                                        .and_then(|id| self.decode_first_bitmap(id))
                                } else {
                                    None
                                };
                                let bw = bm.width as usize;
                                let bh = bm.height as usize;
                                match (&d1_bm, &d2_bm) {
                                    (Some(d1), Some(d2)) => {
                                        let (d1w, d1h) = (d1.width.max(1) as usize, d1.height.max(1) as usize);
                                        let (d2w, d2h) = (d2.width.max(1) as usize, d2.height.max(1) as usize);
                                        let tile = if sp_low.contains("beach") { 4usize } else { 6usize };
                                        for y in 0..bh {
                                            let y1 = (y * tile) % d1h;
                                            let y2 = (y * tile) % d2h;
                                            for x in 0..bw {
                                                let x1 = (x * tile) % d1w;
                                                let x2 = (x * tile) % d2w;
                                                let bi = (y * bw + x) * 4;
                                                let i1 = (y1 * d1w + x1) * 4;
                                                let i2 = (y2 * d2w + x2) * 4;
                                                // Exact OpenCE NV2A `rasterizer_xbox_environment.c:1632` (`0x380A1809`):
                                                // A*B + C*D = (1 - T0.a) * T2(secondary) + T0.a * T1(primary)!
                                                // On b30 `beach`, alpha=255 is sunlit beach sand (`detail sand`) & alpha=0 is grass (`detail grass`)!
                                                let a = bm.rgba[bi + 3] as u32;
                                                let inv_a = 255u32 - a;
                                                for c in 0..3 {
                                                    let dv = (d1.rgba[i1 + c] as u32 * a + d2.rgba[i2 + c] as u32 * inv_a) >> 8;
                                                    // Balanced macro detail modulation preserving Bungie warm sand & lush grass hues!
                                                    let mult = 194u32 + ((dv * 124) >> 8);
                                                    bm.rgba[bi + c] = ((bm.rgba[bi + c] as u32 * mult) >> 8).min(255) as u8;
                                                }
                                            }
                                        }
                                        // Export crisp near-field detail texture (`detail sand` on beach, `detail grass` on grass/ground)
                                        if sp_low.contains("beach") {
                                            detail_bitmap = d1_bm;
                                            detail_scale = if d1_sc > 1.0 { d1_sc } else { 140.0 };
                                        } else {
                                            detail_bitmap = d2_bm;
                                            detail_scale = if d2_sc > 1.0 { d2_sc } else { 140.0 };
                                        }
                                    }
                                    (Some(d1), None) => {
                                        let (d1w, d1h) = (d1.width.max(1) as usize, d1.height.max(1) as usize);
                                        let tile = if sp_low.contains("cliff") { 3usize } else { 4usize };
                                        for y in 0..bh {
                                            let y1 = (y * tile) % d1h;
                                            for x in 0..bw {
                                                let x1 = (x * tile) % d1w;
                                                let bi = (y * bw + x) * 4;
                                                let i1 = (y1 * d1w + x1) * 4;
                                                for c in 0..3 {
                                                    let mult = 186u32 + ((d1.rgba[i1 + c] as u32 * 140) >> 8);
                                                    bm.rgba[bi + c] = ((bm.rgba[bi + c] as u32 * mult) >> 8).min(255) as u8;
                                                }
                                            }
                                        }
                                        detail_bitmap = d1_bm;
                                        detail_scale = if d1_sc > 1.0 { d1_sc } else { 8.0 };
                                    }
                                    (None, Some(d2)) => {
                                        let (d2w, d2h) = (d2.width.max(1) as usize, d2.height.max(1) as usize);
                                        for y in 0..bh {
                                            let y2 = (y * 6) % d2h;
                                            for x in 0..bw {
                                                let x2 = (x * 6) % d2w;
                                                let bi = (y * bw + x) * 4;
                                                let i2 = (y2 * d2w + x2) * 4;
                                                for c in 0..3 {
                                                    let mult = 194u32 + ((d2.rgba[i2 + c] as u32 * 124) >> 8);
                                                    bm.rgba[bi + c] = ((bm.rgba[bi + c] as u32 * mult) >> 8).min(255) as u8;
                                                }
                                            }
                                        }
                                        detail_bitmap = d2_bm;
                                        detail_scale = if d2_sc > 1.0 { d2_sc } else { 120.0 };
                                    }
                                    (None, None) => {}
                                }
                            }
                        }
                        let ti = shader_textures.len();
                        shader_textures.push(BspShaderTexture {
                            shader_class: shader_class.clone(),
                            shader_path: shader_path.clone(),
                            surface_kind: kind,
                            bitmap,
                            detail_bitmap,
                            detail_scale,
                        });
                        shader_to_tex.insert(sh_tid, ti);
                        (kind, Some(ti))
                    };

                    let surface_start = read_u32(&self.data, moff + 0x14)?;
                    let surface_count = read_u32(&self.data, moff + 0x18)?;
                    let vert_count = read_u32(&self.data, moff + 0xB4)? as usize;
                    let lm_vert_count = read_u32(&self.data, moff + 0xC8)? as usize;
                    let cv_size = read_u32(&self.data, moff + 0xEC)? as usize;
                    let cv_ptr = read_u32(&self.data, moff + 0xF8)?;

                    let mut vertices = Vec::with_capacity(vert_count);
                    if vert_count > 0 && cv_ptr != 0 && cv_size >= vert_count * 32 {
                        let cv_off = cv_ptr.wrapping_sub(bsp_delta) as usize;
                        let has_lm = lm_vert_count == vert_count && cv_size >= vert_count * 40;
                        let lv_base = cv_off + vert_count * 32;
                        for vi in 0..vert_count {
                            let vo = cv_off + vi * 32;
                            let pos = [
                                read_f32(&self.data, vo)?,
                                read_f32(&self.data, vo + 4)?,
                                read_f32(&self.data, vo + 8)?,
                            ];
                            let uv = [
                                read_f32(&self.data, vo + 24)?,
                                read_f32(&self.data, vo + 28)?,
                            ];
                            let lm_uv = if has_lm {
                                let lo = lv_base + vi * 8;
                                let lu = read_i16(&self.data, lo + 4)? as f32 / 32767.0;
                                let lv = read_i16(&self.data, lo + 6)? as f32 / 32767.0;
                                [lu, lv]
                            } else {
                                [0.5, 0.5]
                            };
                            for k in 0..3 {
                                if pos[k] < actual_min[k] {
                                    actual_min[k] = pos[k];
                                }
                                if pos[k] > actual_max[k] {
                                    actual_max[k] = pos[k];
                                }
                            }
                            vertices.push(BspVertex { pos, uv, lm_uv });
                        }
                    }

                    materials.push(BspMaterial {
                        shader_class,
                        shader_path,
                        texture_index,
                        surface_kind,
                        lightmap_index,
                        surface_start,
                        surface_count,
                        vertices,
                    });
                }
            }

            // Clusters (+0x134, 104 bytes each) & PVS cluster_data (+0x140) & portals (+0x154)
            let cl_cnt = read_u32(&self.data, sbsp_off + 0x134)? as usize;
            let cl_va = read_u32(&self.data, sbsp_off + 0x138)?;
            let cl_off = cl_va.wrapping_sub(bsp_delta) as usize;
            let cd_size = read_u32(&self.data, sbsp_off + 0x140)? as usize;
            let cd_ptr = read_u32(&self.data, sbsp_off + 0x14C)?;
            let portal_count = read_u32(&self.data, sbsp_off + 0x154)? as usize;

            let cluster_pvs = if cd_size > 0 && cd_ptr != 0 {
                let cd_off = cd_ptr.wrapping_sub(bsp_delta) as usize;
                self.data
                    .get(cd_off..cd_off + cd_size)
                    .unwrap_or(&[])
                    .to_vec()
            } else {
                Vec::new()
            };

            let mut clusters = Vec::with_capacity(cl_cnt);
            for ci in 0..cl_cnt {
                let coff = cl_off + ci * 104;
                let sc_cnt = read_u32(&self.data, coff + 0x34)? as usize;
                let sc_va = read_u32(&self.data, coff + 0x38)?;
                let mut seen = HashSet::new();
                let mut surface_indices = Vec::new();
                if sc_cnt > 0 && sc_va != 0 {
                    let sc_off = sc_va.wrapping_sub(bsp_delta) as usize;
                    for si in 0..sc_cnt {
                        let soff = sc_off + si * 36;
                        let idx_cnt = read_u32(&self.data, soff + 24)? as usize;
                        let idx_va = read_u32(&self.data, soff + 28)?;
                        if idx_cnt > 0 && idx_va != 0 {
                            let ioff = idx_va.wrapping_sub(bsp_delta) as usize;
                            for k in 0..idx_cnt {
                                let surf_i = read_u32(&self.data, ioff + k * 4)?;
                                if seen.insert(surf_i) {
                                    surface_indices.push(surf_i);
                                }
                            }
                        }
                    }
                }

                let p_cnt = read_u32(&self.data, coff + 0x5C)? as usize;
                let p_va = read_u32(&self.data, coff + 0x60)?;
                let mut portal_indices = Vec::with_capacity(p_cnt);
                if p_cnt > 0 && p_va != 0 {
                    let poff = p_va.wrapping_sub(bsp_delta) as usize;
                    for k in 0..p_cnt {
                        portal_indices.push(read_u16(&self.data, poff + k * 2)?);
                    }
                }

                clusters.push(BspCluster {
                    index: ci as u32,
                    surface_indices,
                    portal_indices,
                });
            }

            let bounds_min = if actual_min[0].is_finite() {
                actual_min
            } else {
                [min_x, min_y, min_z]
            };
            let bounds_max = if actual_max[0].is_finite() {
                actual_max
            } else {
                [max_x, max_y, max_z]
            };
            let ground_area = (bounds_max[0] - bounds_min[0]).max(0.0)
                * (bounds_max[1] - bounds_min[1]).max(0.0);

            sections.push(BspSection {
                index: bi,
                name: bsp_name,
                bounds_min,
                bounds_max,
                ground_area,
                surfaces,
                materials,
                clusters,
                portal_count,
                cluster_pvs,
                lightmap_bitmaps,
                shader_textures,
            });
        }

        Ok(sections)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u32(buf: &mut [u8], off: usize, v: u32) {
        buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn scenario_fixture() -> HaloMap {
        let mut data = vec![0u8; 4096];
        data[0..4].copy_from_slice(&MAP_MAGIC_HEAD);
        put_u32(&mut data, 4, XBOX_VERSION);
        put_u32(&mut data, 8, 4096);
        put_u32(&mut data, 16, 2048); // tag_index_offset
        put_u32(&mut data, 20, 2048);
        data[32..36].copy_from_slice(b"test");
        data[64..69].copy_from_slice(b"01.10");
        data[2044..2048].copy_from_slice(&MAP_MAGIC_FOOT);

        let idx = 2048usize;
        let va_base = 0x803a_6000u32;
        let tag_arr_off = idx + XBOX_INDEX_HEADER_SIZE;
        let tag_arr_va = va_base + XBOX_INDEX_HEADER_SIZE as u32;
        put_u32(&mut data, idx, tag_arr_va);
        put_u32(&mut data, idx + 4, 0xE174_0000);
        put_u32(&mut data, idx + 12, 1); // 1 tag
        data[idx + 32..idx + 36].copy_from_slice(b"sgat");

        let name_off = tag_arr_off + XBOX_TAG_ENTRY_SIZE;
        let name_va = tag_arr_va + XBOX_TAG_ENTRY_SIZE as u32;
        data[tag_arr_off..tag_arr_off + 4].copy_from_slice(b"rncs");
        put_u32(&mut data, tag_arr_off + 12, 0xE174_0000);
        put_u32(&mut data, tag_arr_off + 16, name_va);
        put_u32(&mut data, tag_arr_off + 20, name_va + 32);
        data[name_off..name_off + 11].copy_from_slice(b"levels\\t\\t\0");

        HaloMap::from_bytes(&data).expect("valid synthetic map")
    }

    #[test]
    fn mp07_slayer_filter_reads_all_four_modes_and_rejects_truncated_blocks() {
        let mut map = scenario_fixture();
        let scenario = (map.tags[0].data_va - map.magic_delta) as usize;
        let start = 3500;
        put_u32(&mut map.data, scenario + 0x354, 6);
        put_u32(&mut map.data, scenario + 0x358, map.magic_delta + start as u32);
        for (i, mode) in [1u16, 2, 12, 13, 14, 2].into_iter().enumerate() {
            let row = start + i * 52;
            put_u32(&mut map.data, row, (i as f32).to_bits());
            put_u32(&mut map.data, row + 12, 1.5f32.to_bits());
            map.data[row + 18] = (i == 5) as u8;
            let at = row + 20 + 2 * (i % 4);
            map.data[at..at + 2].copy_from_slice(&mode.to_le_bytes());
        }
        assert_eq!(map.player_start(), Some(([0.; 3], 1.5)));
        let rows = map.slayer_starts(0).unwrap();
        assert_eq!(rows.iter().map(|r| r.position[0]).collect::<Vec<_>>(), [1., 2., 3., 4.]);
        assert_eq!(map.slayer_starts(1).unwrap()[0].position[0], 5.);
        map.data.truncate(start + 6 * 52 - 1);
        assert!(map.slayer_starts(0).is_err());
        put_u32(&mut map.data, scenario + 0x354, u32::MAX);
        assert!(map.slayer_starts(0).is_err());
    }

    #[test]
    fn reads_synthetic_xbox_map_header_and_tag_index() {
        let map = scenario_fixture();
        assert_eq!(map.header.name, "test");
        assert_eq!(map.tags.len(), 1);
        assert_eq!(map.tags[0].class_str(), "scnr");
        assert_eq!(map.tags[0].path, "levels\\t\\t");
        assert_eq!(map.tag_list_sha256().len(), 64);
    }
}
