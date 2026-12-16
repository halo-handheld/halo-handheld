//! Xbox Halo CE `mode` (model) tag extractor: reads lowest-LOD geometry, triangle strips,
//! 32-byte compressed vertices (with bone indices & weights), skeleton nodes, and shader bitmaps.
use crate::{bitmap::DecodedBitmap, HaloMap, ShaderSurfaceKind};

#[derive(Clone, Copy, Debug)]
pub struct ModelVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub node0: u8,
    pub node1: u8,
    pub weight0: f32,
}

#[derive(Clone, Debug)]
pub struct ModelTriangle {
    pub verts: [ModelVertex; 3],
    pub shader_index: usize,
}

#[derive(Clone, Debug)]
pub struct ModelNode {
    pub name: String,
    pub parent: i16,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
}

#[derive(Clone, Debug)]
pub struct ModelMarker {
    pub name: String,
    pub node_index: u8,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
}

#[derive(Clone, Debug)]
pub struct ModelShader {
    pub class: String,
    pub path: String,
    pub surface_kind: ShaderSurfaceKind,
    pub bitmap: Option<DecodedBitmap>,
}

#[derive(Clone, Debug)]
pub struct ExtractedModel {
    pub path: String,
    pub uv_scale: [f32; 2],
    /// Exact Halo CE Xbox `mode` header `+0x08..+0x1C` on-screen pixel thresholds (`[0]=super_low .. [4]=super_high`, 480p).
    pub detail_cutoff_pixels: [f32; 5],
    pub nodes: Vec<ModelNode>,
    pub markers: Vec<ModelMarker>,
    pub shaders: Vec<ModelShader>,
    pub triangles: Vec<ModelTriangle>,
}

fn r_u16(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
fn r_i16(b: &[u8], o: usize) -> Option<i16> {
    Some(r_u16(b, o)? as i16)
}
fn r_u32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
fn r_f32(b: &[u8], o: usize) -> Option<f32> {
    Some(f32::from_bits(r_u32(b, o)?))
}

impl HaloMap {
    /// Return the sorted deduplicated list of randomly selectable `variant_number` values (`1..100`)
    /// present on a `mode` tag's region permutations (OpenCE `unit_dialogue.c:422` / `objects.c:5085`).
    pub fn model_random_variants(&self, exact_path: &str) -> Vec<i16> {
        let Some(tag) = self.tags.iter().find(|t| {
            t.class == *b"edom" && t.path.eq_ignore_ascii_case(exact_path)
        }) else {
            return Vec::new();
        };
        let moff = tag.data_va.wrapping_sub(self.magic_delta) as usize;
        let regs_c = r_u32(&self.data, moff + 0xC4).unwrap_or(0) as usize;
        let regs_va = r_u32(&self.data, moff + 0xC8).unwrap_or(0);
        let mut out = Vec::new();
        if regs_c > 0 && regs_va >= self.magic_delta {
            let rbase = regs_va.wrapping_sub(self.magic_delta) as usize;
            for ri in 0..regs_c {
                let ro = rbase + ri * 76;
                let pc = r_u32(&self.data, ro + 0x40).unwrap_or(0) as usize;
                let pva = r_u32(&self.data, ro + 0x44).unwrap_or(0);
                if pc > 0 && pva >= self.magic_delta {
                    let pbase = pva.wrapping_sub(self.magic_delta) as usize;
                    for pi in 0..pc {
                        let po = pbase + pi * 88;
                        let pflags = r_u32(&self.data, po + 0x20).unwrap_or(0);
                        let pvar = r_i16(&self.data, po + 0x24).unwrap_or(0);
                        if (pflags & 1) == 0 && pvar > 0 && pvar < 100 && !out.contains(&pvar) {
                            out.push(pvar);
                        }
                    }
                }
            }
        }
        out.sort();
        out
    }

    /// Extract an Xbox `mode` tag by path (case-insensitive) at lowest detail level & base permutation.
    pub fn extract_model(&self, exact_path: &str) -> Option<ExtractedModel> {
        self.extract_model_with_lod(exact_path, 0, 0)
    }

    /// Extract an Xbox `mode` tag with exact OpenCE region-permutation selection (`variant_number`),
    /// target LOD (`0=super_low, 1=low, 2=medium, 3=high, 4=super_high`), and full named `markers`.
    pub fn extract_model_with_lod(
        &self,
        exact_path: &str,
        variant_number: i16,
        target_lod: usize,
    ) -> Option<ExtractedModel> {
        let tag = self.tags.iter().find(|t| {
            t.class == *b"edom" && t.path.eq_ignore_ascii_case(exact_path)
        })?;
        let moff = tag.data_va.wrapping_sub(self.magic_delta) as usize;
        let mut detail_cutoff_pixels = [0.0f32; 5];
        for i in 0..5 {
            let v = r_f32(&self.data, moff + 0x08 + i * 4).unwrap_or(0.0);
            detail_cutoff_pixels[i] = if v.is_finite() && v >= 0.0 && v <= 4096.0 { v } else { 0.0 };
        }
        let u_sc = r_f32(&self.data, moff + 0x30).unwrap_or(1.0);
        let v_sc = r_f32(&self.data, moff + 0x34).unwrap_or(1.0);
        let uv_scale = [
            if u_sc.abs() > 1e-4 { u_sc } else { 1.0 },
            if v_sc.abs() > 1e-4 { v_sc } else { 1.0 },
        ];

        // Skeleton nodes (+0xB8, 156 bytes each)
        let nodes_c = r_u32(&self.data, moff + 0xB8)? as usize;
        let nodes_va = r_u32(&self.data, moff + 0xBC)?;
        let mut nodes = Vec::with_capacity(nodes_c);
        if nodes_c > 0 && nodes_va >= self.magic_delta {
            let nbase = nodes_va.wrapping_sub(self.magic_delta) as usize;
            for ni in 0..nodes_c {
                let no = nbase + ni * 156;
                let nbytes = self.data.get(no..no + 32)?;
                let nul = nbytes.iter().position(|&b| b == 0).unwrap_or(32);
                let name = String::from_utf8_lossy(&nbytes[..nul]).into_owned();
                let parent = r_i16(&self.data, no + 36).unwrap_or(-1);
                let pos = [
                    r_f32(&self.data, no + 40).unwrap_or(0.0),
                    r_f32(&self.data, no + 44).unwrap_or(0.0),
                    r_f32(&self.data, no + 48).unwrap_or(0.0),
                ];
                let rot = [
                    r_f32(&self.data, no + 52).unwrap_or(0.0),
                    r_f32(&self.data, no + 56).unwrap_or(0.0),
                    r_f32(&self.data, no + 60).unwrap_or(0.0),
                    r_f32(&self.data, no + 64).unwrap_or(1.0),
                ];
                nodes.push(ModelNode { name, parent, pos, rot });
            }
        }

        // Named markers (+0xAC, 64 bytes each: name[32] at +0x00, instances tag_block at +0x34, stride 32)
        let mk_c = r_u32(&self.data, moff + 0xAC).unwrap_or(0) as usize;
        let mk_va = r_u32(&self.data, moff + 0xB0).unwrap_or(0);
        let mut markers = Vec::with_capacity(mk_c);
        if mk_c > 0 && mk_va >= self.magic_delta {
            let mbase = mk_va.wrapping_sub(self.magic_delta) as usize;
            for mi in 0..mk_c {
                let mo = mbase + mi * 64;
                let Some(mbytes) = self.data.get(mo..mo + 32) else { break };
                let nul = mbytes.iter().position(|&b| b == 0).unwrap_or(32);
                let name = String::from_utf8_lossy(&mbytes[..nul]).into_owned();
                let ic = r_u32(&self.data, mo + 0x34).unwrap_or(0) as usize;
                let iva = r_u32(&self.data, mo + 0x38).unwrap_or(0);
                if ic > 0 && iva >= self.magic_delta {
                    let ibase = iva.wrapping_sub(self.magic_delta) as usize;
                    let node_index = self.data.get(ibase + 2).copied().unwrap_or(0);
                    let pos = [
                        r_f32(&self.data, ibase + 4).unwrap_or(0.0),
                        r_f32(&self.data, ibase + 8).unwrap_or(0.0),
                        r_f32(&self.data, ibase + 12).unwrap_or(0.0),
                    ];
                    let rot = [
                        r_f32(&self.data, ibase + 16).unwrap_or(0.0),
                        r_f32(&self.data, ibase + 20).unwrap_or(0.0),
                        r_f32(&self.data, ibase + 24).unwrap_or(0.0),
                        r_f32(&self.data, ibase + 28).unwrap_or(1.0),
                    ];
                    markers.push(ModelMarker { name, node_index, pos, rot });
                }
            }
        }

        // Shaders (+0xDC, 32 bytes each: tagref at +0x00)
        let shad_c = r_u32(&self.data, moff + 0xDC)? as usize;
        let shad_va = r_u32(&self.data, moff + 0xE0)?;
        let mut shaders = Vec::with_capacity(shad_c);
        if shad_c > 0 && shad_va >= self.magic_delta {
            let sbase = shad_va.wrapping_sub(self.magic_delta) as usize;
            for si in 0..shad_c {
                let so = sbase + si * 32;
                let c_raw = self.data.get(so..so + 4)?;
                let class = String::from_utf8_lossy(&[c_raw[3], c_raw[2], c_raw[1], c_raw[0]]).into_owned();
                let stid = r_u32(&self.data, so + 12)?;
                let (surface_kind, bitm_tid) = self.classify_model_shader(&class, stid);
                let bitmap = bitm_tid.and_then(|id| self.decode_first_bitmap(id));
                let path = self
                    .tags
                    .iter()
                    .find(|t| t.id == stid)
                    .map(|t| t.path.clone())
                    .unwrap_or_default();
                shaders.push(ModelShader {
                    class,
                    path,
                    surface_kind,
                    bitmap,
                });
            }
        }

        // Regions (+0xC4, 76 bytes) -> OpenCE `objects.c:5066-5129` permutation matching `variant_number` -> target LOD!
        let regs_c = r_u32(&self.data, moff + 0xC4)? as usize;
        let regs_va = r_u32(&self.data, moff + 0xC8)?;
        let geom_c = r_u32(&self.data, moff + 0xD0)? as usize;
        let geom_va = r_u32(&self.data, moff + 0xD4)?;
        let mut lod_geoms = Vec::new();
        let req_lod = target_lod.min(4);
        if regs_c > 0 && regs_va >= self.magic_delta {
            let rbase = regs_va.wrapping_sub(self.magic_delta) as usize;
            for ri in 0..regs_c {
                let ro = rbase + ri * 76;
                let pc = r_u32(&self.data, ro + 0x40).unwrap_or(0) as usize;
                let pva = r_u32(&self.data, ro + 0x44).unwrap_or(0);
                if pc > 0 && pva >= self.magic_delta {
                    let pbase = pva.wrapping_sub(self.magic_delta) as usize;
                    let mut chosen_pi: Option<usize> = None;
                    let mut base_pi: usize = 0;
                    for pi in 0..pc {
                        let po = pbase + pi * 88;
                        let pflags = r_u32(&self.data, po + 0x20).unwrap_or(0);
                        let pvar = r_i16(&self.data, po + 0x24).unwrap_or(0);
                        if (pflags & 1) == 0 && pvar == 0 {
                            base_pi = pi;
                            break;
                        }
                    }
                    if variant_number > 0 {
                        // Exact match with `cannot_be_chosen_randomly == 0` first, then any matching variant_number
                        for pi in 0..pc {
                            let po = pbase + pi * 88;
                            let pflags = r_u32(&self.data, po + 0x20).unwrap_or(0);
                            let pvar = r_i16(&self.data, po + 0x24).unwrap_or(0);
                            if (pflags & 1) == 0 && pvar == variant_number {
                                chosen_pi = Some(pi);
                                break;
                            }
                        }
                        if chosen_pi.is_none() {
                            for pi in 0..pc {
                                let po = pbase + pi * 88;
                                let pvar = r_i16(&self.data, po + 0x24).unwrap_or(0);
                                if pvar == variant_number {
                                    chosen_pi = Some(pi);
                                    break;
                                }
                            }
                        }
                    }
                    let pi = chosen_pi.unwrap_or(base_pi);
                    let po = pbase + pi * 88;
                    let base_po = pbase + base_pi * 88;
                    let mut pick_lod = req_lod;
                    // Data-driven parity rule: if a named variant (e.g. `crewman` `head_charles-10`..`head_shiek-14`)
                    // shares `__base` geometry at `req_lod` but has its distinct head mesh at `super_high (4)`, promote to 4!
                    if chosen_pi.is_some() && pi != base_pi && pick_lod < 4 {
                        let g_req = r_i16(&self.data, po + 0x40 + pick_lod * 2).unwrap_or(-1);
                        let g_base = r_i16(&self.data, base_po + 0x40 + pick_lod * 2).unwrap_or(-1);
                        let g_sh = r_i16(&self.data, po + 0x40 + 4 * 2).unwrap_or(-1);
                        if g_req == g_base && g_sh >= 0 && g_sh != g_base && (g_sh as usize) < geom_c {
                            pick_lod = 4;
                        }
                    }
                    let mut picked: Option<usize> = None;
                    for li in (0..=pick_lod).rev() {
                        let g = r_i16(&self.data, po + 0x40 + li * 2).unwrap_or(-1);
                        if g >= 0 && (g as usize) < geom_c {
                            picked = Some(g as usize);
                            break;
                        }
                    }
                    if picked.is_none() {
                        for li in (pick_lod + 1)..5 {
                            let g = r_i16(&self.data, po + 0x40 + li * 2).unwrap_or(-1);
                            if g >= 0 && (g as usize) < geom_c {
                                picked = Some(g as usize);
                                break;
                            }
                        }
                    }
                    if let Some(g) = picked {
                        lod_geoms.push(g);
                    }
                }
            }
        }
        if lod_geoms.is_empty() && geom_c > 0 {
            lod_geoms.push(0);
        }

        // Decode parts -> triangle strips -> triangles
        let mut triangles = Vec::new();
        let gbase = geom_va.wrapping_sub(self.magic_delta) as usize;
        for gi in lod_geoms {
            let go = gbase + gi * 48;
            let pc = r_u32(&self.data, go + 0x24).unwrap_or(0) as usize;
            let pva = r_u32(&self.data, go + 0x28).unwrap_or(0);
            if pc == 0 || pva < self.magic_delta {
                continue;
            }
            let pbase = pva.wrapping_sub(self.magic_delta) as usize;
            for pi in 0..pc {
                let po = pbase + pi * 104;
                let sh_idx = r_i16(&self.data, po + 4).unwrap_or(0).max(0) as usize;
                let idx_cnt = r_u32(&self.data, po + 0x48).unwrap_or(0) as usize;
                let idx_va = r_u32(&self.data, po + 0x4C).unwrap_or(0);
                let vcnt = r_u32(&self.data, po + 0x58).unwrap_or(0) as usize;
                let vdesc_va = r_u32(&self.data, po + 0x64).unwrap_or(0);
                if idx_cnt == 0 || vcnt == 0 || idx_va < self.magic_delta || vdesc_va < self.magic_delta {
                    continue;
                }
                let vbuf_va = r_u32(&self.data, vdesc_va.wrapping_sub(self.magic_delta) as usize + 4).unwrap_or(0);
                if vbuf_va < self.magic_delta {
                    continue;
                }
                let voff = vbuf_va.wrapping_sub(self.magic_delta) as usize;
                let ioff = idx_va.wrapping_sub(self.magic_delta) as usize;

                // Read local node map (+0x70..+0x86? In Xbox part, node_map is 24 bytes at +0x68? Wait: fallback to raw node/3)
                let mut verts = Vec::with_capacity(vcnt);
                for vi in 0..vcnt {
                    let vo = voff + vi * 32;
                    let Some(x) = r_f32(&self.data, vo) else { break };
                    let y = r_f32(&self.data, vo + 4).unwrap_or(0.0);
                    let z = r_f32(&self.data, vo + 8).unwrap_or(0.0);
                    // Xbox D3DVSDT_NORMPACKED3 (11-11-10 signed packed smooth vertex normal at vo+12)
                    let n_u32 = r_u32(&self.data, vo + 12).unwrap_or(0);
                    let sx = { let raw = (n_u32 & 0x7FF) as i32; if raw >= 0x400 { raw - 0x800 } else { raw } };
                    let sy = { let raw = ((n_u32 >> 11) & 0x7FF) as i32; if raw >= 0x400 { raw - 0x800 } else { raw } };
                    let sz = { let raw = ((n_u32 >> 22) & 0x3FF) as i32; if raw >= 0x200 { raw - 0x400 } else { raw } };
                    let nraw = [sx as f32 / 1023.0, sy as f32 / 1023.0, sz as f32 / 511.0];
                    let nlen = (nraw[0] * nraw[0] + nraw[1] * nraw[1] + nraw[2] * nraw[2]).sqrt();
                    let normal = if nlen > 0.1 {
                        [nraw[0] / nlen, nraw[1] / nlen, nraw[2] / nlen]
                    } else {
                        [0.0, 0.0, 1.0]
                    };
                    let u = r_i16(&self.data, vo + 24).unwrap_or(0) as f32 / 32767.0 * uv_scale[0];
                    let v = r_i16(&self.data, vo + 26).unwrap_or(0) as f32 / 32767.0 * uv_scale[1];
                    let n0_raw = self.data.get(vo + 28).copied().unwrap_or(0) as i8;
                    let n1_raw = self.data.get(vo + 29).copied().unwrap_or(0) as i8;
                    let w0_raw = r_i16(&self.data, vo + 30).unwrap_or(32767);
                    let node0 = if n0_raw >= 0 { (n0_raw / 3) as u8 } else { 0 };
                    let node1 = if n1_raw >= 0 { (n1_raw / 3) as u8 } else { node0 };
                    let weight0 = (w0_raw as f32 / 32767.0).clamp(0.0, 1.0);
                    verts.push(ModelVertex {
                        pos: [x, y, z],
                        normal,
                        uv: [u, v],
                        node0,
                        node1,
                        weight0,
                    });
                }

                // Unpack triangle strip (skipping 0xFFFF restarts & degenerate triangles, preserving winding)
                let strip_len = idx_cnt + 2;
                let mut inds = Vec::with_capacity(strip_len);
                for k in 0..strip_len {
                    inds.push(r_u16(&self.data, ioff + k * 2).unwrap_or(0xFFFF));
                }
                for k in 0..inds.len().saturating_sub(2) {
                    let i0 = inds[k];
                    let i1 = inds[k + 1];
                    let i2 = inds[k + 2];
                    if i0 == 0xFFFF || i1 == 0xFFFF || i2 == 0xFFFF || i0 == i1 || i1 == i2 || i0 == i2 {
                        continue;
                    }
                    let (a, b, c) = if (k & 1) == 0 { (i0, i1, i2) } else { (i0, i2, i1) };
                    if (a as usize) < verts.len() && (b as usize) < verts.len() && (c as usize) < verts.len() {
                        triangles.push(ModelTriangle {
                            verts: [verts[a as usize], verts[b as usize], verts[c as usize]],
                            shader_index: sh_idx,
                        });
                    }
                }
            }
        }

        Some(ExtractedModel {
            path: tag.path.clone(),
            uv_scale,
            detail_cutoff_pixels,
            nodes,
            markers,
            shaders,
            triangles,
        })
    }

    /// Extract the base model at `max_lod` plus all distinct simpler Halo CE detail levels down to `0` (`super_low`),
    /// ordered from highest detail (index 0) to simplest native LOD. Each tuple is `(halo_lod_idx, cutoff_px_480p, triangles)`.
    pub fn extract_model_all_lods(
        &self,
        exact_path: &str,
        variant_number: i16,
        max_lod: usize,
    ) -> Option<(ExtractedModel, Vec<(usize, f32, Vec<ModelTriangle>)>)> {
        let base = self.extract_model_with_lod(exact_path, variant_number, max_lod)?;
        let cuts = base.detail_cutoff_pixels;
        let mut levels: Vec<(usize, f32, Vec<ModelTriangle>)> = Vec::new();
        levels.push((max_lod.min(4), cuts[max_lod.min(4)], base.triangles.clone()));
        for li in (0..max_lod.min(4)).rev() {
            if let Some(m) = self.extract_model_with_lod(exact_path, variant_number, li) {
                if !m.triangles.is_empty() {
                    let prev_n = levels.last().map_or(usize::MAX, |l| l.2.len());
                    // Only keep genuinely simpler native detail levels (at least 10% fewer tris)
                    if m.triangles.len() + (prev_n / 10).max(4) < prev_n {
                        levels.push((li, cuts[li], m.triangles));
                    }
                }
            }
        }
        Some((base, levels))
    }

    fn classify_model_shader(&self, shader_class: &str, shader_tag_id: u32) -> (ShaderSurfaceKind, Option<u32>) {
        if shader_class == "soso" {
            let Some(tag) = self.tags.iter().find(|t| t.id == shader_tag_id) else {
                return (ShaderSurfaceKind::Opaque, None);
            };
            let off = tag.data_va.wrapping_sub(self.magic_delta) as usize;
            // soso base_map is at +0x0a4
            let p = off + 0x0a4;
            let bitm_tid = if self.data.get(p..p + 4) == Some(b"mtib") {
                r_u32(&self.data, p + 12).filter(|&id| id != 0 && id != u32::MAX)
            } else {
                None
            };
            return (ShaderSurfaceKind::Opaque, bitm_tid);
        }
        self.classify_shader(shader_class, shader_tag_id)
    }
}
