//! Steps 2.7, 3.1, 3.3: Cooks weapon, projectile, and character models into `shared.hpak`.
//! - First-person weapons: 128 px swizzled 8-bit CLUT8 textures.
//! - Characters (Elite, Grunt, Marine): lowest LOD, 64 px swizzled 4-bit CLUT4 textures,
//!   split into parts using at most 8 bones per draw (PSP GE hardware skinning limit).
use crate::map_shader_preset;
use crate::texture::cook_texture_clut8_mipmapped;
use halo_tags::{
    ai::{fnv1a_32, ScenarioEncounters},
    anim::extract_character_anims_styled,
    model::{ExtractedModel, ModelTriangle},
    script::ScenarioScripts,
    HaloMap,
};
use pack_format::{
    quantize_pos, rgb_to_psp5650, ModelId, PackAnimClip, PackBoneNode, PackBonePose,
    PackBspSwitch, PackCameraPoint, PackEncounter, PackEncountersHeader, PackFiringPos,
    PackLitSkinnedVertex, PackLitVertex, PackModel, PackModelPart, PackModelTexture,
    PackScriptEntry, PackScriptsHeader, PackSpawnPoint, PackSquad, PackTriggerVolume,
    SharedPackHeader, PART_FLAG_NORMALS, PART_FLAG_SKINNED,
    SCRIPT_ACT_AI_PLACE, SCRIPT_ACT_SWITCH_BSP, SHARED_MAGIC, SHARED_VERSION,
};
use std::collections::BTreeMap;

pub const MAX_GE_BONES_PER_PART: usize = 8;

/// Split a list of triangles into sub-parts such that each part references at most `max_bones` unique bones (Step 3.3).
/// Preserves every triangle with 0 lost triangles.
pub fn split_tris_by_max_bones<'a>(
    tris: &'a [&'a ModelTriangle],
    max_bones: usize,
) -> Vec<(Vec<u8>, Vec<&'a ModelTriangle>)> {
    let mut parts: Vec<(Vec<u8>, Vec<&'a ModelTriangle>)> = Vec::new();
    for &tri in tris {
        // Collect unique bones referenced by this triangle (up to 6)
        let mut tri_bones = Vec::with_capacity(6);
        for v in &tri.verts {
            if !tri_bones.contains(&v.node0) {
                tri_bones.push(v.node0);
            }
            if v.weight0 < 0.99 && !tri_bones.contains(&v.node1) {
                tri_bones.push(v.node1);
            }
        }
        // Try placing into an existing part whose bone set union stays <= max_bones
        let mut placed = false;
        for (bones, list) in &mut parts {
            let extra = tri_bones.iter().filter(|b| !bones.contains(b)).count();
            if bones.len() + extra <= max_bones {
                for &b in &tri_bones {
                    if !bones.contains(&b) {
                        bones.push(b);
                    }
                }
                list.push(tri);
                placed = true;
                break;
            }
        }
        if !placed {
            tri_bones.truncate(max_bones);
            parts.push((tri_bones, vec![tri]));
        }
    }
    parts
}

#[derive(Clone, Debug)]
pub struct SharedCookStats {
    pub model_count: usize,
    pub texture_count: usize,
    pub texture_vram_bytes: usize,
    pub pack_bytes: usize,
    pub model_summary: Vec<(String, usize, usize)>, // (name, parts, tris)
    pub encounter_count: usize,
    pub squad_count: usize,
    pub firing_pos_count: usize,
    pub trigger_count: usize,
    pub camera_count: usize,
    pub switch_count: usize,
}

fn align16(buf: &mut Vec<u8>) {
    while buf.len() % 16 != 0 {
        buf.push(0);
    }
}

struct CookedSharedTex {
    width: u16,
    height: u16,
    bpp: u8,
    preset: u8,
    mip_count: u8,
    palette_bytes: Vec<u8>,
    pixel_bytes: Vec<u8>,
}

/// Cook the mission's shared models (`shared.hpak`) from `map`.
pub fn cook_shared_pack(
    map: &HaloMap,
    encounters: Option<&ScenarioEncounters>,
    scripts: Option<&ScenarioScripts>,
) -> (Vec<u8>, SharedCookStats) {
    cook_shared_pack_with_extra(map, None, encounters, scripts)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SharedPackMode {
    Full,
    FirefightCovenant,
    FirefightFlood,
}

/// Cook a lean standalone Covenant Firefight `shared.hpak` from `map`:
/// ONLY Firefight combat models (FP weapons, Frag Grenade, Chief, Elite, Grunt, Jackal, Spirit Dropship) —
/// ZERO Marines/soldiers, ZERO Crewmen/Captain, ZERO Pelican/Warthog/Banshee, ZERO campaign encounters/scripts!
pub fn cook_firefight_shared_pack(map: &HaloMap) -> (Vec<u8>, SharedCookStats) {
    cook_shared_pack_inner(map, None, None, None, SharedPackMode::FirefightCovenant)
}

/// Cook a lean standalone Flood Firefight `shared.hpak` (`ff_spark`) from `c10.map` (+ optional sibling `c20.map`
/// for retail Flood Carrier Form `characters\floodcarrier\floodcarrier`):
/// ONLY FP weapons, Frag Grenade, Chief, Flood Combat Human, Flood Combat Elite, Flood Carrier, Flood Infection —
/// ZERO Marines/soldiers, ZERO Covenant, ZERO campaign encounters/scripts!
pub fn cook_firefight_spark_shared_pack(
    map: &HaloMap,
    c20_map: Option<&HaloMap>,
) -> (Vec<u8>, SharedCookStats) {
    cook_shared_pack_inner(map, c20_map, None, None, SharedPackMode::FirefightFlood)
}

/// Cook `shared.hpak` from `map`, optionally extracting cross-map retail models (e.g. Xbox `a30.map`
/// Banshee when cooking `bloodgulch.map`) from `extra_map`.
pub fn cook_shared_pack_with_extra(
    map: &HaloMap,
    extra_map: Option<&HaloMap>,
    encounters: Option<&ScenarioEncounters>,
    scripts: Option<&ScenarioScripts>,
) -> (Vec<u8>, SharedCookStats) {
    cook_shared_pack_inner(map, extra_map, encounters, scripts, SharedPackMode::Full)
}

fn cook_shared_pack_inner(
    map: &HaloMap,
    extra_map: Option<&HaloMap>,
    encounters: Option<&ScenarioEncounters>,
    scripts: Option<&ScenarioScripts>,
    mode: SharedPackMode,
) -> (Vec<u8>, SharedCookStats) {
    let ff_cov_specs: &[(ModelId, &str, bool, i16)] = &[
        (ModelId::AssaultRifleFp, "weapons\\assault rifle\\fp\\fp", true, 0),
        (ModelId::PistolFp, "weapons\\pistol\\fp\\fp", true, 0),
        (ModelId::FragGrenade, "weapons\\frag grenade\\frag grenade", false, 0),
        (ModelId::Elite, "characters\\elite\\elite", false, 0),
        (ModelId::Grunt, "characters\\grunt\\grunt", false, 0),
        (ModelId::Jackal, "characters\\jackal\\jackal", false, 0),
        (ModelId::Cyborg, "characters\\cyborg\\cyborg", false, 0),
        (ModelId::CovenantDropship, "vehicles\\c_dropship\\c_dropship", false, 0),
    ];
    let ff_flood_specs: &[(ModelId, &str, bool, i16)] = &[
        (ModelId::AssaultRifleFp, "weapons\\assault rifle\\fp\\fp", true, 0),
        (ModelId::PistolFp, "weapons\\pistol\\fp\\fp", true, 0),
        (ModelId::FragGrenade, "weapons\\frag grenade\\frag grenade", false, 0),
        (ModelId::Cyborg, "characters\\cyborg\\cyborg", false, 0),
        (ModelId::FloodCombatHuman, "characters\\floodcombat_human\\floodcombat_human", false, 0),
        (ModelId::FloodCombatElite, "characters\\floodcombat elite\\floodcombat elite", false, 0),
        (ModelId::FloodCarrier, "characters\\floodcarrier\\floodcarrier", false, 0),
        (ModelId::FloodInfection, "characters\\flood_infection\\flood_infection", false, 0),
    ];
    let full_specs: &[(ModelId, &str, bool, i16)] = &[
        (ModelId::AssaultRifleFp, "weapons\\assault rifle\\fp\\fp", true, 0),
        (ModelId::PistolFp, "weapons\\pistol\\fp\\fp", true, 0),
        (ModelId::FragGrenade, "weapons\\frag grenade\\frag grenade", false, 0),
        (ModelId::Elite, "characters\\elite\\elite", false, 0),
        (ModelId::Grunt, "characters\\grunt\\grunt", false, 0),
        (ModelId::Marine, "characters\\marine_armored\\marine_armored", false, 0),
        (ModelId::Warthog, "vehicles\\warthog\\warthog", false, 0),
        (ModelId::Banshee, "vehicles\\banshee\\banshee", false, 0),
        (ModelId::Pelican, "vehicles\\pelican\\pelican", false, 0),
        (ModelId::CovenantDropship, "vehicles\\c_dropship\\c_dropship", false, 0),
        (ModelId::Crewman, "characters\\crewman\\crewman", false, 0),
        (ModelId::Jackal, "characters\\jackal\\jackal", false, 0),
        (ModelId::Captain, "characters\\captain\\captain", false, 0),
        (ModelId::MarineUnarmored, "characters\\marine\\marine", false, 0),
        (ModelId::Cyborg, "characters\\cyborg\\cyborg", false, 0),
        (ModelId::Hunter, "characters\\hunter\\hunter", false, 0),
        (ModelId::Ghost, "vehicles\\ghost\\ghost", false, 0),
        // Sergeant Avery Johnson (`sgt_johnson-100`: iconic cap, mustache, face, bare tattooed arms!)
        (ModelId::SergeantJohnson, "characters\\marine_armored\\marine_armored", false, 100),
        // M808B Scorpion Main Battle Tank (`scorpion_mp` in MP maps, fallback `scorpion` in campaign maps)
        (ModelId::Scorpion, "vehicles\\scorpion\\scorpion_mp\\scorpion_mp", false, 0),
        // Oddball Skull 3P/floor objective model (`weapons\ball\ball`)
        (ModelId::Oddball, "weapons\\ball\\ball", false, 0),
        (ModelId::FloodCombatHuman, "characters\\floodcombat_human\\floodcombat_human", false, 0),
        (ModelId::FloodCombatElite, "characters\\floodcombat elite\\floodcombat elite", false, 0),
        (ModelId::FloodCarrier, "characters\\floodcarrier\\floodcarrier", false, 0),
        (ModelId::FloodInfection, "characters\\flood_infection\\flood_infection", false, 0),
    ];
    let specs = match mode {
        SharedPackMode::Full => full_specs,
        SharedPackMode::FirefightCovenant => ff_cov_specs,
        SharedPackMode::FirefightFlood => ff_flood_specs,
    };

    let mut extracted: Vec<(ModelId, bool, ExtractedModel)> = Vec::new();
    for &(id, path, is_fp_weapon, variant_num) in specs {
        let is_human_npc = matches!(
            id,
            ModelId::Marine | ModelId::MarineUnarmored | ModelId::SergeantJohnson | ModelId::Crewman | ModelId::Captain
        );
        // V2 Visual Fidelity: upgrade Covenant, Flood & Vehicles from Medium LOD 2 -> High LOD 3.
        let lod = if is_fp_weapon || id == ModelId::Cyborg || is_human_npc { 4 } else { 3 };
        let mut model = map.extract_model_with_lod(path, variant_num, lod);
        if model.as_ref().map_or(true, |m| m.triangles.is_empty()) && id == ModelId::Scorpion {
            model = map.extract_model_with_lod("vehicles\\scorpion\\scorpion", variant_num, lod);
        }
        if model.as_ref().map_or(true, |m| m.triangles.is_empty())
            && matches!(id, ModelId::Banshee | ModelId::FloodCarrier)
        {
            if let Some(em) = extra_map {
                model = em.extract_model_with_lod(path, variant_num, lod);
            }
        }
        if let Some(m) = model {
            if !m.triangles.is_empty() {
                extracted.push((id, is_fp_weapon, m));
            }
        }
    }

    let mut textures: Vec<CookedSharedTex> = Vec::new();
    let mut model_tex_maps: Vec<Vec<u16>> = Vec::new();
    let mut shared_tex_cache: BTreeMap<(String, u8), u16> = BTreeMap::new();

    let shared_cyborg_mp = map.decode_bitmap_by_path("characters\\cyborg\\bitmaps\\cyborg multipurpose", 0);
    let shared_crewman_mp = map.decode_bitmap_by_path("characters\\crewman\\bitmaps\\crewman_body_multipurpose", 0);
    let shared_banshee_mp = map
        .decode_bitmap_by_path("vehicles\\banshee\\bitmaps\\banshee multi", 0)
        .or_else(|| extra_map.and_then(|em| em.decode_bitmap_by_path("vehicles\\banshee\\bitmaps\\banshee multi", 0)));
    let shared_ghost_mp = map
        .decode_bitmap_by_path("vehicles\\ghost\\bitmaps\\ghost multi", 0)
        .or_else(|| extra_map.and_then(|em| em.decode_bitmap_by_path("vehicles\\ghost\\bitmaps\\ghost multi", 0)));
    for &(id, is_fp_weapon, ref m) in &extracted {
        let mut s_to_t = vec![u16::MAX; m.shaders.len()];
        let mut used_sh = vec![false; m.shaders.len()];
        for t in &m.triangles {
            if t.shader_index < used_sh.len() {
                used_sh[t.shader_index] = true;
            }
        }
        let mut hero_256_used = false;
        for (si, sh) in m.shaders.iter().enumerate() {
            if !used_sh[si] {
                continue;
            }
            let is_human_marine = matches!(id, ModelId::Marine | ModelId::MarineUnarmored | ModelId::SergeantJohnson | ModelId::Captain);
            let tint_tag = if id == ModelId::Cyborg {
                1u8
            } else if id == ModelId::Crewman {
                2u8
            } else if is_human_marine {
                3u8
            } else if id == ModelId::Banshee {
                4u8
            } else if id == ModelId::Ghost {
                5u8
            } else {
                0u8
            };
            let cache_k = (sh.path.to_ascii_lowercase(), tint_tag);
            if !cache_k.0.is_empty() {
                if let Some(&existing_ti) = shared_tex_cache.get(&cache_k) {
                    s_to_t[si] = existing_ti;
                    continue;
                }
            }
            if let Some(bm) = &sh.bitmap {
                if bm.width > 0 && bm.height > 0 && !bm.rgba.is_empty() {
                    let preset = map_shader_preset(sh.surface_kind) as u8;
                    let tex_idx = textures.len() as u16;
                    let mut tinted_rgba: Option<Vec<u8>> = None;
                    if id == ModelId::Cyborg {
                        let slow = sh.path.to_ascii_lowercase();
                        let mut buf = bm.rgba.clone();
                        if slow.contains("visor") {
                            for (pi, px) in buf.chunks_exact_mut(4).enumerate() {
                                let py = (pi as u32) / bm.width.max(1);
                                let grad = 1.0 - (py as f32 / bm.height.max(1) as f32) * 0.25;
                                let lum = (px[0] as f32 * 0.30 + px[1] as f32 * 0.59 + px[2] as f32 * 0.11) / 255.0;
                                let hi = (0.55 + lum * 0.65) * grad;
                                px[0] = (232.0 * hi + 18.0).clamp(0.0, 255.0) as u8;
                                px[1] = (176.0 * hi + 10.0).clamp(0.0, 255.0) as u8;
                                px[2] = (46.0 * hi + 4.0).clamp(0.0, 255.0) as u8;
                                px[3] = 255;
                            }
                            tinted_rgba = Some(buf);
                        } else if preset == pack_format::SurfacePreset::Additive as u8 || slow.contains("light shield") {
                            // Retail `light shield` & `light shield generator` (`schi` additive emitter LEDs):
                            // zero out the surrounding green atlas padding outside the top-right LED box so
                            // linear filtering / mipmaps NEVER bleed a flat green square onto the Spartan's back!
                            let bw = bm.width.max(1);
                            let bh = bm.height.max(1);
                            for (pi, px) in buf.chunks_exact_mut(4).enumerate() {
                                let x = (pi as u32) % bw;
                                let y = (pi as u32) / bw;
                                let u = (x as f32) / (bw as f32);
                                let v = (y as f32) / (bh as f32);
                                if u < 0.875 || v > 0.125 || (px[1] > px[2].saturating_add(8) && px[0] < 120) {
                                    px[0] = 0;
                                    px[1] = 0;
                                    px[2] = 0;
                                    px[3] = 0;
                                } else {
                                    // Keep only genuine bright LED pixels (suppress dark box pixels cleanly for additive blend)
                                    let mx = px[0].max(px[1]).max(px[2]);
                                    if mx < 80 {
                                        px[0] = 0;
                                        px[1] = 0;
                                        px[2] = 0;
                                        px[3] = 0;
                                    } else {
                                        px[3] = mx;
                                    }
                                }
                            }
                            tinted_rgba = Some(buf);
                        } else if slow.contains("armor") {
                            for (pi, px) in buf.chunks_exact_mut(4).enumerate() {
                                let lum = (px[0] as f32 * 0.30 + px[1] as f32 * 0.59 + px[2] as f32 * 0.11) / 255.0;
                                let mask = if let Some(ref mp) = shared_cyborg_mp {
                                    if mp.width == bm.width && mp.height == bm.height && pi * 4 + 3 < mp.rgba.len() {
                                        let ma = mp.rgba[pi * 4 + 3] as f32 / 255.0;
                                        let mb = mp.rgba[pi * 4 + 2] as f32 / 255.0;
                                        if ma > 0.05 { ma } else { (mb * 1.15).clamp(0.0, 1.0) }
                                    } else if lum > 0.26 { 1.0 } else { 0.0 }
                                } else if lum > 0.26 { 1.0 } else { 0.0 };
                                let suit_r = (px[0] as f32 * 0.65 + 6.0).min(110.0);
                                let suit_g = (px[1] as f32 * 0.68 + 7.0).min(115.0);
                                let suit_b = (px[2] as f32 * 0.72 + 8.0).min(120.0);
                                let arm_r = (lum * 138.0 + 18.0).min(255.0);
                                let arm_g = (lum * 168.0 + 24.0).min(255.0);
                                let arm_b = (lum * 86.0 + 12.0).min(255.0);
                                px[0] = (suit_r * (1.0 - mask) + arm_r * mask).clamp(0.0, 255.0) as u8;
                                px[1] = (suit_g * (1.0 - mask) + arm_g * mask).clamp(0.0, 255.0) as u8;
                                px[2] = (suit_b * (1.0 - mask) + arm_b * mask).clamp(0.0, 255.0) as u8;
                                px[3] = 255;
                            }
                            tinted_rgba = Some(buf);
                        }
                    } else if id == ModelId::Crewman {
                        let slow = sh.path.to_ascii_lowercase();
                        if slow.contains("crewman_body") && !slow.contains("flesh") {
                            let mut buf = bm.rgba.clone();
                            for (pi, px) in buf.chunks_exact_mut(4).enumerate() {
                                let lum = (px[0] as f32 * 0.30 + px[1] as f32 * 0.59 + px[2] as f32 * 0.11) / 255.0;
                                let mask = if let Some(ref mp) = shared_crewman_mp {
                                    if mp.width == bm.width && mp.height == bm.height && pi * 4 + 3 < mp.rgba.len() {
                                        let ma = mp.rgba[pi * 4 + 3] as f32 / 255.0;
                                        let mb = mp.rgba[pi * 4 + 2] as f32 / 255.0;
                                        if ma > 0.05 { ma } else { (mb * 1.15).clamp(0.0, 1.0) }
                                    } else if lum > 0.45 { 0.85 } else { 0.0 }
                                } else if lum > 0.45 { 0.85 } else { 0.0 };
                                // Authentic Halo CE Cryo Tech yellow-ochre jumpsuit (`a10` Cryo Bay!)
                                let base_r = (px[0] as f32 * 0.90).min(230.0);
                                let base_g = (px[1] as f32 * 0.90).min(230.0);
                                let base_b = (px[2] as f32 * 0.90).min(230.0);
                                let u_r = (lum * 205.0 + 16.0).min(245.0);
                                let u_g = (lum * 172.0 + 12.0).min(230.0);
                                let u_b = (lum * 72.0 + 8.0).min(160.0);
                                px[0] = (base_r * (1.0 - mask) + u_r * mask).clamp(0.0, 255.0) as u8;
                                px[1] = (base_g * (1.0 - mask) + u_g * mask).clamp(0.0, 255.0) as u8;
                                px[2] = (base_b * (1.0 - mask) + u_b * mask).clamp(0.0, 255.0) as u8;
                                px[3] = 255;
                            }
                            tinted_rgba = Some(buf);
                        }
                    } else if is_human_marine {
                        // Crisp Halo CE human NPC clarity: clean warm skin tones on faces & rich metallic contrast on UNSC armor!
                        let slow = sh.path.to_ascii_lowercase();
                        let mut buf = bm.rgba.clone();
                        let is_face = slow.contains("face") || slow.contains("head") || slow.contains("eyes") || slow.contains("captain");
                        let is_armor = slow.contains("marine_helmet") || slow.contains("marine_torso") || slow.contains("marine_arms") || slow.contains("marine_legs");
                        if is_face {
                            for px in buf.chunks_exact_mut(4) {
                                px[0] = ((px[0] as f32 * 1.18 + 14.0).min(255.0)) as u8;
                                px[1] = ((px[1] as f32 * 1.15 + 11.0).min(255.0)) as u8;
                                px[2] = ((px[2] as f32 * 1.12 + 8.0).min(255.0)) as u8;
                                px[3] = 255;
                            }
                            tinted_rgba = Some(buf);
                        } else if is_armor {
                            for px in buf.chunks_exact_mut(4) {
                                // Subtle UNSC metallic sheen & shadow lift so Marines read cleanly on bright beaches & dark hangars
                                let lum = px[0] as f32 * 0.30 + px[1] as f32 * 0.59 + px[2] as f32 * 0.11;
                                let spec = ((lum - 115.0).max(0.0) * 0.28).min(38.0);
                                px[0] = ((px[0] as f32 * 1.16 + 14.0 + spec).min(255.0)) as u8;
                                px[1] = ((px[1] as f32 * 1.22 + 16.0 + spec).min(255.0)) as u8;
                                px[2] = ((px[2] as f32 * 1.15 + 14.0 + spec).min(255.0)) as u8;
                                px[3] = 255;
                            }
                            tinted_rgba = Some(buf);
                        }
                    } else if id == ModelId::Banshee {
                        // Retail `banshee.soso` layers `banshee multi` (green=self-illum cockpit/vents, blue=metallic violet reflection)
                        // over the base hull albedo; bake the iridescent Covenant purple lift + glowing plasma accents cleanly into 256px CLUT8!
                        let mut buf = bm.rgba.clone();
                        for (pi, px) in buf.chunks_exact_mut(4).enumerate() {
                            let (mut illum, mut refl) = (0.0f32, 0.35f32);
                            if let Some(ref mp) = shared_banshee_mp {
                                if mp.width == bm.width && mp.height == bm.height && pi * 4 + 2 < mp.rgba.len() {
                                    illum = mp.rgba[pi * 4 + 1] as f32 / 255.0;
                                    refl = mp.rgba[pi * 4 + 2] as f32 / 255.0;
                                }
                            }
                            let r = px[0] as f32 * 1.18 + refl * 34.0 + illum * 45.0;
                            let g = px[1] as f32 * 1.10 + refl * 18.0 + illum * 105.0;
                            let b = px[2] as f32 * 1.24 + refl * 52.0 + illum * 125.0;
                            px[0] = r.clamp(0.0, 255.0) as u8;
                            px[1] = g.clamp(0.0, 255.0) as u8;
                            px[2] = b.clamp(0.0, 255.0) as u8;
                            px[3] = 255;
                        }
                        tinted_rgba = Some(buf);
                    } else if id == ModelId::Ghost {
                        // Retail `ghost hull metal` / `ghost hull diffuse shine` / `ghost self illuminated`:
                        // `ghost multi` stores cubemap metallic reflection mask in RED and self-illum vents in GREEN!
                        // Bake vibrant glossy Covenant royal-purple hull sheen + bright brushed silver-grey inner intake
                        // wings + glowing cyan-blue plasma vents into 256px CLUT8 (1:1 retail Halo CE Ghost look!).
                        let mut buf = bm.rgba.clone();
                        for (pi, px) in buf.chunks_exact_mut(4).enumerate() {
                            let (mut refl, mut illum) = (0.30f32, 0.0f32);
                            if let Some(ref mp) = shared_ghost_mp {
                                if mp.width == bm.width && mp.height == bm.height && pi * 4 + 2 < mp.rgba.len() {
                                    refl = mp.rgba[pi * 4] as f32 / 255.0;
                                    illum = mp.rgba[pi * 4 + 1] as f32 / 255.0;
                                }
                            }
                            let br = px[0] as f32;
                            let bg = px[1] as f32;
                            let bb = px[2] as f32;
                            // Distinguish purple Covenant hull panels from brushed silver-grey inner intake wings
                            let is_purple = bb > bg + 5.0 && br > bg + 2.0;
                            let (mut r, mut g, mut b) = if is_purple {
                                (
                                    br * 1.56 + refl * 62.0 + 6.0,
                                    bg * 1.06 + refl * 16.0,
                                    bb * 1.62 + refl * 86.0 + 10.0,
                                )
                            } else {
                                // Brushed metallic silver/gunmetal wings & engine housing
                                (
                                    br * 1.38 + refl * 64.0 + 6.0,
                                    bg * 1.38 + refl * 66.0 + 6.0,
                                    bb * 1.42 + refl * 72.0 + 8.0,
                                )
                            };
                            if illum > 0.04 {
                                r += illum * 42.0;
                                g += illum * 155.0;
                                b += illum * 225.0;
                            }
                            px[0] = r.clamp(0.0, 255.0) as u8;
                            px[1] = g.clamp(0.0, 255.0) as u8;
                            px[2] = b.clamp(0.0, 255.0) as u8;
                            px[3] = 255;
                        }
                        tinted_rgba = Some(buf);
                    }
                    let src_rgba = tinted_rgba.as_deref().unwrap_or(&bm.rgba);
                    // V6A: Upgrade primary hero hull/armor texture to 256x256 mipmapped PsmT8 on Spartans, Elites, Warthogs & Ghosts!
                    let slow_dim = sh.path.to_ascii_lowercase();
                    let want_hero_256 = !hero_256_used
                        && bm.width >= 256
                        && bm.height >= 256
                        && preset == pack_format::SurfacePreset::Opaque as u8
                        && match id {
                            ModelId::Cyborg => slow_dim.contains("armor"),
                            ModelId::Elite => slow_dim.contains("elite") && !slow_dim.contains("eye"),
                            ModelId::Warthog => slow_dim.contains("warthog")
                                && !slow_dim.contains("tire")
                                && !slow_dim.contains("decal")
                                && !slow_dim.contains("gauge")
                                && !slow_dim.contains("glass")
                                && !slow_dim.contains("chain"),
                            ModelId::Ghost => slow_dim.contains("ghost") && !slow_dim.contains("seat"),
                            ModelId::Banshee => slow_dim.contains("banshee"),
                            ModelId::Scorpion => slow_dim.contains("scorpion") && !slow_dim.contains("tread"),
                            _ => false,
                        };
                    let dim: u16 = if want_hero_256 {
                        hero_256_used = true;
                        256
                    } else if is_fp_weapon {
                        128
                    } else {
                        128
                    };
                    let is_cutout = preset == pack_format::SurfacePreset::AlphaTest as u8;
                    let (ct, _) = cook_texture_clut8_mipmapped(src_rgba, bm.width, bm.height, dim, dim, is_cutout);
                    textures.push(CookedSharedTex {
                        width: ct.width,
                        height: ct.height,
                        bpp: 8,
                        preset,
                        mip_count: ct.mip_count,
                        palette_bytes: bytemuck::cast_slice(&ct.palette_abgr).to_vec(),
                        pixel_bytes: ct.swizzled_pixels,
                    });
                    s_to_t[si] = tex_idx;
                    if !cache_k.0.is_empty() {
                        shared_tex_cache.insert(cache_k, tex_idx);
                    }
                }
            }
        }
        model_tex_maps.push(s_to_t);
    }

    let mut buf = Vec::with_capacity(512 * 1024);
    buf.resize(std::mem::size_of::<SharedPackHeader>(), 0);
    align16(&mut buf);

    let models_offset = buf.len() as u32;
    let mut pack_models = vec![PackModel::default(); extracted.len()];
    buf.resize(buf.len() + pack_models.len() * std::mem::size_of::<PackModel>(), 0);
    align16(&mut buf);

    let textures_offset = if textures.is_empty() { 0 } else { buf.len() as u32 };
    let mut pack_textures = vec![PackModelTexture::default(); textures.len()];
    buf.resize(buf.len() + pack_textures.len() * std::mem::size_of::<PackModelTexture>(), 0);
    align16(&mut buf);

    let mut texture_vram_bytes = 0usize;
    for (ti, tx) in textures.iter().enumerate() {
        align16(&mut buf);
        let palette_offset = buf.len() as u32;
        buf.extend_from_slice(&tx.palette_bytes);
        align16(&mut buf);
        let pixels_offset = buf.len() as u32;
        buf.extend_from_slice(&tx.pixel_bytes);
        texture_vram_bytes += tx.pixel_bytes.len();
        let mut pad = [0u8; 14];
        pad[0] = tx.mip_count;
        pack_textures[ti] = PackModelTexture {
            width: tx.width,
            height: tx.height,
            palette_offset,
            pixels_offset,
            pixel_bytes: tx.pixel_bytes.len() as u32,
            bpp: tx.bpp,
            preset: tx.preset,
            _pad: pad,
        };
    }

    let mut model_summary = Vec::new();
    let mut anim_table_cache: BTreeMap<(String, usize, bool), (u32, u32)> = BTreeMap::new();
    for (mi, (id, _is_fp, m)) in extracted.iter().enumerate() {
        // Compute quantization bounding box for the whole model
        let mut mn = [f32::INFINITY; 3];
        let mut mx = [f32::NEG_INFINITY; 3];
        for t in &m.triangles {
            for v in &t.verts {
                for k in 0..3 {
                    if v.pos[k] < mn[k] { mn[k] = v.pos[k]; }
                    if v.pos[k] > mx[k] { mx[k] = v.pos[k]; }
                }
            }
        }
        let center = [(mn[0] + mx[0]) * 0.5, (mn[1] + mx[1]) * 0.5, (mn[2] + mx[2]) * 0.5];
        // V5 Uniform scale preserves exact unit-length orthonormal normals through PSP GE Model + Bone matrices!
        let max_s = ((mx[0] - mn[0]) * 0.5)
            .max((mx[1] - mn[1]) * 0.5)
            .max((mx[2] - mn[2]) * 0.5)
            .max(1e-4);
        let scale = [max_s, max_s, max_s];

        // Emit skeleton nodes
        align16(&mut buf);
        let nodes_offset = buf.len() as u32;
        for n in &m.nodes {
            let pn = PackBoneNode {
                parent: n.parent,
                _pad: 0,
                pos: n.pos,
                rot: n.rot,
            };
            buf.extend_from_slice(bytemuck::bytes_of(&pn));
        }

        // Vertex-cluster dense legacy models (> 1,000 tris) for PSP 480x272 screen,
        // EXCEPT Spartans (`ModelId::Cyborg`), which keep 100% of Bungie's watertight authored
        // triangles so helmets, visors, chests, and arms have zero missing-polygon gaps!
        let filtered_tris: Vec<ModelTriangle> = if *id != ModelId::Cyborg && m.triangles.len() > 260 {
            let extent = scale[0].max(scale[1]).max(scale[2]);
            let grid_res = if *_is_fp { 18.0 } else { 18.0 };
            let inv = grid_res / extent.max(1e-4);
            m.triangles
                .iter()
                .filter(|t| {
                    let q = |p: [f32; 3]| ((p[0]*inv).round() as i32, (p[1]*inv).round() as i32, (p[2]*inv).round() as i32);
                    let a = q(t.verts[0].pos);
                    let b = q(t.verts[1].pos);
                    let c = q(t.verts[2].pos);
                    a != b && b != c && a != c
                })
                .cloned()
                .collect()
        } else {
            m.triangles.clone()
        };

        // Extract real Bungie Halo CE `antr` skeletal animation clips for characters
        let antr_path = match *id {
            ModelId::Elite => Some(r"characters\elite\elite"),
            ModelId::Grunt => Some(r"characters\grunt\grunt"),
            ModelId::Marine | ModelId::MarineUnarmored | ModelId::SergeantJohnson => Some(r"characters\marine\marine"),
            ModelId::Crewman => Some(r"characters\crewman\crewman"),
            ModelId::Jackal => Some(r"characters\jackal\jackal"),
            ModelId::Captain => Some(r"characters\captain\captain"),
            ModelId::Cyborg => Some(r"characters\cyborg\cyborg"),
            ModelId::Hunter => Some(r"characters\hunter\hunter"),
            ModelId::FloodCombatHuman => Some(r"characters\floodcombat_human\floodcombat_human"),
            ModelId::FloodCombatElite => Some(r"characters\floodcombat elite\floodcombat elite"),
            ModelId::FloodCarrier => Some(r"characters\floodcarrier\floodcarrier"),
            ModelId::FloodInfection => Some(r"characters\flood_infection\flood_infection"),
            _ => None,
        };
        let prefer_unarmed = matches!(*id, ModelId::Crewman | ModelId::Captain);
        let mut anim_clips = antr_path
            .map(|ap| extract_character_anims_styled(map, ap, m.nodes.len(), prefer_unarmed))
            .unwrap_or_default();
        if anim_clips.is_empty() && *id == ModelId::FloodCarrier {
            if let (Some(ap), Some(em)) = (antr_path, extra_map) {
                anim_clips = extract_character_anims_styled(em, ap, m.nodes.len(), prefer_unarmed);
            }
        }
        if anim_clips.is_empty() && matches!(*id, ModelId::Crewman | ModelId::Marine | ModelId::MarineUnarmored | ModelId::SergeantJohnson) {
            anim_clips = extract_character_anims_styled(map, r"characters\marine\marine", m.nodes.len(), prefer_unarmed);
        }
        let is_skinned = !anim_clips.is_empty() && !m.nodes.is_empty();

        // Group triangles by (shader, articulated_group), then split each group by <= 8 bones (Step 3.3!).
        // - `ModelId::Scorpion`: hull (`0`), turret (`1`: nodes 7..=8), and 90mm cannon/MG (`2`: nodes 9..=10)
        // - `ModelId::Banshee`: hull (`0`), hinged canopy `frame cab` (`1`: node 1), left rudder (`2`: node 2),
        //   and right rudder (`3`: node 3) for exact retail `stand closing`/`opening` + ±30° `vehicle steering`!
        // - `ModelId::Warthog`: hull (`0`), LAAG turret mount+chain (`1`: nodes 1,7), pitching gun body (`2`: node 8),
        //   spinning tri-barrels (`3`: node 13), and all 4 rolling/steering tires (`4=FL 15`, `5=FR 17`, `6=RL 14`, `7=RR 16`)!
        // - `ModelId::Spirit`: hull (`0`), hinged bay doors (`1=left node 1`, `2=right node 2`, ±67.5° `stand opening`)!
        let part_group = |t: &ModelTriangle| -> u8 {
            if *id == ModelId::Scorpion {
                let n0 = t.verts[0].node0;
                if n0 == 9 || n0 == 10 {
                    2
                } else if n0 == 7 || n0 == 8 {
                    1
                } else {
                    0
                }
            } else if *id == ModelId::Banshee {
                let mut n = t.verts[0].node0;
                if n == 0 {
                    let n1 = t.verts[1].node0;
                    let n2 = t.verts[2].node0;
                    if n1 != 0 && n1 == n2 {
                        n = n1;
                    }
                }
                match n {
                    1 => 1,
                    2 => 2,
                    3 => 3,
                    _ => 0,
                }
            } else if *id == ModelId::Warthog {
                let mut n = t.verts[0].node0;
                if n == 0 {
                    let n1 = t.verts[1].node0;
                    let n2 = t.verts[2].node0;
                    if n1 != 0 && n1 == n2 {
                        n = n1;
                    }
                }
                match n {
                    1 | 7 => 1,  // `frame gun mount base`, `frame chain`
                    8 => 2,      // `frame gun`
                    13 => 3,     // `frame barrels`
                    15 => 4,     // `frame left front tire`
                    17 => 5,     // `frame right front tire`
                    14 => 6,     // `frame left back tire`
                    16 => 7,     // `frame right back tire`
                    _ => 0,
                }
            } else if *id == ModelId::CovenantDropship {
                let mut n = t.verts[0].node0;
                if n == 0 {
                    let n1 = t.verts[1].node0;
                    let n2 = t.verts[2].node0;
                    if n1 != 0 && n1 == n2 {
                        n = n1;
                    }
                }
                match n {
                    1 => 1, // `frame bay_door_left`
                    2 => 2, // `frame bay_door_right`
                    _ => 0,
                }
            } else {
                0
            }
        };
        let mut by_shader: BTreeMap<(usize, u8), Vec<&ModelTriangle>> = BTreeMap::new();
        for t in &filtered_tris {
            by_shader.entry((t.shader_index, part_group(t))).or_default().push(t);
        }

        let mut parts = Vec::new();
        for ((sh_idx, tgroup), tris) in by_shader {
            let tex_idx = model_tex_maps[mi].get(sh_idx).copied().unwrap_or(u16::MAX);
            let preset = m
                .shaders
                .get(sh_idx)
                .map(|s| map_shader_preset(s.surface_kind) as u8)
                .unwrap_or(0);
            let extra_flag = pack_format::part_group_to_flags(tgroup);
            let split = split_tris_by_max_bones(&tris, MAX_GE_BONES_PER_PART);
            for (bones_vec, part_tris) in split {
                align16(&mut buf);
                let v_off = buf.len() as u32;
                for t in &part_tris {
                    // Fallback face normal only if vertex normal is degenerate
                    let e1 = [
                        t.verts[1].pos[0] - t.verts[0].pos[0],
                        t.verts[1].pos[1] - t.verts[0].pos[1],
                        t.verts[1].pos[2] - t.verts[0].pos[2],
                    ];
                    let e2 = [
                        t.verts[2].pos[0] - t.verts[0].pos[0],
                        t.verts[2].pos[1] - t.verts[0].pos[1],
                        t.verts[2].pos[2] - t.verts[0].pos[2],
                    ];
                    // Fallback outward face normal (Halo front faces are CW -> `cross(e2, e1)` points outward!)
                    let fnx = e2[1] * e1[2] - e2[2] * e1[1];
                    let fny = e2[2] * e1[0] - e2[0] * e1[2];
                    let fnz = e2[0] * e1[1] - e2[1] * e1[0];
                    let fnl = (fnx * fnx + fny * fny + fnz * fnz).sqrt();
                    let fnorm = if fnl > 1e-6 { [fnx / fnl, fny / fnl, fnz / fnl] } else { [0.0, 0.0, 1.0] };

                    let du = crate::non_negative_uv_shift(
                        [t.verts[0].uv[0], t.verts[1].uv[0], t.verts[2].uv[0]],
                        31.9,
                        16.0,
                    );
                    let dv = crate::non_negative_uv_shift(
                        [t.verts[0].uv[1], t.verts[1].uv[1], t.verts[2].uv[1]],
                        31.9,
                        16.0,
                    );
                    for v in &t.verts {
                        // V5 Hardware Lighting: emit Bungie's exact Xbox 11-11-10 authored smooth/crease vertex normals!
                        let vnl = (v.normal[0] * v.normal[0] + v.normal[1] * v.normal[1] + v.normal[2] * v.normal[2]).sqrt();
                        let n = if vnl > 0.2 {
                            [v.normal[0] / vnl, v.normal[1] / vnl, v.normal[2] / vnl]
                        } else {
                            fnorm
                        };
                        let qnx = (n[0] * 127.0).round().clamp(-127.0, 127.0) as i8;
                        let qny = (n[1] * 127.0).round().clamp(-127.0, 127.0) as i8;
                        let qnz = (n[2] * 127.0).round().clamp(-127.0, 127.0) as i8;
                        // Subtle bright base tint (0.86..1.0) so hardware GE lights drive full directional shading
                        // while CPU near-clip fallback still has gentle ambient shading!
                        let ao = ((0.86 + 0.14 * (n[2] * 0.5 + 0.5)).clamp(0.84, 1.0) * 255.0) as u8;
                        let col565 = rgb_to_psp5650(ao, ao, ao);

                        let q = quantize_pos(v.pos, center, scale);
                        let u = ((v.uv[0] - du).clamp(0.0, 31.99) * 1024.0).round() as i16;
                        let vv = ((v.uv[1] - dv).clamp(0.0, 31.99) * 1024.0).round() as i16;
                        if is_skinned {
                            let mut weights = [0u8; 8];
                            let l0 = bones_vec.iter().position(|&b| b == v.node0).unwrap_or(0).min(7);
                            let l1 = bones_vec.iter().position(|&b| b == v.node1).unwrap_or(l0).min(7);
                            let w0 = ((v.weight0.clamp(0.0, 1.0) * 128.0).round() as u8).min(128);
                            let w1 = 128u8.saturating_sub(w0);
                            if l0 == l1 {
                                weights[l0] = 128;
                            } else {
                                weights[l0] = w0;
                                weights[l1] = w1;
                            }
                            let sv = PackLitSkinnedVertex {
                                weights,
                                u,
                                v: vv,
                                color: col565,
                                nx: qnx,
                                ny: qny,
                                nz: qnz,
                                _pad: 0,
                                x: q[0],
                                y: q[1],
                                z: q[2],
                            };
                            buf.extend_from_slice(bytemuck::bytes_of(&sv));
                        } else {
                            let pv = PackLitVertex {
                                u,
                                v: vv,
                                color565: col565,
                                nx: qnx,
                                ny: qny,
                                nz: qnz,
                                _pad: 0,
                                x: q[0],
                                y: q[1],
                                z: q[2],
                            };
                            buf.extend_from_slice(bytemuck::bytes_of(&pv));
                        }
                    }
                }
                let mut bones_arr = [0u8; 8];
                for (bi, &b) in bones_vec.iter().take(8).enumerate() {
                    bones_arr[bi] = b;
                }
                parts.push(PackModelPart {
                    texture_index: tex_idx,
                    preset,
                    bone_count: bones_vec.len().min(8) as u8,
                    bones: bones_arr,
                    vertices_offset: v_off,
                    vertex_count: (part_tris.len() * 3) as u32,
                    flags: (if is_skinned { PART_FLAG_SKINNED } else { 0 }) | PART_FLAG_NORMALS | extra_flag,
                    _pad: [0; 2],
                });
            }
        }

        align16(&mut buf);
        let parts_offset = buf.len() as u32;
        buf.extend_from_slice(bytemuck::cast_slice(&parts));

        // Emit cooked `antr` skeletal animation clips (`PackAnimClip` + `PackBonePose`),
        // deduplicating identical animation tables shared across Marine / MarineUnarmored / SergeantJohnson!
        let anim_cache_key = antr_path.map(|ap| (ap.to_string(), m.nodes.len(), prefer_unarmed));
        let (anims_offset, anim_count_u32) = if let Some(ref key) = anim_cache_key {
            if let Some(&(cached_off, cached_cnt)) = anim_table_cache.get(key) {
                (cached_off, cached_cnt)
            } else {
                let mut pack_clips = Vec::with_capacity(anim_clips.len());
                for cl in &anim_clips {
                    align16(&mut buf);
                    let poses_offset = buf.len() as u32;
                    for bp in &cl.poses {
                        let pb = PackBonePose { rot: bp.rot, pos: bp.pos };
                        buf.extend_from_slice(bytemuck::bytes_of(&pb));
                    }
                    pack_clips.push(PackAnimClip {
                        clip_kind: cl.clip_kind,
                        frame_count: cl.frame_count as u8,
                        node_count: cl.node_count as u8,
                        fps: cl.fps,
                        looping: if cl.looping { 1 } else { 0 },
                        _pad: [0; 3],
                        poses_offset,
                        _pad2: 0,
                    });
                }
                let off = if pack_clips.is_empty() {
                    0
                } else {
                    align16(&mut buf);
                    let o = buf.len() as u32;
                    buf.extend_from_slice(bytemuck::cast_slice(&pack_clips));
                    o
                };
                let cnt = pack_clips.len() as u32;
                anim_table_cache.insert(key.clone(), (off, cnt));
                (off, cnt)
            }
        } else {
            (0u32, 0u32)
        };

        // Emit simplified distant LOD (`lod1`: ~25% tris) for non-FP characters & vehicles.
        // Characters keep full PSP GE hardware 8-bone skinning (`PART_FLAG_SKINNED`) so distant
        // Marines, Grunts, Elites, Jackals, and Spartans animate naturally instead of freezing in T-pose!
        let (lod1_part_count, lod1_parts_offset, lod1_triangles, lod1_min_px) = if !*_is_fp && filtered_tris.len() >= 80 {
            // For Spartans, prefer Bungie's watertight authored low-detail LOD1 mesh over triangle-dropping simplification!
            let simp_tris = if *id == ModelId::Cyborg {
                map.extract_model_with_lod("characters\\cyborg\\cyborg", 0, 1)
                    .filter(|lm| !lm.triangles.is_empty() && lm.nodes.len() == m.nodes.len())
                    .map(|lm| lm.triangles)
                    .unwrap_or_else(|| crate::lod_simplify::simplify_model_triangles(&filtered_tris, 0.45))
            } else {
                crate::lod_simplify::simplify_model_triangles(&filtered_tris, 0.25)
            };
            let mut lod1_by_sh: BTreeMap<(usize, u8), Vec<&ModelTriangle>> = BTreeMap::new();
            for t in &simp_tris {
                lod1_by_sh.entry((t.shader_index, part_group(t))).or_default().push(t);
            }
            let mut lod1_parts: Vec<PackModelPart> = Vec::new();
            for ((sh_idx, tgroup), tris_list) in lod1_by_sh {
                let tex_idx = model_tex_maps[mi].get(sh_idx).copied().unwrap_or(u16::MAX);
                let preset = m.shaders.get(sh_idx).map(|sh| map_shader_preset(sh.surface_kind) as u8).unwrap_or(0);
                let l1_extra_flag = pack_format::part_group_to_flags(tgroup);
                let subparts = if is_skinned {
                    split_tris_by_max_bones(&tris_list, MAX_GE_BONES_PER_PART)
                } else {
                    vec![(Vec::new(), tris_list)]
                };
                for (bones_vec, part_tris) in subparts {
                    align16(&mut buf);
                    let v_off = buf.len() as u32;
                    for t in &part_tris {
                        let e1 = [t.verts[1].pos[0] - t.verts[0].pos[0], t.verts[1].pos[1] - t.verts[0].pos[1], t.verts[1].pos[2] - t.verts[0].pos[2]];
                        let e2 = [t.verts[2].pos[0] - t.verts[0].pos[0], t.verts[2].pos[1] - t.verts[0].pos[1], t.verts[2].pos[2] - t.verts[0].pos[2]];
                        let fnx = e2[1] * e1[2] - e2[2] * e1[1];
                        let fny = e2[2] * e1[0] - e2[0] * e1[2];
                        let fnz = e2[0] * e1[1] - e2[1] * e1[0];
                        let fnl = (fnx * fnx + fny * fny + fnz * fnz).sqrt();
                        let fnorm = if fnl > 1e-6 { [fnx / fnl, fny / fnl, fnz / fnl] } else { [0.0, 0.0, 1.0] };
                        let du = crate::non_negative_uv_shift(
                            [t.verts[0].uv[0], t.verts[1].uv[0], t.verts[2].uv[0]],
                            31.9,
                            16.0,
                        );
                        let dv = crate::non_negative_uv_shift(
                            [t.verts[0].uv[1], t.verts[1].uv[1], t.verts[2].uv[1]],
                            31.9,
                            16.0,
                        );
                        for v in &t.verts {
                            let vnl = (v.normal[0] * v.normal[0] + v.normal[1] * v.normal[1] + v.normal[2] * v.normal[2]).sqrt();
                            let n = if vnl > 0.2 {
                                [v.normal[0] / vnl, v.normal[1] / vnl, v.normal[2] / vnl]
                            } else {
                                fnorm
                            };
                            let qnx = (n[0] * 127.0).round().clamp(-127.0, 127.0) as i8;
                            let qny = (n[1] * 127.0).round().clamp(-127.0, 127.0) as i8;
                            let qnz = (n[2] * 127.0).round().clamp(-127.0, 127.0) as i8;
                            let ao = ((0.86 + 0.14 * (n[2] * 0.5 + 0.5)).clamp(0.84, 1.0) * 255.0) as u8;
                            let col565 = rgb_to_psp5650(ao, ao, ao);
                            let q = quantize_pos(v.pos, center, scale);
                            let u = ((v.uv[0] - du).clamp(0.0, 31.99) * 1024.0).round() as i16;
                            let vv = ((v.uv[1] - dv).clamp(0.0, 31.99) * 1024.0).round() as i16;
                            if is_skinned {
                                let mut weights = [0u8; 8];
                                let l0 = bones_vec.iter().position(|&b| b == v.node0).unwrap_or(0).min(7);
                                let l1 = bones_vec.iter().position(|&b| b == v.node1).unwrap_or(l0).min(7);
                                let w0 = (v.weight0.clamp(0.0, 1.0) * 128.0).round() as u8;
                                let w1 = 128u8.saturating_sub(w0);
                                if l0 == l1 {
                                    weights[l0] = 128;
                                } else {
                                    weights[l0] = w0;
                                    weights[l1] = w1;
                                }
                                let sv = PackLitSkinnedVertex {
                                    weights, u, v: vv, color: col565,
                                    nx: qnx, ny: qny, nz: qnz, _pad: 0,
                                    x: q[0], y: q[1], z: q[2],
                                };
                                buf.extend_from_slice(bytemuck::bytes_of(&sv));
                            } else {
                                let pv = PackLitVertex {
                                    u, v: vv, color565: col565,
                                    nx: qnx, ny: qny, nz: qnz, _pad: 0,
                                    x: q[0], y: q[1], z: q[2],
                                };
                                buf.extend_from_slice(bytemuck::bytes_of(&pv));
                            }
                        }
                    }
                    let mut bones_arr = [0u8; 8];
                    for (bi, &b) in bones_vec.iter().take(8).enumerate() {
                        bones_arr[bi] = b;
                    }
                    lod1_parts.push(PackModelPart {
                        texture_index: tex_idx,
                        preset,
                        bone_count: bones_vec.len().min(8) as u8,
                        bones: bones_arr,
                        vertices_offset: v_off,
                        vertex_count: (part_tris.len() * 3) as u32,
                        flags: (if is_skinned { PART_FLAG_SKINNED } else { 0 }) | PART_FLAG_NORMALS | l1_extra_flag,
                        _pad: [0; 2],
                    });
                }
            }
            align16(&mut buf);
            let l1_off = buf.len() as u32;
            buf.extend_from_slice(bytemuck::cast_slice(&lod1_parts));
            // Use Halo CE low-detail cutoff (scaled 480p -> 272p PSP), clamped to clean range [22..38 px]
            let halo_cut = m.detail_cutoff_pixels[1].max(m.detail_cutoff_pixels[2] * 0.5) * (272.0 / 480.0);
            let min_px = if halo_cut >= 10.0 { halo_cut.clamp(18.0, 38.0) } else { 24.0 };
            (lod1_parts.len() as u32, l1_off, simp_tris.len() as u32, min_px)
        } else {
            (0, 0, 0, 0.0)
        };

        pack_models[mi] = PackModel {
            model_id: *id as u32,
            part_count: parts.len() as u32,
            parts_offset,
            node_count: m.nodes.len() as u32,
            nodes_offset,
            total_triangles: filtered_tris.len() as u32,
            center,
            scale,
            uv_scale: m.uv_scale,
            anim_count: anim_count_u32,
            anims_offset,
            lod1_part_count,
            lod1_parts_offset,
            lod1_triangles,
            lod1_min_px,
        };
        model_summary.push((m.path.clone(), parts.len(), filtered_tris.len()));
    }

    // Step 4.1: Append scenario encounters, squads, spawn points, and firing positions.
    let mut encounters_offset: u32 = 0;
    let mut enc_count = 0usize;
    let mut sq_count = 0usize;
    let mut fp_count = 0usize;
    if let Some(sc_enc) = encounters {
        if !sc_enc.encounters.is_empty() {
            let mut p_encs: Vec<PackEncounter> = Vec::with_capacity(sc_enc.encounters.len());
            let mut p_squads: Vec<PackSquad> = Vec::new();
            let mut p_spawns: Vec<PackSpawnPoint> = Vec::new();
            let mut p_fps: Vec<PackFiringPos> = Vec::new();

            for e in &sc_enc.encounters {
                let mut name_buf = [0u8; 32];
                let nb = e.name.as_bytes();
                let copy_len = nb.len().min(31);
                name_buf[..copy_len].copy_from_slice(&nb[..copy_len]);
                let squad_offset = p_squads.len() as u16;
                for s in &e.squads {
                    let start_offset = p_spawns.len() as u16;
                    for sp in &s.starts {
                        p_spawns.push(PackSpawnPoint { pos: sp.pos, yaw: sp.yaw });
                    }
                    p_squads.push(PackSquad {
                        actor_kind: s.actor_kind,
                        team: s.team,
                        weapon_kind: s.weapon_kind,
                        normal_count: s.normal_count,
                        start_offset,
                        start_count: s.starts.len().min(u16::MAX as usize) as u16,
                        actor_palette_idx: s.actor_palette_idx,
                        platoon_index: s.platoon_index,
                        max_count: s.max_count,
                        has_group_data: 1,
                        _pad: 0,
                    });
                }
                let fp_offset = p_fps.len() as u16;
                for fp in &e.firing_positions {
                    p_fps.push(PackFiringPos {
                        pos: fp.pos,
                        group_index: fp.group_index,
                        cluster_index: fp.cluster_index,
                    });
                }
                p_encs.push(PackEncounter {
                    name: name_buf,
                    name_hash: fnv1a_32(e.name.as_bytes()),
                    bsp_index: e.bsp_index,
                    squad_offset,
                    squad_count: e.squads.len().min(u16::MAX as usize) as u16,
                    firing_pos_offset: fp_offset,
                    firing_pos_count: e.firing_positions.len().min(u16::MAX as usize) as u16,
                    total_actors: e.total_actors,
                });
            }

            align16(&mut buf);
            encounters_offset = buf.len() as u32;
            buf.resize(buf.len() + std::mem::size_of::<PackEncountersHeader>(), 0);

            align16(&mut buf);
            let encs_off = buf.len() as u32;
            buf.extend_from_slice(bytemuck::cast_slice(&p_encs));

            align16(&mut buf);
            let squads_off = buf.len() as u32;
            buf.extend_from_slice(bytemuck::cast_slice(&p_squads));

            align16(&mut buf);
            let spawns_off = buf.len() as u32;
            buf.extend_from_slice(bytemuck::cast_slice(&p_spawns));

            align16(&mut buf);
            let fps_off = buf.len() as u32;
            buf.extend_from_slice(bytemuck::cast_slice(&p_fps));

            let eh = PackEncountersHeader {
                encounter_count: p_encs.len() as u32,
                encounters_offset: encs_off,
                squad_count: p_squads.len() as u32,
                squads_offset: squads_off,
                spawn_count: p_spawns.len() as u32,
                spawns_offset: spawns_off,
                firing_pos_count: p_fps.len() as u32,
                firing_pos_offset: fps_off,
            };
            let eh_bytes = bytemuck::bytes_of(&eh);
            buf[encounters_offset as usize..encounters_offset as usize + eh_bytes.len()]
                .copy_from_slice(eh_bytes);

            enc_count = p_encs.len();
            sq_count = p_squads.len();
            fp_count = p_fps.len();
        }
    }

    // Phase 5: Append trigger volumes, cutscene camera points, BSP switches, and compiled script rules.
    let mut scripts_offset: u32 = 0;
    let mut trig_cnt = 0usize;
    let mut cam_cnt = 0usize;
    let mut sw_cnt = 0usize;
    if let Some(sc) = scripts {
        let mut p_trigs: Vec<PackTriggerVolume> = Vec::with_capacity(sc.trigger_volumes.len());
        for tv in &sc.trigger_volumes {
            let mut nb = [0u8; 28];
            let b = tv.name.as_bytes();
            let clen = b.len().min(27);
            nb[..clen].copy_from_slice(&b[..clen]);
            p_trigs.push(PackTriggerVolume {
                name: nb,
                name_hash: fnv1a_32(tv.name.as_bytes()),
                forward: tv.forward,
                up: tv.up,
                pos: tv.pos,
                extents: tv.extents,
            });
        }
        let mut p_cams: Vec<PackCameraPoint> = Vec::with_capacity(sc.camera_points.len());
        for cp in &sc.camera_points {
            p_cams.push(PackCameraPoint {
                name_hash: fnv1a_32(cp.name.as_bytes()),
                pos: cp.pos,
                orient: cp.orient,
                _pad: 0,
            });
        }
        let mut p_sws: Vec<PackBspSwitch> = Vec::with_capacity(sc.bsp_switches.len());
        let mut p_rules: Vec<PackScriptEntry> = Vec::new();
        for sw in &sc.bsp_switches {
            p_sws.push(PackBspSwitch {
                trigger_index: sw.trigger_index,
                from_bsp: sw.from_bsp,
                to_bsp: sw.to_bsp,
                load_radius_wu_x10: (sw.load_radius_wu * 10.0) as u16,
                load_start_pos: sw.load_start_pos,
                switch_pos: sw.switch_pos,
            });
            p_rules.push(PackScriptEntry {
                name_hash: fnv1a_32(sw.name.as_bytes()),
                script_type: 2, // continuous
                bsp_index: sw.from_bsp as i16,
                trigger_index: sw.trigger_index as i16,
                action_kind: SCRIPT_ACT_SWITCH_BSP,
                arg0: sw.to_bsp as i32,
                arg1: sw.from_bsp as i32,
                arg2: 0,
                _pad: [0; 2],
            });
        }
        // Compile per-BSP encounter activation rules (Step 5.4: scripts start encounters on BSP entry)
        if let Some(sc_enc) = encounters {
            for (ei, e) in sc_enc.encounters.iter().enumerate() {
                if e.bsp_index >= 0 && e.total_actors > 0 {
                    p_rules.push(PackScriptEntry {
                        name_hash: fnv1a_32(e.name.as_bytes()),
                        script_type: 0, // startup-on-bsp
                        bsp_index: e.bsp_index,
                        trigger_index: -1,
                        action_kind: SCRIPT_ACT_AI_PLACE,
                        arg0: ei as i32,
                        arg1: e.total_actors as i32,
                        arg2: 0,
                        _pad: [0; 2],
                    });
                }
            }
        }

        align16(&mut buf);
        scripts_offset = buf.len() as u32;
        buf.resize(buf.len() + std::mem::size_of::<PackScriptsHeader>(), 0);

        align16(&mut buf);
        let trigs_off = buf.len() as u32;
        buf.extend_from_slice(bytemuck::cast_slice(&p_trigs));

        align16(&mut buf);
        let cams_off = buf.len() as u32;
        buf.extend_from_slice(bytemuck::cast_slice(&p_cams));

        align16(&mut buf);
        let sws_off = buf.len() as u32;
        buf.extend_from_slice(bytemuck::cast_slice(&p_sws));

        align16(&mut buf);
        let rules_off = buf.len() as u32;
        buf.extend_from_slice(bytemuck::cast_slice(&p_rules));

        let sh = PackScriptsHeader {
            trigger_count: p_trigs.len() as u32,
            triggers_offset: trigs_off,
            camera_count: p_cams.len() as u32,
            cameras_offset: cams_off,
            switch_count: p_sws.len() as u32,
            switches_offset: sws_off,
            script_count: p_rules.len() as u32,
            scripts_offset: rules_off,
        };
        let sh_b = bytemuck::bytes_of(&sh);
        buf[scripts_offset as usize..scripts_offset as usize + sh_b.len()].copy_from_slice(sh_b);
        trig_cnt = p_trigs.len();
        cam_cnt = p_cams.len();
        sw_cnt = p_sws.len();
    }

    let hdr = SharedPackHeader {
        magic: SHARED_MAGIC,
        version: SHARED_VERSION,
        model_count: pack_models.len() as u32,
        models_offset,
        texture_count: pack_textures.len() as u32,
        textures_offset,
        encounters_offset,
        scripts_offset,
    };
    buf[..std::mem::size_of::<SharedPackHeader>()].copy_from_slice(bytemuck::bytes_of(&hdr));
    if !pack_models.is_empty() {
        let b = bytemuck::cast_slice(&pack_models);
        buf[models_offset as usize..models_offset as usize + b.len()].copy_from_slice(b);
    }
    if !pack_textures.is_empty() {
        let b = bytemuck::cast_slice(&pack_textures);
        buf[textures_offset as usize..textures_offset as usize + b.len()].copy_from_slice(b);
    }

    let stats = SharedCookStats {
        model_count: pack_models.len(),
        texture_count: pack_textures.len(),
        texture_vram_bytes,
        pack_bytes: buf.len(),
        model_summary,
        encounter_count: enc_count,
        squad_count: sq_count,
        firing_pos_count: fp_count,
        trigger_count: trig_cnt,
        camera_count: cam_cnt,
        switch_count: sw_cnt,
    };
    (buf, stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use halo_tags::model::ModelVertex;

    #[test]
    fn step_3_3_bone_split_caps_at_8_bones_and_loses_0_triangles() {
        // Create 20 triangles referencing 18 distinct bones
        let mut tris = Vec::new();
        for i in 0..20u8 {
            let b0 = i % 18;
            let b1 = (i + 1) % 18;
            let v = ModelVertex { pos: [0.0; 3], normal: [0.0, 0.0, 1.0], uv: [0.0; 2], node0: b0, node1: b1, weight0: 0.5 };
            tris.push(ModelTriangle { verts: [v, v, v], shader_index: 0 });
        }
        let refs: Vec<&ModelTriangle> = tris.iter().collect();
        let parts = split_tris_by_max_bones(&refs, MAX_GE_BONES_PER_PART);
        assert!(parts.len() >= 3);
        let mut total = 0;
        for (bones, list) in &parts {
            assert!(bones.len() <= 8, "part exceeded 8 bones: {}", bones.len());
            total += list.len();
        }
        assert_eq!(total, tris.len(), "triangles lost during bone split");
    }
}
