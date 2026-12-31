//! Cooks `packs/<map>/props.hpak` (Phase 10D) + `--dump-gameplay` retail tag dump.
//!
//! 100% data-driven across all 10 campaign maps: extracts placed `scenery`, `machines`
//! (doors, Cryo Tub, Look Lights, Shield Station, Beam Emitters, Torpedo Bridge), `weapons`,
//! `equipment` (Health Packs, Overshield, Frag Grenades, Ammo), `object_names`,
//! `player_starting_profiles`, and exact rev2 `PackGameplayGlobals`.

use pack_format::prop_pack::{PackPropMarker, PackPropSkin};
use halo_tags::{
    gameplay::{
        extract_gameplay_globals, extract_object_names, extract_placed_objects,
        extract_scenario_skies, extract_starting_profiles, PlacedObjectKind,
    },
    bitmap::DecodedBitmap,
    HaloMap, ShaderSurfaceKind,
};
use pack_format::prop_pack::{
    fnv1a_lower, PackGameplayGlobals, PackObjectName, PackPropModel, PackPropPart,
    PackPropPlacement, PackPropTex, PackPropVert, PackStartingProfile, PackWeaponGlobals,
    PropPackHeader, EQIP_SUB_ACTIVE_CAMO, EQIP_SUB_AR_AMMO, EQIP_SUB_FRAG_GRENADE,
    EQIP_SUB_HEALTH_PACK, EQIP_SUB_NEEDLER_AMMO, EQIP_SUB_OVERSHIELD, EQIP_SUB_PISTOL_AMMO,
    EQIP_SUB_PLASMA_GRENADE, EQIP_SUB_ROCKET_AMMO, EQIP_SUB_SHOTGUN_AMMO, EQIP_SUB_SNIPER_AMMO,
    MACH_SUB_BRIDGE_OR_BEAM, MACH_SUB_CRYOTUBE,
    MACH_SUB_DECOR, MACH_SUB_DOOR_AUTO, MACH_SUB_DOOR_SCRIPTED, MACH_SUB_LOOK_LIGHT,
    MACH_SUB_SHIELD_PAD, PROP_BLEND_ADDITIVE, PROP_BLEND_ALPHA_BLEND, PROP_BLEND_ALPHA_TEST,
    PROP_BLEND_OPAQUE, PROP_BLEND_SPECULAR, PROP_FLAG_LOCKED_CLOSED, PROP_FLAG_NOT_PLACED_AUTO, PROP_FLAG_SOLID_DOOR,
    PROP_FLAG_STARTS_OPEN, PROP_KIND_EQUIPMENT, PROP_KIND_MACHINE, PROP_KIND_SCENERY,
    PROP_KIND_SKY, PROP_KIND_WEAPON, PROP_MODEL_AIRCRAFT, PROP_MODEL_BIPED, PROP_MODEL_CRASH_POD, PROP_MODEL_DOUBLE_LEAF,
    PROP_MODEL_BILLBOARD_LAST, PROP_MODEL_LIFT_DOOR, PROP_MODEL_SKY, PROP_MODEL_VEHICLE,
    PackPropLod, MAX_PROP_LODS, PROP_PACK_MAGIC,
    PROP_PACK_VERSION, PROP_TEX_CLUT8_SWZ, PROP_TEX_RGB565, PROP_TEX_RGBA4444, WEAP_SUB_AR, WEAP_SUB_PISTOL,
    WEAP_SUB_NEEDLER, WEAP_SUB_PLASMA_PISTOL, WEAP_SUB_PLASMA_RIFLE, WEAP_SUB_ROCKET, WEAP_SUB_SHOTGUN, WEAP_SUB_SNIPER,
};

pub struct CookedPropStats {
    pub pack_bytes: usize,
    pub model_count: usize,
    pub tex_count: usize,
    pub placement_count: usize,
    pub machine_count: usize,
    pub pickup_count: usize,
    pub name_count: usize,
}

fn align16(buf: &mut Vec<u8>) {
    while buf.len() % 16 != 0 {
        buf.push(0);
    }
}

fn write_raw<T: Copy>(buf: &mut Vec<u8>, val: &T) {
    let bytes = unsafe {
        core::slice::from_raw_parts((val as *const T) as *const u8, core::mem::size_of::<T>())
    };
    buf.extend_from_slice(bytes);
}

fn resample_rgba(bm: &DecodedBitmap, tw: u32, th: u32) -> Vec<u8> {
    let mut out = vec![0u8; (tw * th * 4) as usize];
    let sw = bm.width.max(1);
    let sh = bm.height.max(1);
    for y in 0..th {
        let sy = ((y as u64 * sh as u64) / th as u64).min((sh - 1) as u64) as usize;
        for x in 0..tw {
            let sx = ((x as u64 * sw as u64) / tw as u64).min((sw - 1) as u64) as usize;
            let si = (sy * sw as usize + sx) * 4;
            let di = (y * tw + x) as usize * 4;
            if si + 4 <= bm.rgba.len() {
                out[di..di + 4].copy_from_slice(&bm.rgba[si..si + 4]);
            }
        }
    }
    out
}

fn rgba_to_psm5650(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len() / 2);
    for px in rgba.chunks_exact(4) {
        let r = (px[0] as u16) >> 3;
        let g = (px[1] as u16) >> 2;
        let b = (px[2] as u16) >> 3;
        let v = r | (g << 5) | (b << 11);
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn rgba_to_psm4444(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len() / 2);
    for px in rgba.chunks_exact(4) {
        let v = ((px[0] as u16) >> 4)
            | (((px[1] as u16) >> 4) << 4)
            | (((px[2] as u16) >> 4) << 8)
            | (((px[3] as u16) >> 4) << 12);
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn classify_weapon_path(path: &str) -> u8 {
    let low = path.to_ascii_lowercase();
    if low.contains("pistol") && !low.contains("plasma") {
        WEAP_SUB_PISTOL
    } else if low.contains("plasma rifle") {
        WEAP_SUB_PLASMA_RIFLE
    } else if low.contains("plasma pistol") {
        WEAP_SUB_PLASMA_PISTOL
    } else if low.contains("sniper") {
        WEAP_SUB_SNIPER
    } else if low.contains("needler") {
        WEAP_SUB_NEEDLER
    } else if low.contains("rocket") {
        WEAP_SUB_ROCKET
    } else if low.contains("shotgun") {
        WEAP_SUB_SHOTGUN
    } else {
        WEAP_SUB_AR
    }
}

fn classify_equipment_path(path: &str) -> u8 {
    let low = path.to_ascii_lowercase();
    if low.contains("health") {
        EQIP_SUB_HEALTH_PACK
    } else if low.contains("over") || low.contains("shield") {
        EQIP_SUB_OVERSHIELD
    } else if low.contains("camouflage") || low.contains("camo") {
        EQIP_SUB_ACTIVE_CAMO
    } else if low.contains("plasma") && low.contains("grenade") {
        EQIP_SUB_PLASMA_GRENADE
    } else if low.contains("grenade") {
        EQIP_SUB_FRAG_GRENADE
    } else if low.contains("shotgun") {
        EQIP_SUB_SHOTGUN_AMMO
    } else if low.contains("rocket") {
        EQIP_SUB_ROCKET_AMMO
    } else if low.contains("needler") {
        EQIP_SUB_NEEDLER_AMMO
    } else if low.contains("sniper") {
        EQIP_SUB_SNIPER_AMMO
    } else if low.contains("pistol") {
        EQIP_SUB_PISTOL_AMMO
    } else {
        EQIP_SUB_AR_AMMO
    }
}

fn classify_machine_path(path: &str, mtype: u16) -> (u8, u16) {
    let low = path.to_ascii_lowercase();
    if low.contains("cryotube") {
        (MACH_SUB_CRYOTUBE, 0)
    } else if low.contains("cryo vis") {
        (MACH_SUB_LOOK_LIGHT, 0)
    } else if low.contains("shield charge") {
        (MACH_SUB_SHIELD_PAD, 0)
    } else if low.contains("beam emitter") || low.contains("torpedo_bridge") {
        (MACH_SUB_BRIDGE_OR_BEAM, 0)
    } else if low.contains("door") {
        if low.contains("closed") || low.contains("burnt") {
            (MACH_SUB_DOOR_SCRIPTED, PROP_FLAG_SOLID_DOOR | PROP_FLAG_LOCKED_CLOSED)
        } else if low.contains("half") || low.contains("bashed") {
            (MACH_SUB_DOOR_SCRIPTED, PROP_FLAG_STARTS_OPEN)
        } else if low.contains("blast") || low.contains("airlock") || low.contains("jeff") {
            (MACH_SUB_DOOR_AUTO, PROP_FLAG_SOLID_DOOR)
        } else {
            (MACH_SUB_DOOR_AUTO, PROP_FLAG_SOLID_DOOR)
        }
    } else if mtype == 0 {
        (MACH_SUB_DOOR_AUTO, PROP_FLAG_SOLID_DOOR)
    } else {
        (MACH_SUB_DECOR, 0)
    }
}

fn should_skip_model_path(model_path: &str) -> bool {
    let low = model_path.to_ascii_lowercase();
    // Only skip invisible collision/helper/light proxy models; keep ALL visible Bungie cutscene & world models!
    low.contains("single_marker")
        || low.contains("door_blast_collision")
        || (low.contains("emitter") && !low.contains("beam emitter"))
        || low.contains("point light")
}

/// Print exact retail rev2 gameplay tag dump (`halo-cook <map> --dump-gameplay`).
pub fn dump_gameplay_report(map: &HaloMap) {
    let g = extract_gameplay_globals(map);
    let profiles = extract_starting_profiles(map);
    let objs = extract_placed_objects(map);
    let names = extract_object_names(map);

    let sc = objs.iter().filter(|o| o.kind == PlacedObjectKind::Scenery).count();
    let mc = objs.iter().filter(|o| o.kind == PlacedObjectKind::Machine).count();
    let wc = objs.iter().filter(|o| o.kind == PlacedObjectKind::Weapon).count();
    let ec = objs.iter().filter(|o| o.kind == PlacedObjectKind::Equipment).count();

    println!("=== Halo CE Rev2 Tag Gameplay Dump ({}) ===", map.header.name);
    println!(
        "  Movement (matg):  run_fwd={:.2} run_back={:.2} run_side={:.2} crouch={:.2} wu/s",
        g.run_forward, g.run_backward, g.run_sideways, g.crouch_speed
    );
    println!(
        "  Cyborg (bipd/coll): health={:.1} shield={:.1} stun={:.1}s recharge={:.1}s eye=({:.2}/{:.2}wu) r={:.2}wu",
        g.max_health, g.max_shield, g.shield_stun_secs, g.shield_recharge_secs,
        g.standing_eye_h, g.crouch_eye_h, g.collision_radius
    );
    println!(
        "  Difficulty [E/N/H/L]: dmg={:?} hp={:?} sh={:?}",
        g.diff_enemy_damage, g.diff_enemy_vitality, g.diff_enemy_shield
    );
    println!(
        "  Combat (jpt!):    melee={:.1} frag={:.1} (r={:.2}wu)",
        g.melee_damage, g.frag_damage, g.frag_radius
    );
    for w in &g.weapons {
        println!(
            "  Weapon {:14}: dmg={:4.1} rps={:4.1} mag={:3} reserve={:3} reload={}t",
            w.name, w.damage, w.rps, w.mag_max, w.reserve_max, w.reload_ticks
        );
    }
    println!("  Starting Profiles ({}):", profiles.len());
    for (i, pr) in profiles.iter().enumerate() {
        println!(
            "    [{}] '{}' hp={:.1} sh={:.1} w1={} ({}/{}) w2={} ({}/{}) frag={} plasma={}",
            i,
            pr.name,
            pr.health_mod,
            pr.shield_mod,
            pr.primary_weapon.as_deref().unwrap_or("<unarmed>"),
            pr.primary_loaded,
            pr.primary_total,
            pr.secondary_weapon.as_deref().unwrap_or("<none>"),
            pr.secondary_loaded,
            pr.secondary_total,
            pr.frag_grenades,
            pr.plasma_grenades
        );
    }
    println!(
        "  Placed Objects:   scenery={} machines={} weapons={} equipment={} object_names={}",
        sc, mc, wc, ec, names.len()
    );
}

fn build_pack_gameplay(map: &HaloMap) -> (PackGameplayGlobals, PackStartingProfile) {
    let g = extract_gameplay_globals(map);
    let mut weapons = [PackWeaponGlobals::default(); 4];
    for i in 0..4 {
        weapons[i] = PackWeaponGlobals {
            damage: g.weapons[i].damage,
            rps: g.weapons[i].rps,
            mag_max: g.weapons[i].mag_max,
            reserve_max: g.weapons[i].reserve_max,
            reload_ticks: g.weapons[i].reload_ticks,
            _pad: 0,
        };
    }
    let pg = PackGameplayGlobals {
        run_forward: g.run_forward,
        run_backward: g.run_backward,
        run_sideways: g.run_sideways,
        crouch_speed: g.crouch_speed,
        max_health: g.max_health,
        max_shield: g.max_shield,
        shield_stun_ticks: (g.shield_stun_secs * 30.0).round() as u16,
        shield_recharge_ticks: (g.shield_recharge_secs * 30.0).round() as u16,
        standing_eye_h: g.standing_eye_h,
        crouch_eye_h: g.crouch_eye_h,
        collision_radius: g.collision_radius,
        melee_damage: g.melee_damage,
        frag_damage: g.frag_damage,
        frag_radius: g.frag_radius,
        diff_enemy_damage: g.diff_enemy_damage,
        diff_enemy_vitality: g.diff_enemy_vitality,
        diff_enemy_shield: g.diff_enemy_shield,
        weapons,
    };

    let profiles = extract_starting_profiles(map);
    let sp = if let Some(pr) = profiles.first() {
        let p_w = pr.primary_weapon.as_deref().map(classify_weapon_path).unwrap_or(0xFF);
        let s_w = pr.secondary_weapon.as_deref().map(classify_weapon_path).unwrap_or(0xFF);
        PackStartingProfile {
            primary_weapon: p_w,
            secondary_weapon: s_w,
            frag_grenades: pr.frag_grenades,
            plasma_grenades: pr.plasma_grenades,
            primary_mag: pr.primary_loaded.max(0) as u16,
            primary_reserve: pr.primary_total.max(0) as u16,
            secondary_mag: pr.secondary_loaded.max(0) as u16,
            secondary_reserve: pr.secondary_total.max(0) as u16,
            health_mod: if pr.health_mod > 0.0 { pr.health_mod } else { 1.0 },
            shield_mod: if pr.shield_mod > 0.0 { pr.shield_mod } else { 1.0 },
        }
    } else {
        PackStartingProfile::default()
    };

    (pg, sp)
}

pub fn cook_props_pack(map: &HaloMap) -> Result<(Vec<u8>, CookedPropStats), String> {
    cook_props_pack_inner(map, None)
}

/// Cook a sliced, campaign-free `props.hpak` for standalone Firefight arenas:
/// keeps ONLY skybox + natural arena scenery (trees, rocks, Forerunner props) inside `slice_xy`,
/// strips campaign escape pods/wrecks/doors/pickups, and pre-cooks Firefight pickup models!
pub fn cook_firefight_props_pack(
    map: &HaloMap,
    slice_xy: ([f32; 2], [f32; 2]),
) -> Result<(Vec<u8>, CookedPropStats), String> {
    cook_props_pack_inner(map, Some(slice_xy))
}

fn cook_props_pack_inner(
    map: &HaloMap,
    ff_slice: Option<([f32; 2], [f32; 2])>,
) -> Result<(Vec<u8>, CookedPropStats), String> {
    let (gameplay, starting_profile) = build_pack_gameplay(map);
    let raw_names = if ff_slice.is_some() {
        Vec::new()
    } else {
        extract_object_names(map)
    };
    let placed = extract_placed_objects(map);

    // Pre-compute gameplay BSP AABBs so each placement gets an accurate `bsp_mask`!
    let mut bsp_bounds: Vec<([f32; 3], [f32; 3])> = Vec::new();
    if let Ok(bsps) = map.extract_bsps() {
        for bsp in bsps.iter().take(16) {
            bsp_bounds.push((bsp.bounds_min, bsp.bounds_max));
        }
    }

    let mut out = vec![0u8; core::mem::size_of::<PropPackHeader>()];
    align16(&mut out);

    // Deduplicated pre-swizzled mipmapped CLUT8 textures (8-bit indexed + full 32-bit RGBA8888 CLUT:
    // 2x smaller than 16-bit, zero runtime swizzle/mip CPU, 349-510 Mpix/s PSP-3000 GE fillrate!).
    let mut textures: Vec<PackPropTex> = Vec::new();
    let mut tex_keys: Vec<String> = Vec::new();

    fn add_tex(
        out: &mut Vec<u8>,
        textures: &mut Vec<PackPropTex>,
        tex_keys: &mut Vec<String>,
        key: &str,
        rgba: &[u8],
        w: u32,
        h: u32,
        fallback_fmt: u16,
        want_mips: bool,
        alpha_cutout: bool,
    ) -> u16 {
        if let Some(pos) = tex_keys.iter().position(|k| k == key) {
            return pos as u16;
        }
        align16(out);
        let off = out.len() as u32;
        if w >= 16 && h >= 8 && w.is_power_of_two() && h.is_power_of_two() {
            let (ct, _) = if want_mips {
                crate::texture::cook_texture_clut8_mipmapped(rgba, w, h, w as u16, h as u16, alpha_cutout)
            } else {
                crate::texture::cook_texture_clut8(rgba, w, h, w as u16, h as u16)
            };
            for &entry in &ct.palette_abgr {
                out.extend_from_slice(&entry.to_le_bytes());
            }
            out.extend_from_slice(&ct.swizzled_pixels);
            let data_len = (1024 + ct.swizzled_pixels.len()) as u32;
            let idx = textures.len() as u16;
            textures.push(PackPropTex {
                width: w as u16,
                height: h as u16,
                fmt: PROP_TEX_CLUT8_SWZ,
                mip_count: ct.mip_count as u16,
                data_off: off,
                data_len,
            });
            tex_keys.push(key.to_string());
            return idx;
        }
        let raw = if fallback_fmt == PROP_TEX_RGB565 {
            rgba_to_psm5650(rgba)
        } else {
            rgba_to_psm4444(rgba)
        };
        out.extend_from_slice(&raw);
        let idx = textures.len() as u16;
        textures.push(PackPropTex {
            width: w as u16,
            height: h as u16,
            fmt: fallback_fmt,
            mip_count: 0,
            data_off: off,
            data_len: raw.len() as u32,
        });
        tex_keys.push(key.to_string());
        idx
    }

    // Fallback grey metallic texture (32x32)
    let fallback_tex = {
        let mut rgba = vec![0u8; 32 * 32 * 4];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 136;
            px[1] = 144;
            px[2] = 152;
            px[3] = 255;
        }
        add_tex(&mut out, &mut textures, &mut tex_keys, "__prop_fallback", &rgba, 32, 32, PROP_TEX_RGB565, true, false)
    };

    // Deduplicated prop models
    let mut models: Vec<PackPropModel> = Vec::new();
    let mut model_keys: Vec<String> = Vec::new();

    let cook_model = |model_path: &str, variant_number: i16, is_door: bool, out: &mut Vec<u8>, textures: &mut Vec<PackPropTex>, tex_keys: &mut Vec<String>, models: &mut Vec<PackPropModel>, model_keys: &mut Vec<String>| -> Option<u16> {
        if should_skip_model_path(model_path) {
            return None;
        }
        let key = model_path.to_ascii_lowercase();
        let cache_key = if variant_number > 0 {
            format!("{}#v{}", key, variant_number)
        } else {
            key.clone()
        };
        if let Some(pos) = model_keys.iter().position(|k| k == &cache_key) {
            return Some(pos as u16);
        }
        // High-Parity PSP-3000 LOD selection: Superhigh (`4`) for hero Master Chief (`cyborg`),
        // High (`3`) for skyboxes, characters, vehicles, weapons & hero props; Medium (`2`) for general scenery.
        let is_cyborg = key.contains("cyborg");
        let is_sky_early = key.starts_with("sky\\") || key.contains("\\sky\\") || key.contains("sky_x10") || key.contains("skydusk");
        let is_high_detail = is_sky_early
            || key.contains("characters\\")
            || key.contains("vehicles\\")
            || key.contains("weapons\\")
            || key.contains("cortana")
            || key.contains("cryotube")
            || key.contains("chair");
        let is_human_hero = key.contains("marine") || key.contains("crewman") || key.contains("captain") || key.contains("cortana");
        let is_closeup_human = key.contains("captain") || key.contains("cortana") || key.contains("marine_armored");
        let target_lod = if is_cyborg || is_closeup_human { 4 } else if is_high_detail { 3 } else { 2 };
        let (mode, native_lods) = map.extract_model_all_lods(model_path, variant_number, target_lod)?;
        if mode.triangles.is_empty() {
            return None;
        }

        // Compute tight bounding box + radius
        let mut bmin = [f32::INFINITY; 3];
        let mut bmax = [f32::NEG_INFINITY; 3];
        for tri in &mode.triangles {
            for v in &tri.verts {
                for a in 0..3 {
                    bmin[a] = bmin[a].min(v.pos[a]);
                    bmax[a] = bmax[a].max(v.pos[a]);
                }
            }
        }
        let center = [
            0.5 * (bmin[0] + bmax[0]),
            0.5 * (bmin[1] + bmax[1]),
            0.5 * (bmin[2] + bmax[2]),
        ];
        let scale = [
            (0.5 * (bmax[0] - bmin[0])).max(0.01),
            (0.5 * (bmax[1] - bmin[1])).max(0.01),
            (0.5 * (bmax[2] - bmin[2])).max(0.01),
        ];
        let radius = (scale[0] * scale[0] + scale[1] * scale[1] + scale[2] * scale[2]).sqrt();

        // Keep 100% of Bungie's lowest artist-authored LOD triangles intact (NEVER skip individual triangles -> zero Swiss-cheese holes!)
        let step = 1usize;

        let is_sky_model = is_sky_early;
        let is_hero_tex = key.contains("characters\\")
            || key.contains("vehicles\\")
            || key.contains("weapons\\")
            || key.contains("cortana")
            || key.contains("captain")
            || key.contains("cryotube");
        // Decode retail Master Chief & Crewman multipurpose masks for authentic Xbox Halo CE armor/uniform tinting!
        let is_crewman = key.contains("crewman");
        let cyborg_mp = if is_cyborg {
            map.decode_bitmap_by_path("characters\\cyborg\\bitmaps\\cyborg multipurpose", 0)
        } else {
            None
        };
        let crewman_mp = if is_crewman {
            map.decode_bitmap_by_path("characters\\crewman\\bitmaps\\crewman_body_multipurpose", 0)
        } else {
            None
        };
        // Cook shader textures for this model; only large tall trees (>220 tris, radius >= 1.8 wu)
        // get a far-horizon 2D billboard — small bushes/ferns stay crisp 3D so beach/valley foliage never pops!
        let is_indoor_map = matches!(map.header.name.to_ascii_lowercase().as_str(), "a10" | "c20" | "d20");
        let is_foliage_bb = !is_sky_model
            && !is_indoor_map
            && mode.triangles.len() > 220
            && radius >= 1.8
            && crate::lod_simplify::is_foliage_billboard_model(&key);
        let mut shader_tex: Vec<(u16, u8)> = Vec::with_capacity(mode.shaders.len());
        let mut shader_bb_rgba: Vec<Option<(u32, u32, Vec<u8>)>> = Vec::with_capacity(mode.shaders.len());
        if is_sky_model {
            println!("  [SKY] {} (tris={}, shaders={}, center={:?}, scale={:?})", key, mode.triangles.len(), mode.shaders.len(), center, scale);
            for (si, sh) in mode.shaders.iter().enumerate() {
                let (bw, bh, r0, g0, b0, a0, amin, amax) = if let Some(bm) = &sh.bitmap {
                    let n = (bm.rgba.len() / 4).max(1);
                    let mut rs = 0u64; let mut gs = 0u64; let mut bs = 0u64; let mut as_ = 0u64;
                    let mut mn = 255u8; let mut mx = 0u8;
                    for px in bm.rgba.chunks_exact(4) {
                        rs += px[0] as u64; gs += px[1] as u64; bs += px[2] as u64; as_ += px[3] as u64;
                        if px[3] < mn { mn = px[3]; }
                        if px[3] > mx { mx = px[3]; }
                    }
                    (bm.width, bm.height, rs/n as u64, gs/n as u64, bs/n as u64, as_/n as u64, mn, mx)
                } else { (0, 0, 0, 0, 0, 0, 0, 0) };
                println!("    sky_sh[{}] kind={:?} bm={}x{} avg=({},{},{},{}) a=[{}..{}] path={}", si, sh.surface_kind, bw, bh, r0, g0, b0, a0, amin, amax, sh.path);
            }
        }
        for sh in &mode.shaders {
            let slow = sh.path.to_ascii_lowercase();
            let is_spec_mat = !is_sky_model
                && (slow.contains("visor")
                    || slow.contains("cyborg")
                    || slow.contains("elite")
                    || slow.contains("armor")
                    || slow.contains("helmet")
                    || slow.contains("chrome")
                    || slow.contains("metal")
                    || slow.contains("steel")
                    || (key.contains("pelican") && slow.contains("hull")));
            let is_cortana = key.contains("characters\\cortana") && !key.contains("cortana_chip");
            let is_cortana_fx = key.contains("cortana effects");
            let is_foliage_leaf = slow.contains("leaves")
                || slow.contains("bough")
                || slow.contains("frond")
                || slow.contains("fern")
                || slow.contains("broadleaf top")
                || slow.contains("broadleaf bottom")
                || slow.contains("broadleaf stem")
                || slow.contains("pine tree")
                || slow.contains("stump_edges")
                || slow.contains("vines");
            let is_wood_trunk = !is_foliage_leaf
                && (slow.contains("trunk") || slow.contains("bark") || slow.contains("stump"));
            let blend = if is_cortana {
                PROP_BLEND_ALPHA_BLEND
            } else if is_cortana_fx {
                PROP_BLEND_ADDITIVE
            } else if is_sky_model && slow.contains("galaxy") {
                PROP_BLEND_ADDITIVE
            } else if is_sky_model && (slow.contains("threshold") || slow.contains("basis")) {
                PROP_BLEND_ALPHA_BLEND
            } else if is_sky_model && (slow.contains("space") || slow.contains("sky clear") || slow.contains("sky dusk") || slow.contains("water simple")) {
                PROP_BLEND_OPAQUE
            } else if is_foliage_leaf
                || (!is_wood_trunk
                    && (slow.contains("leaf")
                        || slow.contains("foliage")
                        || slow.contains("pine")
                        || slow.contains("branch")
                        || slow.contains("palm")
                        || slow.contains("shrub")
                        || slow.contains("bush")
                        || ((key.contains("plants") || key.contains("shrubs") || key.contains("trees"))
                            && sh.bitmap.as_ref().map_or(false, |bm| {
                                let px_cnt = (bm.rgba.len() / 4).max(1);
                                let trans = bm.rgba.chunks_exact(4).filter(|px| px[3] < 96).count();
                                trans * 50 >= px_cnt
                            }))))
            {
                PROP_BLEND_ALPHA_TEST
            } else {
                match sh.surface_kind {
                    ShaderSurfaceKind::AlphaTest => PROP_BLEND_ALPHA_TEST,
                    ShaderSurfaceKind::AlphaBlend => PROP_BLEND_ALPHA_BLEND,
                    ShaderSurfaceKind::Additive => PROP_BLEND_ADDITIVE,
                    ShaderSurfaceKind::Opaque => if is_spec_mat { PROP_BLEND_SPECULAR } else { PROP_BLEND_OPAQUE },
                }
            };
            let is_opaque_tex = blend == PROP_BLEND_OPAQUE || blend == PROP_BLEND_SPECULAR;
            let fmt = if is_opaque_tex { PROP_TEX_RGB565 } else { PROP_TEX_RGBA4444 };
            // For `sky\sky_x10\shaders\space`, prefer `sky\space\bitmaps\stars` so deep space has crisp stars (not a grey mask!)
            let sky_stars_bm = if is_sky_model && slow.contains("space") {
                map.decode_bitmap_by_path("sky\\space\\bitmaps\\stars", 0)
            } else {
                None
            };
            // Retail Halo CE `sky\clear afternoon\shaders\sky clear blue` is a constant/gradient sotr shader
            // whose dummy 32x32 greyscale bitmap would otherwise draw as huge black-and-white blocks!
            let sky_clear_blue_bm = if is_sky_model
                && slow.contains("sky clear")
                && sh.bitmap.as_ref().map_or(true, |b| b.width <= 32 && b.height <= 32)
            {
                let (w, h) = (64u32, 64u32);
                let mut rgba = vec![0u8; (w * h * 4) as usize];
                for y in 0..h {
                    let t = (y as f32) / ((h - 1) as f32);
                    // Smooth retail Halo CE Clear Afternoon sky gradient (matched to level-sielnt-cartagropher.mp4)
                    let r = (54.0 + t * 78.0) as u8;
                    let g = (88.0 + t * 76.0) as u8;
                    let b = (168.0 + t * 48.0) as u8;
                    for x in 0..w {
                        let o = ((y * w + x) * 4) as usize;
                        rgba[o] = r;
                        rgba[o + 1] = g;
                        rgba[o + 2] = b;
                        rgba[o + 3] = 255;
                    }
                }
                Some(halo_tags::bitmap::DecodedBitmap { width: w, height: h, rgba })
            } else {
                None
            };
            // Retail Halo CE `sky\sky_a30\skydusk0\shaders\sky dusk` uses a 64x64 greyscale mask (`a=255`)
            // modulated by a multi-stage dusk sky + starfield shader. Synthesize authentic Halo CE `a30` twilight sky!
            let sky_dusk_bm = if is_sky_model && slow.contains("sky dusk") {
                let (w, h) = (128u32, 128u32);
                let mut rgba = vec![0u8; (w * h * 4) as usize];
                for y in 0..h {
                    let t = (y as f32) / ((h - 1) as f32);
                    let r = (18.0 + t * t * 92.0) as u8;
                    let g = (28.0 + t * 92.0) as u8;
                    let b = (62.0 + t * 88.0) as u8;
                    for x in 0..w {
                        let o = ((y * w + x) * 4) as usize;
                        let hsh = x.wrapping_mul(374761393).wrapping_add(y.wrapping_mul(668265263)) ^ (x << 7);
                        let is_star = t < 0.62 && (hsh & 0xFF) == 0x5A;
                        if is_star {
                            let sb = (170 + (hsh >> 8) % 85) as u8;
                            rgba[o] = sb;
                            rgba[o + 1] = sb;
                            rgba[o + 2] = 255;
                        } else {
                            rgba[o] = r;
                            rgba[o + 1] = g;
                            rgba[o + 2] = b;
                        }
                        rgba[o + 3] = 255;
                    }
                }
                Some(halo_tags::bitmap::DecodedBitmap { width: w, height: h, rgba })
            } else if is_sky_model && slow.contains("horizon land") {
                // `horizon land` is a 256x256 greyscale luminance mask (`a=255`): tint to misty Halo twilight ridges!
                sh.bitmap.as_ref().map(|bm| {
                    let mut rgba = bm.rgba.clone();
                    for px in rgba.chunks_exact_mut(4) {
                        let lum = px[0] as f32 / 255.0;
                        px[0] = (lum * 56.0 + 14.0).min(255.0) as u8;
                        px[1] = (lum * 74.0 + 20.0).min(255.0) as u8;
                        px[2] = (lum * 68.0 + 26.0).min(255.0) as u8;
                        px[3] = ((lum * 190.0) as u8).clamp(40, 210);
                    }
                    halo_tags::bitmap::DecodedBitmap { width: bm.width, height: bm.height, rgba }
                })
            } else {
                None
            };
            let sky_water_bm = if is_sky_model && slow.contains("water simple") {
                let mut rgba = vec![0u8; 64 * 64 * 4];
                for y in 0..64u32 {
                    let t = (y as f32) / 63.0;
                    // Blend smoothly from b30 foggy horizon mist `(138, 168, 192)` into deep teal-slate sea `(58, 92, 114)`
                    let r = (138.0 * (1.0 - t) + 58.0 * t) as u8;
                    let g = (168.0 * (1.0 - t) + 92.0 * t) as u8;
                    let b = (192.0 * (1.0 - t) + 114.0 * t) as u8;
                    for x in 0..64u32 {
                        let i = ((y * 64 + x) * 4) as usize;
                        rgba[i] = r; rgba[i + 1] = g; rgba[i + 2] = b; rgba[i + 3] = 255;
                    }
                }
                Some(halo_tags::bitmap::DecodedBitmap { width: 64, height: 64, rgba })
            } else {
                None
            };
            let bm_ref = sky_clear_blue_bm.as_ref().or(sky_dusk_bm.as_ref()).or(sky_water_bm.as_ref()).or(sky_stars_bm.as_ref()).or(sh.bitmap.as_ref());
            let tidx = if let Some(bm) = bm_ref {
                // High-fidelity rectangular skyboxes (256x256 / 512x128) & 256x256 hero Master Chief!
                let (tex_w, tex_h): (u32, u32) = if is_sky_model {
                    if bm.width >= 512 && bm.width >= bm.height * 2 {
                        (512, 128)
                    } else if bm.width >= 256 || bm.height >= 256 {
                        (256, 256)
                    } else if bm.width >= 128 && bm.height >= 64 && bm.width > bm.height {
                        (128, 64)
                    } else {
                        (128, 128)
                    }
                } else if (is_cyborg && (slow.contains("armor") || slow.contains("visor")))
                    || (is_human_hero && (slow.contains("face_johnson") || (slow.contains("captain") && slow.contains("face"))))
                    || ((bm.width >= 256 || bm.height >= 256)
                        && (slow.contains("boulder")
                            || slow.contains("c10_lilypad")
                            || slow.contains("plant fern")
                            || slow.contains("broadleaf")
                            || slow.contains("tree")
                            || slow.contains("pine")))
                {
                    (256, 256)
                } else if is_hero_tex || bm.width >= 128 || bm.height >= 128 {
                    (128, 128)
                } else {
                    (64, 64)
                };
                let mut rgba = resample_rgba(bm, tex_w, tex_h);
                if is_sky_model && slow.contains("cloud") {
                    // Exact 1:1 Halo CE `b30` `clouds puffy light.schi` 2-stage shader:
                    // MAP[0] = `sky\clear afternoon\bitmaps\cloud mask` (1x1 A8 mask dissolving mesh borders to alpha=0!)
                    // MAP[1] = `clouds puffy light` tiled 6x6 across the sky canopy!
                    let cloud_mask = if slow.contains("puffy") {
                        map.decode_bitmap_by_path(r"sky\clear afternoon\bitmaps\cloud mask", 0)
                    } else {
                        None
                    };
                    if let Some(cm) = cloud_mask {
                        let mask_rgba = resample_rgba(&cm, tex_w, tex_h);
                        let src_clouds = rgba.clone();
                        for y in 0..tex_h {
                            let sy = (y * 6) % tex_h;
                            for x in 0..tex_w {
                                let sx = (x * 6) % tex_w;
                                let di = ((y * tex_w + x) * 4) as usize;
                                let si = ((sy * tex_w + sx) * 4) as usize;
                                let m_a = mask_rgba[di + 3] as u32;
                                let r = src_clouds[si] as u16;
                                let g = src_clouds[si + 1] as u16;
                                let b = src_clouds[si + 2] as u16;
                                let lum = ((r * 77 + g * 150 + b * 29) >> 8) as u32;
                                let c_a = lum.saturating_sub(95).saturating_mul(2).min(230);
                                rgba[di] = ((r * 92 / 100) + 22).min(255) as u8;
                                rgba[di + 1] = ((g * 94 / 100) + 18).min(255) as u8;
                                rgba[di + 2] = ((b * 97 / 100) + 12).min(255) as u8;
                                rgba[di + 3] = ((c_a * m_a) / 255) as u8;
                            }
                        }
                    } else {
                        let avg_a: u32 = rgba.chunks_exact(4).map(|px| px[3] as u32).sum::<u32>()
                            / (rgba.len() / 4).max(1) as u32;
                        if avg_a >= 235 {
                            for px in rgba.chunks_exact_mut(4) {
                                let lum = ((px[0] as u16 * 77 + px[1] as u16 * 150 + px[2] as u16 * 29) >> 8) as u16;
                                px[0] = ((px[0] as u16 * 90 / 100) + 26).min(255) as u8;
                                px[1] = ((px[1] as u16 * 92 / 100) + 22).min(255) as u8;
                                px[2] = ((px[2] as u16 * 96 / 100) + 14).min(255) as u8;
                                px[3] = ((lum.saturating_sub(115) * 2).min(205)) as u8;
                            }
                        }
                    }
                } else if key.contains("pelican") && (slow.contains("thruster") || slow.contains("lights")) {
                    // Retail Halo CE Pelican hover/jet thrusters scale with hover thrust (~0 during cruise);
                    // attenuate to subtle translucent blue-white glow so no solid white cone blocks Echo 419's rear doorway!
                    for px in rgba.chunks_exact_mut(4) {
                        px[0] = (px[0] as u16 * 10 / 100) as u8;
                        px[1] = (px[1] as u16 * 14 / 100) as u8;
                        px[2] = (px[2] as u16 * 20 / 100) as u8;
                        px[3] = (px[3] as u16 * 14 / 100) as u8;
                    }
                } else if key.contains("pelican") && is_opaque_tex && (slow.contains("hull") || slow.contains("bay") || slow.contains("cockpit")) {
                    // Retail Halo CE UNSC Pelican cool metallic steel-grey exterior & dark gunmetal troop bay (not dark green-olive!)
                    let is_ext_hull = slow.contains("hull");
                    for px in rgba.chunks_exact_mut(4) {
                        let lum = ((px[0] as u16 * 77 + px[1] as u16 * 150 + px[2] as u16 * 29) >> 8) as u16;
                        if is_ext_hull {
                            // Cool UNSC metallic titanium-grey exterior (matches retail Halo CE b30, zero olive/green shift)
                            let r = (px[0] as u16 * 35 + lum * 65) / 100;
                            let g = (px[1] as u16 * 35 + lum * 65) / 100;
                            let b = (px[2] as u16 * 35 + lum * 65) / 100;
                            px[0] = ((r * 74 / 100) + 4).min(255) as u8;
                            px[1] = ((g * 76 / 100) + 5).min(255) as u8;
                            px[2] = ((b * 82 / 100) + 7).min(255) as u8;
                        } else {
                            // Crisp steel-charcoal Pelican troop-bay interior preserving rivets, panels & warning trim!
                            let r = (px[0] as u16 * 55 + lum * 45) / 100;
                            let g = (px[1] as u16 * 55 + lum * 45) / 100;
                            let b = (px[2] as u16 * 55 + lum * 45) / 100;
                            px[0] = ((r * 62 / 100) + 6).min(255) as u8;
                            px[1] = ((g * 64 / 100) + 7).min(255) as u8;
                            px[2] = ((b * 70 / 100) + 8).min(255) as u8;
                        }
                    }
                } else if is_sky_model && slow.contains("space") {
                    for px in rgba.chunks_exact_mut(4) {
                        let l = px[0] as u16;
                        px[0] = ((l * 215) / 255).min(255) as u8;
                        px[1] = ((l * 235) / 255).min(255) as u8;
                        px[2] = (l + 10).min(255) as u8;
                        px[3] = 255;
                    }
                } else if is_cyborg && slow.contains("visor") {
                    // Iconic Master Chief reflective Metallic Gold MJOLNIR Mark V visor!
                    for (pi, px) in rgba.chunks_exact_mut(4).enumerate() {
                        let py = (pi as u32) / tex_w;
                        let grad = 1.0 - (py as f32 / tex_h.max(1) as f32) * 0.25;
                        let lum = (px[0] as f32 * 0.30 + px[1] as f32 * 0.59 + px[2] as f32 * 0.11) / 255.0;
                        let hi = (0.55 + lum * 0.65) * grad;
                        px[0] = (232.0 * hi + 18.0).clamp(0.0, 255.0) as u8;
                        px[1] = (176.0 * hi + 10.0).clamp(0.0, 255.0) as u8;
                        px[2] = (46.0 * hi + 4.0).clamp(0.0, 255.0) as u8;
                        px[3] = 255;
                    }
                } else if is_cyborg && slow.contains("armor") {
                    // Authentic Xbox Halo CE Master Chief Olive-Drab Sage Green MJOLNIR armor via multipurpose mask!
                    let mp_rgba = cyborg_mp.as_ref().map(|mp| resample_rgba(mp, tex_w, tex_h));
                    for (pi, px) in rgba.chunks_exact_mut(4).enumerate() {
                        let lum = (px[0] as f32 * 0.30 + px[1] as f32 * 0.59 + px[2] as f32 * 0.11) / 255.0;
                        let mask = if let Some(ref mp) = mp_rgba {
                            let m_a = mp[pi * 4 + 3] as f32 / 255.0;
                            let m_b = mp[pi * 4 + 2] as f32 / 255.0;
                            if m_a > 0.05 { m_a } else { (m_b * 1.15).clamp(0.0, 1.0) }
                        } else if lum > 0.26 {
                            1.0
                        } else {
                            0.0
                        };
                        // Blend between crisp charcoal-black techsuit (mask=0) and Olive-Drab Sage Green armor (mask=1)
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
                } else if is_crewman && is_opaque_tex && slow.contains("crewman_body") && !slow.contains("flesh") {
                    // Authentic UNSC Bridge/Cryo crewman uniform tints (slate-blue / maroon / mustard-ochre / olive) via multipurpose mask!
                    let mp_rgba = crewman_mp.as_ref().map(|mp| resample_rgba(mp, tex_w, tex_h));
                    let (tr, tg, tb): (f32, f32, f32) = match variant_number.rem_euclid(4) {
                        0 => (116.0, 124.0, 134.0), // UNSC slate-blue bridge crew
                        1 => (154.0, 62.0, 58.0),   // UNSC maroon-red bridge officer
                        2 => (178.0, 148.0, 70.0),  // UNSC ochre-yellow tech
                        _ => (112.0, 126.0, 96.0),  // UNSC olive-khaki crew
                    };
                    for (pi, px) in rgba.chunks_exact_mut(4).enumerate() {
                        let lum = (px[0] as f32 * 0.30 + px[1] as f32 * 0.59 + px[2] as f32 * 0.11) / 255.0;
                        let mask = if let Some(ref mp) = mp_rgba {
                            let m_a = mp[pi * 4 + 3] as f32 / 255.0;
                            let m_b = mp[pi * 4 + 2] as f32 / 255.0;
                            if m_a > 0.05 { m_a } else { (m_b * 1.15).clamp(0.0, 1.0) }
                        } else if lum > 0.45 {
                            0.85
                        } else {
                            0.0
                        };
                        let base_r = (px[0] as f32 * 0.92).min(235.0);
                        let base_g = (px[1] as f32 * 0.92).min(235.0);
                        let base_b = (px[2] as f32 * 0.92).min(235.0);
                        let u_r = (lum * tr * 1.25 + 10.0).min(245.0);
                        let u_g = (lum * tg * 1.25 + 10.0).min(245.0);
                        let u_b = (lum * tb * 1.25 + 10.0).min(245.0);
                        px[0] = (base_r * (1.0 - mask) + u_r * mask).clamp(0.0, 255.0) as u8;
                        px[1] = (base_g * (1.0 - mask) + u_g * mask).clamp(0.0, 255.0) as u8;
                        px[2] = (base_b * (1.0 - mask) + u_b * mask).clamp(0.0, 255.0) as u8;
                        px[3] = 255;
                    }
                } else if is_opaque_tex && !is_sky_model {
                    let is_marine_armor = is_human_hero
                        && (slow.contains("marine_helmet") || slow.contains("marine_torso") || slow.contains("marine_arms") || slow.contains("marine_legs"));
                    for px in rgba.chunks_exact_mut(4) {
                        if is_marine_armor {
                            let lum = px[0] as f32 * 0.30 + px[1] as f32 * 0.59 + px[2] as f32 * 0.11;
                            let spec = ((lum - 115.0).max(0.0) * 0.28).min(38.0);
                            px[0] = ((px[0] as f32 * 1.16 + 14.0 + spec).min(255.0)) as u8;
                            px[1] = ((px[1] as f32 * 1.22 + 16.0 + spec).min(255.0)) as u8;
                            px[2] = ((px[2] as f32 * 1.16 + 14.0 + spec).min(255.0)) as u8;
                        } else {
                            px[0] = ((px[0] as f32 * 1.18 + 10.0).min(255.0)) as u8;
                            px[1] = ((px[1] as f32 * 1.18 + 10.0).min(255.0)) as u8;
                            px[2] = ((px[2] as f32 * 1.20 + 10.0).min(255.0)) as u8;
                        }
                        px[3] = 255;
                    }
                } else if is_cortana {
                    // Authentic Xbox Halo CE Cortana translucent luminous violet-magenta + cyan circuitry hologram
                    // using real Map 1 (`cortana_body`) preserving face, eyes, lips, hair & circuitry!
                    for px in rgba.chunks_exact_mut(4) {
                        let lum = ((px[0] as u16 * 77 + px[1] as u16 * 150 + px[2] as u16 * 29) >> 8) as u16;
                        // Boost dark Xbox hologram base map so face & luminous violet/cyan data lines pop clearly
                        let hi = ((lum * 145) / 100).min(255);
                        px[0] = ((hi * 175) / 255 + 48).min(245) as u8;
                        px[1] = ((hi * 118) / 255 + 24).min(225) as u8;
                        px[2] = ((hi * 225) / 255 + 78).min(255) as u8;
                        px[3] = ((lum * 95) / 255 + 150).min(238) as u8;
                    }
                } else if blend == PROP_BLEND_ADDITIVE {
                    let is_area_light = slow.contains("area light") || slow.contains("light fixture");
                    for px in rgba.chunks_exact_mut(4) {
                        let luma = px[0].max(px[1]).max(px[2]);
                        px[3] = if is_area_light { ((luma as u16 * 45) / 100) as u8 } else { luma };
                    }
                } else if blend == PROP_BLEND_ALPHA_BLEND && !is_sky_model {
                    // Retail Halo CE `shader_transparent_glass` (`sGLA`) stores 255 alpha in its bitmap and
                    // computes Fresnel/tint translucency in the pixel shader. Lower opaque glass bitmaps to
                    // authentic translucent glass so cryo tube doors & vehicle windshields are see-through!
                    let is_glass = slow.contains("glass")
                        || slow.contains("window")
                        || slow.contains("canopy")
                        || slow.contains("windshield")
                        || key.contains("cryotube");
                    if is_glass {
                        let avg_a: u32 = rgba.chunks_exact(4).map(|px| px[3] as u32).sum::<u32>()
                            / (rgba.len() / 4).max(1) as u32;
                        if avg_a >= 220 {
                            let is_cryo = key.contains("cryotube");
                            for px in rgba.chunks_exact_mut(4) {
                                if is_cryo {
                                    // Frosted pale icy cyan-white cryo tube glass (~25% opacity)
                                    px[0] = ((px[0] as u16 / 2) + 84).min(255) as u8;
                                    px[1] = ((px[1] as u16 / 2) + 110).min(255) as u8;
                                    px[2] = ((px[2] as u16 / 2) + 122).min(255) as u8;
                                    px[3] = 64;
                                } else {
                                    // Tinted translucent vehicle/scenery glass (~34% opacity)
                                    px[0] = ((px[0] as u16 * 3 / 4) + 32).min(255) as u8;
                                    px[1] = ((px[1] as u16 * 3 / 4) + 40).min(255) as u8;
                                    px[2] = ((px[2] as u16 * 3 / 4) + 48).min(255) as u8;
                                    px[3] = 88;
                                }
                            }
                        }
                    }
                }
                let want_mips = !is_sky_model;
                let alpha_cutout = blend == PROP_BLEND_ALPHA_TEST;
                let mip_tag = if want_mips { 'm' } else { 'n' };
                let tkey = if is_crewman && slow.contains("crewman_body") && !slow.contains("flesh") {
                    format!("p{}{}x{}_v{}_{}_{}", mip_tag, tex_w, tex_h, variant_number.rem_euclid(4), blend, sh.path.to_ascii_lowercase())
                } else {
                    format!("p{}{}x{}_{}_{}", mip_tag, tex_w, tex_h, blend, sh.path.to_ascii_lowercase())
                };
                if is_foliage_bb {
                    shader_bb_rgba.push(Some((tex_w as u32, tex_h as u32, rgba.clone())));
                }
                add_tex(out, textures, tex_keys, &tkey, &rgba, tex_w, tex_h, fmt, want_mips, alpha_cutout)
            } else {
                if is_foliage_bb {
                    shader_bb_rgba.push(None);
                }
                fallback_tex
            };
            shader_tex.push((tidx, blend));
        }

        // For animated doors, detect split-leaf panels vs frame using node index + centroid along the wider horizontal axis!
        let mut door_flags = 0u16;
        if is_sky_model {
            door_flags |= PROP_MODEL_SKY;
        } else if key.contains("lifepod") || key.contains("lifeboat") {
            door_flags |= PROP_MODEL_AIRCRAFT | PROP_MODEL_VEHICLE | PROP_MODEL_CRASH_POD;
        } else if key.contains("pelican") || key.contains("longsword") || key.contains("dropship") || key.contains("banshee") || key.contains("fighter") {
            door_flags |= PROP_MODEL_AIRCRAFT | PROP_MODEL_VEHICLE;
        } else if key.contains("warthog") || key.contains("ghost") || key.contains("scorpion") || key.contains("chair") || key.contains("cryotube") {
            door_flags |= PROP_MODEL_VEHICLE;
        }
        let mut door_slide_axis = [0.0f32, 1.0, 0.0];
        let mut door_slide_dist = 0.0f32;
        let slide_axis_idx: usize = if scale[0] > scale[1] { 0 } else { 1 };
        let is_biped = key.contains("characters\\") && !mode.nodes.is_empty();
        let mut node_limb: Vec<i8> = Vec::new();
        let z_min = center[2] - scale[2];
        let h_span = scale[2] * 2.0;
        let mut limb_pivots: [[f32; 3]; 11] = [
            [center[0], center[1], z_min + h_span * 0.50],
            [center[0], center[1], z_min + h_span * 0.62],
            [center[0], center[1], z_min + h_span * 0.84],
            [center[0], center[1] + scale[1] * 0.35, z_min + h_span * 0.78],
            [center[0], center[1] + scale[1] * 0.62, z_min + h_span * 0.75],
            [center[0], center[1] - scale[1] * 0.35, z_min + h_span * 0.78],
            [center[0], center[1] - scale[1] * 0.62, z_min + h_span * 0.75],
            [center[0], center[1] + scale[1] * 0.20, z_min + h_span * 0.50],
            [center[0], center[1] + scale[1] * 0.20, z_min + h_span * 0.26],
            [center[0], center[1] - scale[1] * 0.20, z_min + h_span * 0.50],
            [center[0], center[1] - scale[1] * 0.20, z_min + h_span * 0.26],
        ];
        let mut hand_marker: [f32; 3] = [center[0] + scale[0] * 0.55, center[1] - scale[1] * 0.42, z_min + h_span * 0.58];
        let mut idle_quat: [[i8; 4]; 11] = [[0, 0, 0, 127]; 11];
        let mut idle_dpos: [[i16; 3]; 11] = [[0; 3]; 11];
        let mut sit_quat: [[i8; 4]; 11] = [[0, 0, 0, 127]; 11];
        let mut sit_dpos: [[i16; 3]; 11] = [[0; 3]; 11];
        let mut has_sit_pose: u8 = 0;
        let mut markers: [PackPropMarker; 8] = [PackPropMarker::default(); 8];
        let mut marker_count: u8 = 0;
        let mut jaw_pivot: [f32; 3] = [center[0], center[1], z_min + h_span * 0.82];
        let mut jaw_open_quat: [i8; 4] = [0, 0, 0, 127];
        let mut jaw_open_dpos: [i16; 3] = [0; 3];
        let mut has_jaw: u8 = 0;
        if is_biped {
            // Tier 3: Walk exact Xbox `mode.nodes` parent hierarchy for all 11 articulated limb pivots & `r_hand` marker!
            let q_conj = |q: [f32; 4]| [-q[0], -q[1], -q[2], q[3]];
            let q_mul = |a: [f32; 4], b: [f32; 4]| [
                a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
                a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
                a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
                a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
            ];
            let q_rot = |q: [f32; 4], v: [f32; 3]| {
                let tx = 2.0 * (q[1] * v[2] - q[2] * v[1]);
                let ty = 2.0 * (q[2] * v[0] - q[0] * v[2]);
                let tz = 2.0 * (q[0] * v[1] - q[1] * v[0]);
                [
                    v[0] + q[3] * tx + (q[1] * tz - q[2] * ty),
                    v[1] + q[3] * ty + (q[2] * tx - q[0] * tz),
                    v[2] + q[3] * tz + (q[0] * ty - q[1] * tx),
                ]
            };
            let mut n_pos: Vec<[f32; 3]> = vec![[0.0; 3]; mode.nodes.len()];
            let mut n_rot: Vec<[f32; 4]> = vec![[0.0, 0.0, 0.0, 1.0]; mode.nodes.len()];
            let mut has_spine1 = false;
            for (ni, nd) in mode.nodes.iter().enumerate() {
                let lq = q_conj(nd.rot);
                if nd.parent >= 0 && (nd.parent as usize) < ni {
                    let pi = nd.parent as usize;
                    let rp = q_rot(n_rot[pi], nd.pos);
                    n_pos[ni] = [n_pos[pi][0] + rp[0], n_pos[pi][1] + rp[1], n_pos[pi][2] + rp[2]];
                    n_rot[ni] = q_mul(n_rot[pi], lq);
                } else {
                    n_pos[ni] = nd.pos;
                    n_rot[ni] = lq;
                }
                let nl = nd.name.to_ascii_lowercase();
                if nl.contains("pelvis") { limb_pivots[0] = n_pos[ni]; }
                else if nl.contains("spine1") || nl.contains("chest") { limb_pivots[1] = n_pos[ni]; has_spine1 = true; }
                else if !has_spine1 && nl.contains("spine") { limb_pivots[1] = n_pos[ni]; }
                else if nl.contains("head") { limb_pivots[2] = n_pos[ni]; }
                else if nl.contains("l upperarm") { limb_pivots[3] = n_pos[ni]; }
                else if nl.contains("l forearm") { limb_pivots[4] = n_pos[ni]; }
                else if nl.contains("r upperarm") { limb_pivots[5] = n_pos[ni]; }
                else if nl.contains("r forearm") { limb_pivots[6] = n_pos[ni]; }
                else if nl.contains("l thigh") { limb_pivots[7] = n_pos[ni]; }
                else if nl.contains("l calf") { limb_pivots[8] = n_pos[ni]; }
                else if nl.contains("r thigh") { limb_pivots[9] = n_pos[ni]; }
                else if nl.contains("r calf") { limb_pivots[10] = n_pos[ni]; }
                if nl.contains("r hand") { hand_marker = n_pos[ni]; }
            }
            if let Some((iq, idp)) = halo_tags::anim::extract_biped_idle_pose(map, model_path, &mode.nodes) {
                idle_quat = iq;
                idle_dpos = idp;
            }
            if let Some((jp, jq, jdp)) = halo_tags::anim::extract_biped_jaw_talk_pose(map, model_path, &mode.nodes) {
                jaw_pivot = jp;
                jaw_open_quat = jq;
                jaw_open_dpos = jdp;
                has_jaw = 1;
            }
            if let Some((sq, sdp)) = halo_tags::anim::extract_biped_sit_pose(map, model_path, &mode.nodes) {
                sit_quat = sq;
                sit_dpos = sdp;
                has_sit_pose = 1;
            }
            door_flags |= PROP_MODEL_BIPED;
            node_limb.resize(mode.nodes.len(), 11);
            for (ni, _nd) in mode.nodes.iter().enumerate() {
                let mut cur = ni as i16;
                let mut grp: i8 = 11;
                let mut guard = 0;
                while cur >= 0 && (cur as usize) < mode.nodes.len() && guard < 16 {
                    let nl = mode.nodes[cur as usize].name.to_ascii_lowercase();
                    if nl.contains("jaw") || nl.contains("lip lower") { grp = 21; break; }
                    if nl.contains("head") || nl.contains("neck") { grp = 12; break; }
                    if nl.contains("l forearm") || nl.contains("l hand") { grp = 14; break; }
                    if nl.contains("l upperarm") { grp = 13; break; }
                    if nl.contains("r forearm") || nl.contains("r hand") { grp = 16; break; }
                    if nl.contains("r upperarm") { grp = 15; break; }
                    if nl.contains("l calf") || nl.contains("l foot") { grp = 18; break; }
                    if nl.contains("l thigh") { grp = 17; break; }
                    if nl.contains("r calf") || nl.contains("r foot") { grp = 20; break; }
                    if nl.contains("r thigh") { grp = 19; break; }
                    if nl.contains("clavicle") || nl.contains("spine") || nl.contains("chest") { grp = 11; break; }
                    if nl.contains("pelvis") { grp = 10; break; }
                    cur = mode.nodes[cur as usize].parent;
                    guard += 1;
                }
                node_limb[ni] = grp;
            }
        } else if is_door {
            if key.contains("blast") || key.contains("jeff") {
                door_flags = PROP_MODEL_LIFT_DOOR;
                door_slide_axis = [0.0, 0.0, 1.0];
                door_slide_dist = (scale[2] * 1.75).clamp(0.6, 2.2);
            } else {
                door_flags = PROP_MODEL_DOUBLE_LEAF;
                door_slide_axis = if slide_axis_idx == 0 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
                door_slide_dist = (scale[slide_axis_idx] * 0.92).clamp(0.45, 1.4);
            }
        } else if key.contains("cryotube") {
            // Retail `cryotube` has node 1 = `frame cryo tube door` which slides open on `(unit_open cryotube_1)`!
            door_flags |= PROP_MODEL_LIFT_DOOR;
            door_slide_axis = [0.0, 0.0, 1.0];
            door_slide_dist = 1.15;
        }

        // Cook up to 8 named Xbox `mode.markers` (model-space rest positions + limb index)
        if !mode.markers.is_empty() {
            let q_conj = |q: [f32; 4]| [-q[0], -q[1], -q[2], q[3]];
            let q_mul = |a: [f32; 4], b: [f32; 4]| [
                a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
                a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
                a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
                a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
            ];
            let q_rot = |q: [f32; 4], v: [f32; 3]| {
                let tx = 2.0 * (q[1] * v[2] - q[2] * v[1]);
                let ty = 2.0 * (q[2] * v[0] - q[0] * v[2]);
                let tz = 2.0 * (q[0] * v[1] - q[1] * v[0]);
                [
                    v[0] + q[3] * tx + (q[1] * tz - q[2] * ty),
                    v[1] + q[3] * ty + (q[2] * tx - q[0] * tz),
                    v[2] + q[3] * tz + (q[0] * ty - q[1] * tx),
                ]
            };
            let mut m_npos = vec![[0.0f32; 3]; mode.nodes.len()];
            let mut m_nrot = vec![[0.0f32, 0.0, 0.0, 1.0]; mode.nodes.len()];
            for (ni, nd) in mode.nodes.iter().enumerate() {
                let lq = q_conj(nd.rot);
                if nd.parent >= 0 && (nd.parent as usize) < ni {
                    let pi = nd.parent as usize;
                    let rp = q_rot(m_nrot[pi], nd.pos);
                    m_npos[ni] = [m_npos[pi][0] + rp[0], m_npos[pi][1] + rp[1], m_npos[pi][2] + rp[2]];
                    m_nrot[ni] = q_mul(m_nrot[pi], lq);
                } else {
                    m_npos[ni] = nd.pos;
                    m_nrot[ni] = lq;
                }
            }
            // Prioritize cutscene/vehicle attachment markers first so they never get truncated by the 8-slot cap
            let mut ordered: Vec<&halo_tags::model::ModelMarker> = mode.markers.iter().collect();
            ordered.sort_by_key(|mk| {
                let ml = mk.name.to_ascii_lowercase();
                if ml.contains("hand") || ml.contains("pipe") || ml.contains("mouth") || ml.contains("driver")
                    || ml.contains("gunner") || ml.contains("passenger") || ml.contains("rider") || ml.contains("head")
                    || ml.contains("seat") || ml.contains("body") || ml.contains("camera")
                {
                    0u8
                } else {
                    1u8
                }
            });
            for mk in ordered.into_iter().take(8) {
                let ni = mk.node_index as usize;
                let wpos = if ni < m_npos.len() {
                    let rp = q_rot(m_nrot[ni], mk.pos);
                    [m_npos[ni][0] + rp[0], m_npos[ni][1] + rp[1], m_npos[ni][2] + rp[2]]
                } else {
                    mk.pos
                };
                let lidx = if is_biped && ni < node_limb.len() {
                    (node_limb[ni] - 10).clamp(0, 10) as u8
                } else {
                    0xFF
                };
                let hash = fnv1a_lower(mk.name.as_bytes());
                markers[marker_count as usize] = PackPropMarker {
                    name_hash: hash,
                    limb_idx: lidx,
                    _pad: [0; 3],
                    pos: wpos,
                };
                marker_count += 1;
            }
        }

        // Helper: cook one triangle list into `(part_off, part_count, tri_count)` inside `out`
        struct TmpTri {
            verts: [halo_tags::model::ModelVertex; 3],
            tex: u16,
            blend: u8,
            leaf: i8,
        }
        let emit_tris_as_parts = |tris: &[halo_tags::model::ModelTriangle],
                                  out_buf: &mut Vec<u8>|
         -> Option<(u32, u16, u16)> {
            let mut kept: Vec<TmpTri> = Vec::with_capacity(tris.len());
            for (ti, tri) in tris.iter().enumerate() {
                if step > 1 && (ti % step) != 0 {
                    continue;
                }
                let (tex, blend) = shader_tex
                    .get(tri.shader_index)
                    .copied()
                    .unwrap_or((fallback_tex, PROP_BLEND_OPAQUE));
                let leaf: i8 = if is_biped {
                    100
                } else if is_door {
                    if (door_flags & PROP_MODEL_LIFT_DOOR) != 0 {
                        1
                    } else {
                        let c = (tri.verts[0].pos[slide_axis_idx]
                            + tri.verts[1].pos[slide_axis_idx]
                            + tri.verts[2].pos[slide_axis_idx])
                            / 3.0;
                        if c < center[slide_axis_idx] { -1 } else { 1 }
                    }
                } else if key.contains("cryotube") {
                    if tri.verts[0].node0 == 1 || tri.verts[1].node0 == 1 || tri.verts[2].node0 == 1 { 1 } else { 0 }
                } else {
                    0
                };
                kept.push(TmpTri { verts: tri.verts, tex, blend, leaf });
            }
            let mut groups: Vec<(u16, u8, i8)> = Vec::new();
            for t in &kept {
                let k = (t.tex, t.blend, t.leaf);
                if !groups.contains(&k) {
                    groups.push(k);
                }
            }
            groups.sort_by_key(|&(_, blend, leaf)| (blend, leaf));

            let mut parts: Vec<PackPropPart> = Vec::with_capacity(groups.len());
            let mut total_tris: u32 = 0;
            for (tex, blend, leaf) in groups {
                let mut verts: Vec<PackPropVert> = Vec::new();
                let mut skins: Vec<PackPropSkin> = Vec::new();
                for t in kept.iter().filter(|t| t.tex == tex && t.blend == blend && t.leaf == leaf) {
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
                    let nx = e1[1] * e2[2] - e1[2] * e2[1];
                    let ny = e1[2] * e2[0] - e1[0] * e2[2];
                    let nz = e1[0] * e2[1] - e1[1] * e2[0];
                    let nl = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-6);
                    let fnorm = [nx / nl, ny / nl, nz / nl];

                    // PSP GE `GU_TEXTURE_16BIT` is UNSIGNED `u16`: shift using non-negative floor so zero
                    // prop/skybox/foliage triangles ever cross `0 <-> 65535`!
                    let uv_shift_u = crate::non_negative_uv_shift(
                        [t.verts[0].uv[0], t.verts[1].uv[0], t.verts[2].uv[0]],
                        15.9,
                        8.0,
                    );
                    let uv_shift_v = crate::non_negative_uv_shift(
                        [t.verts[0].uv[1], t.verts[1].uv[1], t.verts[2].uv[1]],
                        15.9,
                        8.0,
                    );
                    for v in &t.verts {
                        // Smooth Gouraud lighting using Bungie's exact Xbox 11-11-10 authored vertex normals!
                        let vnl = (v.normal[0] * v.normal[0] + v.normal[1] * v.normal[1] + v.normal[2] * v.normal[2]).sqrt();
                        let n = if vnl > 0.2 {
                            [v.normal[0] / vnl, v.normal[1] / vnl, v.normal[2] / vnl]
                        } else {
                            fnorm
                        };
                        let ndotl = n[0] * 0.32 + n[1] * 0.28 + n[2] * 0.86;
                        let shade = if is_sky_model || blend == PROP_BLEND_ADDITIVE {
                            255u32
                        } else {
                            (190.0 + ndotl.clamp(-0.6, 1.0) * 65.0).clamp(144.0, 255.0) as u32
                        };
                        let sh5 = ((shade as u16) >> 3).min(31);
                        let sh6 = ((shade as u16) >> 2).min(63);
                        let color565: u16 = sh5 | (sh6 << 5) | (sh5 << 11);

                        let qx = (((v.pos[0] - center[0]) / scale[0]).clamp(-1.0, 1.0) * 32767.0).round() as i16;
                        let qy = (((v.pos[1] - center[1]) / scale[1]).clamp(-1.0, 1.0) * 32767.0).round() as i16;
                        let qz = (((v.pos[2] - center[2]) / scale[2]).clamp(-1.0, 1.0) * 32767.0).round() as i16;
                        let su = (v.uv[0] - uv_shift_u).clamp(0.0, 15.99);
                        let sv = (v.uv[1] - uv_shift_v).clamp(0.0, 15.99);
                        let qu = (su * 2048.0).round().clamp(0.0, 32767.0) as i16;
                        let qv = (sv * 2048.0).round().clamp(0.0, 32767.0) as i16;
                        verts.push(PackPropVert { u: qu, v: qv, color: color565, x: qx, y: qy, z: qz });
                        if is_biped {
                            let mut l0 = (node_limb.get(v.node0 as usize).copied().unwrap_or(11) - 10).clamp(0, 11) as u8;
                            let mut l1 = (node_limb.get(v.node1 as usize).copied().unwrap_or(11) - 10).clamp(0, 11) as u8;
                            if has_jaw != 0 && l0 == 2 && !node_limb.iter().any(|&g| g == 21) {
                                let dx_j = v.pos[0] - jaw_pivot[0];
                                let dz_j = v.pos[2] - jaw_pivot[2];
                                if dx_j > 0.004 && dz_j < 0.014 && dz_j > -0.048 {
                                    l0 = 11;
                                    l1 = 2;
                                }
                            }
                            let w0 = (v.weight0 * 255.0).round().clamp(0.0, 255.0) as u8;
                            skins.push(PackPropSkin {
                                limbs: (l0 & 0x0F) | ((l1 & 0x0F) << 4),
                                weight0: w0,
                            });
                        }
                    }
                }
                if verts.len() < 3 {
                    continue;
                }
                total_tris += (verts.len() / 3) as u32;
                align16(out_buf);
                let voff = out_buf.len() as u32;
                for pv in &verts {
                    write_raw(out_buf, pv);
                }
                let skin_off = if !skins.is_empty() {
                    while (out_buf.len() & 3) != 0 {
                        out_buf.push(0);
                    }
                    let so = out_buf.len() as u32;
                    for sk in &skins {
                        write_raw(out_buf, sk);
                    }
                    so
                } else {
                    0u32
                };
                parts.push(PackPropPart {
                    tex_index: tex,
                    blend,
                    leaf_side: leaf,
                    vert_off: voff,
                    vert_count: verts.len() as u32,
                    skin_off,
                });
            }
            if parts.is_empty() {
                return None;
            }
            align16(out_buf);
            let poff = out_buf.len() as u32;
            for pt in &parts {
                write_raw(out_buf, pt);
            }
            Some((poff, parts.len() as u16, total_tris.min(u16::MAX as u32) as u16))
        };

        // Build ordered LOD list (0 = highest detail -> lod_count-1 = simplest):
        // 1. All distinct native Halo CE LODs with their on-screen pixel thresholds (scaled 480p -> 272p PSP)
        // 2. If only 1 native level exists, generate a ~25% simplified watertight copy
        // 3. For trees & bushes, append a 2-triangle camera-facing billboard sprite as the final level!
        const PX_480_TO_272: f32 = 272.0 / 480.0;
        let mut lods = [PackPropLod::default(); MAX_PROP_LODS];
        let mut lod_count = 0usize;

        if is_sky_model {
            let (poff, pcnt, tcnt) = emit_tris_as_parts(&mode.triangles, out)?;
            lods[0] = PackPropLod { part_off: poff, part_count: pcnt, tri_count: tcnt, min_px: 0.0 };
            lod_count = 1;
        } else {
            // Reserve 1 slot for tree billboard if applicable
            let max_mesh_lods = if is_foliage_bb { MAX_PROP_LODS - 1 } else { MAX_PROP_LODS };
            let mut chosen_native: Vec<(f32, Vec<halo_tags::model::ModelTriangle>)> = Vec::new();
            if native_lods.len() <= max_mesh_lods {
                for &(_li, cut480, ref tris) in &native_lods {
                    chosen_native.push((cut480 * PX_480_TO_272, tris.clone()));
                }
            } else {
                // Keep highest, lowest, and evenly spaced intermediate native levels
                for slot in 0..max_mesh_lods {
                    let src_i = (slot * (native_lods.len() - 1)) / (max_mesh_lods - 1).max(1);
                    let (_li, cut480, ref tris) = native_lods[src_i];
                    chosen_native.push((cut480 * PX_480_TO_272, tris.clone()));
                }
            }

            // Emit native LODs with realistic PSP 272p thresholds (never drop bipeds at 0.7-1.8 wu!).
            for (ci, (raw_px, tris)) in chosen_native.iter().enumerate() {
                if let Some((poff, pcnt, tcnt)) = emit_tris_as_parts(tris, out) {
                    let fallback_px = match ci {
                        0 => 24.0,
                        1 => 14.0,
                        2 => 8.0,
                        _ => 0.0,
                    };
                    let mut mpx = if *raw_px >= 6.0 { *raw_px } else { fallback_px };
                    if is_biped {
                        // Retail Halo `mode` cutoffs assume 480p full-height projection, whereas `radius` is
                        // the tight torso bound (~0.47 wu). Cap biped thresholds so actors stay full LOD0 up to ~10-14 wu!
                        let cap = match ci {
                            0 => 24.0,
                            1 => 13.0,
                            2 => 7.0,
                            _ => 0.0,
                        };
                        mpx = mpx.min(cap);
                    } else if is_indoor_map {
                        // Pillar of Autumn rooms are compact & indoor-PVS culled: keep indoor props crisp!
                        let cap = match ci {
                            0 => 14.0,
                            1 => 8.0,
                            _ => 0.0,
                        };
                        mpx = mpx.min(cap);
                    } else {
                        let cap = match ci {
                            0 => 32.0,
                            1 => 18.0,
                            2 => 10.0,
                            _ => 0.0,
                        };
                        mpx = mpx.min(cap);
                    }
                    lods[lod_count] = PackPropLod { part_off: poff, part_count: pcnt, tri_count: tcnt, min_px: mpx };
                    lod_count += 1;
                }
            }
            if lod_count == 0 {
                return None;
            }

            // On indoor maps (`a10`), NEVER crush compact props (< 900 tris) into 25% melted blobs!
            // Outdoors, only synthesize a distant simplified mesh for heavy props (> 220 tris) or large trees.
            let min_tri_for_simp = if is_indoor_map { 900 } else { 60 };
            let need_extra_simp = (lod_count == 1 && mode.triangles.len() >= min_tri_for_simp)
                || (!is_indoor_map && lod_count >= 2 && lods[lod_count - 1].tri_count > 500);
            if need_extra_simp && lod_count < max_mesh_lods {
                let src_tris = if lod_count == 1 {
                    &mode.triangles
                } else {
                    &chosen_native.last().unwrap().1
                };
                let simp_tris = if is_foliage_bb {
                    crate::lod_simplify::simplify_foliage_cards(src_tris, 0.28)
                } else {
                    crate::lod_simplify::simplify_model_triangles(src_tris, 0.30)
                };
                if simp_tris.len() + 4 < src_tris.len() {
                    if let Some((poff, pcnt, tcnt)) = emit_tris_as_parts(&simp_tris, out) {
                        if lod_count == 1 {
                            // Distance-calibrated 3D LOD1 cutoff (focal_px=216): ALWAYS >= 30 wu (~91 m), NEVER near player!
                            lods[0].min_px = if is_foliage_bb {
                                (2.0 * radius * 216.0 / 32.0).clamp(22.0, 44.0)
                            } else if is_indoor_map {
                                10.0
                            } else {
                                (2.0 * radius * 216.0 / 30.0).clamp(6.0, 22.0)
                            };
                        } else {
                            lods[lod_count - 1].min_px = 14.0;
                        }
                        lods[lod_count] = PackPropLod { part_off: poff, part_count: pcnt, tri_count: tcnt, min_px: 0.0 };
                        lod_count += 1;
                    }
                    // For huge distant outdoor landmarks whose simplified LOD still exceeds 450 tris (e.g. b30 3k-4k arches)
                    if !is_foliage_bb && !is_indoor_map && lod_count < max_mesh_lods && lods[lod_count - 1].tri_count > 450 {
                        let far_tris = crate::lod_simplify::simplify_model_triangles(&simp_tris, 0.35);
                        if far_tris.len() + 8 < simp_tris.len() {
                            if let Some((poff, pcnt, tcnt)) = emit_tris_as_parts(&far_tris, out) {
                                lods[lod_count - 1].min_px = 11.0;
                                lods[lod_count] = PackPropLod { part_off: poff, part_count: pcnt, tri_count: tcnt, min_px: 0.0 };
                                lod_count += 1;
                            }
                        }
                    }
                }
            }

            // Ensure strictly decreasing pixel thresholds across mesh levels
            for i in 0..lod_count.saturating_sub(1) {
                if lods[i].min_px < 6.0 {
                    lods[i].min_px = (18.0 / ((i + 1) as f32)).max(6.0);
                }
                if i > 0 && lods[i].min_px >= lods[i - 1].min_px * 0.80 {
                    lods[i].min_px = (lods[i - 1].min_px * 0.58).max(5.5);
                }
            }

            // For trees and bushes, bake a 64x64 RGBA4444 camera-facing billboard sprite as the last LOD!
            if is_foliage_bb && lod_count < MAX_PROP_LODS {
                let bb_rgba = crate::lod_simplify::bake_tree_billboard(&mode, &shader_bb_rgba, bmin, bmax, 64);
                let bb_opaque = bb_rgba.chunks_exact(4).filter(|p| p[3] > 0).count();
                if bb_opaque >= 24 {
                    let bb_key = format!("bb64_{}", cache_key);
                    let bb_tex = add_tex(out, textures, tex_keys, &bb_key, &bb_rgba, 64, 64, PROP_TEX_RGBA4444, true, true);
                    // 2-triangle upright quad spanning [-1..+1] X and [-1..+1] Z at Y=0
                    let qv = |x: i16, z: i16, u: i16, v: i16| PackPropVert {
                        u,
                        v,
                        color: 0xFFFF,
                        x,
                        y: 0,
                        z,
                    };
                    let bb_verts = [
                        qv(-32767, -32767, 0, 2048),
                        qv(32767, -32767, 2048, 2048),
                        qv(32767, 32767, 2048, 0),
                        qv(-32767, -32767, 0, 2048),
                        qv(32767, 32767, 2048, 0),
                        qv(-32767, 32767, 0, 0),
                    ];
                    align16(out);
                    let voff = out.len() as u32;
                    for pv in &bb_verts {
                        write_raw(out, pv);
                    }
                    align16(out);
                    let poff = out.len() as u32;
                    let bb_part = PackPropPart {
                        tex_index: bb_tex,
                        blend: PROP_BLEND_ALPHA_TEST,
                        leaf_side: 0,
                        vert_off: voff,
                        vert_count: 6,
                        skin_off: 0,
                    };
                    write_raw(out, &bb_part);
                    // Distant tree/bush billboard beyond ~58 wu (~177 m) so mid-ground foliage stays lush 3D
                    // without skinny needle LOD1 collapse, while distant canopy renders at 2 tris/tree!
                    let dist_cal = (2.0 * radius * 216.0 / 115.0).clamp(4.0, 16.0);
                    let prev_min = if lod_count >= 2 {
                        dist_cal.min(lods[lod_count - 2].min_px * 0.65)
                    } else {
                        dist_cal
                    };
                    lods[lod_count - 1].min_px = prev_min;
                    lods[lod_count] = PackPropLod {
                        part_off: poff,
                        part_count: 1,
                        tri_count: 2,
                        min_px: 0.0,
                    };
                    lod_count += 1;
                    door_flags |= PROP_MODEL_BILLBOARD_LAST;
                }
            }
            // Simplest LOD always has min_px = 0.0
            lods[lod_count - 1].min_px = 0.0;
        }

        // Use the reserved bytes of the v6 model record. Old packs have
        // zeroes here and continue to use their previous animation path.
        let mut motion_page = 0;
        let mut counts = [0u8; 2];
        if is_biped {
            let clips = halo_tags::anim::extract_biped_gaits(map, model_path, &mode.nodes);
            if clips.iter().any(Option::is_some) {
                let page = out.len().div_ceil(256);
                motion_page = u16::try_from(page).ok()?;
                out.resize(page * 256, 0);
                for (count, clip) in counts.iter_mut().zip(clips) {
                    let Some(clip) = clip else { continue };
                    *count = clip.orig_ticks as u8;
                    for (i, &limb_quat) in clip.limb_quats.iter().enumerate() {
                        write_raw(out, &pack_format::script_pack::PackCutAnimFrame {
                            limb_quat,
                            limb_dpos: clip.limb_dpos[i],
                            root_pos: clip.root_pos[i],
                            root_yaw: clip.root_yaw[i],
                            _pad: 0,
                        });
                    }
                }
            }
        }
        let midx = models.len() as u16;
        models.push(PackPropModel {
            center,
            scale,
            radius,
            door_slide_axis,
            door_slide_dist,
            part_off: lods[0].part_off,
            part_count: lods[0].part_count,
            flags: door_flags,
            limb_pivots,
            hand_marker,
            idle_quat,
            idle_dpos,
            has_sit_pose,
            marker_count,
            sit_quat,
            sit_dpos,
            motion_page,
            markers,
            jaw_pivot,
            jaw_open_quat,
            jaw_open_dpos,
            has_jaw,
            lod_count: lod_count as u8,
            walk_frames: counts[0],
            run_frames: counts[1],
            _pad_lods: [0; 2],
            lods,
        });
        model_keys.push(cache_key);
        Some(midx)
    };

    // Cook all placed objects & build spatial `bsp_mask`
    let mut placements: Vec<PackPropPlacement> = Vec::with_capacity(placed.len());
    let mut machine_count = 0usize;
    let mut pickup_count = 0usize;

    let mut variant_cache: std::collections::HashMap<String, Vec<i16>> = std::collections::HashMap::new();
    let mut variant_seq: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for obj in &placed {
        if let Some(([xmin, xmax], [ymin, ymax])) = ff_slice {
            // Standalone Firefight arena: ONLY keep natural scenery inside the arena slice;
            // drop ALL campaign machines/doors, campaign weapon/equipment placements, and Bumblebee crash wreckage!
            if !matches!(obj.kind, PlacedObjectKind::Scenery) {
                continue;
            }
            if obj.pos[0] < xmin || obj.pos[0] > xmax || obj.pos[1] < ymin || obj.pos[1] > ymax {
                continue;
            }
            // Strip floating sky-level campaign objects (z > 76) and named campaign HaloScript props!
            if obj.pos[2] > 76.0 || obj.name_index >= 0 {
                continue;
            }
            let tlow = obj.tag_path.to_ascii_lowercase();
            if tlow.contains("lifeboat")
                || tlow.contains("bumblebee")
                || tlow.contains("escape")
                || tlow.contains("pelican")
                || tlow.contains("corpse")
                || tlow.contains("marine")
                || tlow.contains("crewman")
                || tlow.contains("warthog")
                || tlow.contains("c_dropship")
                || tlow.contains("banshee")
                || tlow.contains("pod")
                || tlow.contains("cinematics\\")
                || tlow.contains("door_blast")
                || tlow.contains("baton")
            {
                continue;
            }
        }
        let (kind, subtype, extra_flags) = match obj.kind {
            PlacedObjectKind::Scenery => (PROP_KIND_SCENERY, 0u8, 0u16),
            PlacedObjectKind::Machine => {
                let (st, fl) = classify_machine_path(&obj.tag_path, obj.machine_type);
                (PROP_KIND_MACHINE, st, fl)
            }
            PlacedObjectKind::Weapon => (PROP_KIND_WEAPON, classify_weapon_path(&obj.tag_path), 0u16),
            PlacedObjectKind::Equipment => (PROP_KIND_EQUIPMENT, classify_equipment_path(&obj.tag_path), 0u16),
        };
        let is_door = kind == PROP_KIND_MACHINE
            && (subtype == MACH_SUB_DOOR_AUTO || subtype == MACH_SUB_DOOR_SCRIPTED);
        let model_index = obj
            .model_path
            .as_deref()
            .and_then(|mp| {
                let mut resolved_var = obj.variant_number;
                if resolved_var <= 0 && obj.name_index >= 0 {
                    if let Some(nm) = raw_names.get(obj.name_index as usize) {
                        let nlow = nm.to_ascii_lowercase();
                        if nlow.contains("sarge") || nlow.contains("johnson") {
                            resolved_var = 100;
                        }
                    }
                }
                if resolved_var <= 0 {
                    let mlow = mp.to_ascii_lowercase();
                    let vars = variant_cache.entry(mlow.clone()).or_insert_with(|| map.model_random_variants(mp));
                    if !vars.is_empty() {
                        let seq = variant_seq.entry(mlow).or_insert(0);
                        resolved_var = vars[*seq % vars.len()];
                        *seq += 1;
                    }
                }
                cook_model(mp, resolved_var, is_door, &mut out, &mut textures, &mut tex_keys, &mut models, &mut model_keys)
            })
            .unwrap_or(u16::MAX);

        // Skip scenery objects with no renderable model and no script name
        if kind == PROP_KIND_SCENERY && model_index == u16::MAX && obj.name_index < 0 {
            continue;
        }

        // Use Bungie's exact `on_bsp_flags` when present; otherwise compute against padded BSP AABBs
        let mut bsp_mask: u16 = obj.on_bsp_flags;
        if bsp_mask == 0 {
            let pad = obj.bounding_radius.max(3.0);
            for (bi, (bmin, bmax)) in bsp_bounds.iter().enumerate() {
                // Keep unnamed Cryo/Bridge interior crates out of cutscene BSP 8 (`x10hangar`)
                if bi == 8 && obj.name_index < 0 && kind != PROP_KIND_MACHINE {
                    continue;
                }
                if obj.pos[0] >= bmin[0] - pad
                    && obj.pos[0] <= bmax[0] + pad
                    && obj.pos[1] >= bmin[1] - pad
                    && obj.pos[1] <= bmax[1] + pad
                    && obj.pos[2] >= bmin[2] - pad
                    && obj.pos[2] <= bmax[2] + pad
                {
                    bsp_mask |= 1u16 << bi;
                }
            }
        }
        if bsp_mask == 0 {
            bsp_mask = 0xFFFF;
        }

        let mut flags = extra_flags;
        if obj.netgame_period.is_some() {
            flags |= pack_format::prop_pack::PROP_FLAG_NETGAME_PERIOD;
        }
        if obj.name_index >= 0 && kind == PROP_KIND_SCENERY
            && matches!(halo_tags::gameplay::vehicle_type(map, &obj.tag_path), Some(0 | 1))
        {
            flags |= pack_format::prop_pack::PROP_FLAG_GROUND_VEHICLE;
        }
        if obj.not_placed_auto {
            flags |= PROP_FLAG_NOT_PLACED_AUTO;
        }
        if obj.is_dead_corpse {
            flags |= pack_format::prop_pack::PROP_FLAG_DEAD_CORPSE;
        }
        let rad = if model_index != u16::MAX {
            models[model_index as usize].radius.max(obj.bounding_radius)
        } else {
            obj.bounding_radius
        };

        if kind == PROP_KIND_MACHINE {
            machine_count += 1;
        } else if kind == PROP_KIND_WEAPON || kind == PROP_KIND_EQUIPMENT {
            pickup_count += 1;
        }

        placements.push(PackPropPlacement {
            kind,
            subtype,
            model_index,
            name_index: obj.name_index,
            bsp_mask,
            pos: obj.pos,
            rot: obj.rot,
            radius: rad,
            transition_ticks: obj.netgame_period.unwrap_or_else(||
                (obj.position_transition_secs.max(0.4) * 30.0).round() as u16),
            open_hold_ticks: ((obj.door_open_secs.max(1.5)) * 30.0).round() as u16,
            flags,
            power_group: obj.power_group,
            pos_group: obj.pos_group,
        });
    }

    // Cook retail scenario skybox models (`scnr.skies`, e.g. Threshold gas giant / Halo ring dome)
    let sky_paths = extract_scenario_skies(map);
    for (si, spath) in sky_paths.iter().enumerate() {
        if let Some(midx) = cook_model(spath, 0, false, &mut out, &mut textures, &mut tex_keys, &mut models, &mut model_keys) {
            placements.push(PackPropPlacement {
                kind: PROP_KIND_SKY,
                subtype: si as u8,
                model_index: midx,
                name_index: si as i16,
                bsp_mask: 0xFFFF,
                pos: [0.0; 3],
                rot: [0.0; 3],
                radius: models[midx as usize].radius,
                transition_ticks: 0,
                open_hold_ticks: 0,
                flags: 0,
                power_group: -1,
                pos_group: -1,
            });
        }
    }

    // Ensure dynamic pickup / enemy-drop 3P models are cooked & indexed!
    let drop_paths: [&str; 9] = [
        "weapons\\assault rifle\\assault rifle",
        "weapons\\pistol\\pistol",
        "weapons\\plasma rifle\\plasma rifle",
        "weapons\\plasma pistol\\plasma pistol",
        "powerups\\healthpack\\healthpack",
        "powerups\\over shield\\over shield",
        "weapons\\frag grenade\\frag grenade",
        "powerups\\assault rifle ammo\\assault rifle ammo",
        "powerups\\pistol ammo\\pistol ammo",
    ];
    let mut pickup_model_idx = [u16::MAX; 9];
    for (di, dp) in drop_paths.iter().enumerate() {
        let midx = cook_model(dp, 0, false, &mut out, &mut textures, &mut tex_keys, &mut models, &mut model_keys)
            .or_else(|| {
                if di == 4 {
                    cook_model("powerups\\health pack\\healthpack", 0, false, &mut out, &mut textures, &mut tex_keys, &mut models, &mut model_keys)
                } else {
                    None
                }
            });
        if let Some(midx) = midx {
            pickup_model_idx[di] = midx;
        }
    }
    // For standalone Firefight arenas, also pre-cook Sniper Rifle, Shotgun, Shotgun Ammo, Rocket Launcher & Health Pack
    // 3P models so holdout weapon racks render cleanly!
    if ff_slice.is_some() {
        for &(path, kind, subtype) in &[
            ("weapons\\sniper rifle\\sniper rifle", PROP_KIND_WEAPON, WEAP_SUB_SNIPER),
            ("weapons\\shotgun\\shotgun", PROP_KIND_WEAPON, WEAP_SUB_SHOTGUN),
            ("weapons\\rocket launcher\\rocket launcher", PROP_KIND_WEAPON, WEAP_SUB_ROCKET),
            ("powerups\\shotgun ammo\\shotgun ammo", PROP_KIND_EQUIPMENT, EQIP_SUB_SHOTGUN_AMMO),
        ] {
            if let Some(midx) = cook_model(path, 0, false, &mut out, &mut textures, &mut tex_keys, &mut models, &mut model_keys) {
                placements.push(PackPropPlacement {
                    kind,
                    subtype,
                    model_index: midx,
                    name_index: -1,
                    bsp_mask: 0,
                    pos: [0.0; 3],
                    rot: [0.0; 3],
                    radius: models[midx as usize].radius,
                    transition_ticks: 0,
                    open_hold_ticks: 0,
                    flags: PROP_FLAG_NOT_PLACED_AUTO,
                    power_group: -1,
                    pos_group: -1,
                });
            }
        }
        if pickup_model_idx[4] != u16::MAX {
            placements.push(PackPropPlacement {
                kind: PROP_KIND_EQUIPMENT,
                subtype: EQIP_SUB_HEALTH_PACK,
                model_index: pickup_model_idx[4],
                name_index: -1,
                bsp_mask: 0,
                pos: [0.0; 3],
                rot: [0.0; 3],
                radius: models[pickup_model_idx[4] as usize].radius,
                transition_ticks: 0,
                open_hold_ticks: 0,
                flags: PROP_FLAG_NOT_PLACED_AUTO,
                power_group: -1,
                pos_group: -1,
            });
        }
    }
    // Always cook 3P Needler model on maps that contain `weapons\needler\needler` so Needler Grunts/Elites
    // visibly hold and drop the real Covenant Needler even if no map pickup was initially placed!
    let has_needler_pl = placements
        .iter()
        .any(|pl| pl.kind == PROP_KIND_WEAPON && pl.subtype == WEAP_SUB_NEEDLER && pl.model_index != u16::MAX);
    if !has_needler_pl {
        if let Some(midx) = cook_model("weapons\\needler\\needler", 0, false, &mut out, &mut textures, &mut tex_keys, &mut models, &mut model_keys) {
            placements.push(PackPropPlacement {
                kind: PROP_KIND_WEAPON,
                subtype: WEAP_SUB_NEEDLER,
                model_index: midx,
                name_index: -1,
                bsp_mask: 0,
                pos: [0.0; 3],
                rot: [0.0; 3],
                radius: models[midx as usize].radius,
                transition_ticks: 0,
                open_hold_ticks: 0,
                flags: PROP_FLAG_NOT_PLACED_AUTO,
                power_group: -1,
                pos_group: -1,
            });
        }
    }

    // Serialize object_names, textures, models, placements
    let mut pack_names: Vec<PackObjectName> = Vec::with_capacity(raw_names.len());
    for nm in &raw_names {
        let mut buf = [0u8; 32];
        let b = nm.as_bytes();
        let n = b.len().min(31);
        buf[..n].copy_from_slice(&b[..n]);
        pack_names.push(PackObjectName { hash: fnv1a_lower(&buf), name: buf });
    }

    align16(&mut out);
    let tex_off = out.len() as u32;
    for td in &textures {
        write_raw(&mut out, td);
    }
    align16(&mut out);
    let models_off = out.len() as u32;
    for m in &models {
        write_raw(&mut out, m);
    }
    align16(&mut out);
    let placements_off = out.len() as u32;
    for pl in &placements {
        write_raw(&mut out, pl);
    }
    align16(&mut out);
    let names_off = out.len() as u32;
    for pn in &pack_names {
        write_raw(&mut out, pn);
    }

    let hdr = PropPackHeader {
        magic: PROP_PACK_MAGIC,
        version: PROP_PACK_VERSION,
        model_count: models.len() as u32,
        models_off,
        tex_count: textures.len() as u32,
        tex_off,
        placement_count: placements.len() as u32,
        placements_off,
        name_count: pack_names.len() as u32,
        names_off,
        pickup_model_idx,
        _pad_u16: 0,
        gameplay,
        starting_profile,
    };
    let hdr_bytes = unsafe {
        core::slice::from_raw_parts(
            (&hdr as *const PropPackHeader) as *const u8,
            core::mem::size_of::<PropPackHeader>(),
        )
    };
    out[..hdr_bytes.len()].copy_from_slice(hdr_bytes);

    let stats = CookedPropStats {
        pack_bytes: out.len(),
        model_count: models.len(),
        tex_count: textures.len(),
        placement_count: placements.len(),
        machine_count,
        pickup_count,
        name_count: pack_names.len(),
    };
    Ok((out, stats))
}
