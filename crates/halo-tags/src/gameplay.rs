//! Data-driven extraction of retail Xbox Halo CE gameplay constants (`matg`, `bipd`, `coll`,
//! `weap`, `jpt!`), `scnr.player_starting_profiles`, `scnr.object_names`, and placed map objects
//! (`scenery`, `machines`, `weapons`, `equipment`) for Phase 10D.

use crate::HaloMap;

#[inline]
fn r_u16(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
#[inline]
fn r_i16(b: &[u8], o: usize) -> Option<i16> {
    Some(i16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
#[inline]
fn r_u32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
#[inline]
fn r_f32(b: &[u8], o: usize) -> Option<f32> {
    Some(f32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

fn read_cstr(data: &[u8], off: usize, max_len: usize) -> String {
    if off >= data.len() {
        return String::new();
    }
    let slice = &data[off..(off + max_len).min(data.len())];
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

fn read_tag_ref_path(map: &HaloMap, off: usize) -> Option<String> {
    let pva = r_u32(&map.data, off + 4)?;
    if pva < map.magic_delta {
        return None;
    }
    let noff = (pva - map.magic_delta) as usize;
    let s = read_cstr(&map.data, noff, 256);
    if s.is_empty() { None } else { Some(s) }
}

fn read_tag_ref_id(map: &HaloMap, off: usize) -> Option<u32> {
    let tid = r_u32(&map.data, off + 12)?;
    if tid == 0xFFFF_FFFF || tid == 0 { None } else { Some(tid) }
}

#[derive(Clone, Debug)]
pub struct ExtractedWeaponGlobals {
    pub name: String,
    pub damage: f32,
    pub rps: f32,
    pub mag_max: u16,
    pub reserve_max: u16,
    pub reload_ticks: u16,
}

#[derive(Clone, Debug)]
pub struct ExtractedGameplayGlobals {
    pub run_forward: f32,
    pub run_backward: f32,
    pub run_sideways: f32,
    pub crouch_speed: f32,
    pub max_health: f32,
    pub max_shield: f32,
    pub shield_stun_secs: f32,
    pub shield_recharge_secs: f32,
    pub standing_eye_h: f32,
    pub crouch_eye_h: f32,
    pub collision_radius: f32,
    pub melee_damage: f32,
    pub frag_damage: f32,
    pub frag_radius: f32,
    pub diff_enemy_damage: [f32; 4],
    pub diff_enemy_vitality: [f32; 4],
    pub diff_enemy_shield: [f32; 4],
    pub weapons: [ExtractedWeaponGlobals; 4],
}

#[derive(Clone, Debug)]
pub struct ExtractedStartingProfile {
    pub name: String,
    pub primary_weapon: Option<String>,
    pub primary_loaded: i16,
    pub primary_total: i16,
    pub secondary_weapon: Option<String>,
    pub secondary_loaded: i16,
    pub secondary_total: i16,
    pub frag_grenades: u8,
    pub plasma_grenades: u8,
    pub health_mod: f32,
    pub shield_mod: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlacedObjectKind {
    Scenery,
    Machine,
    Weapon,
    Equipment,
}

#[derive(Clone, Debug)]
pub struct ExtractedPlacedObject {
    /// Scenario netgame equipment only. Prefer the placement's override to
    /// the item collection's period, with the engine's 30-second default.
    pub netgame_period: Option<u16>,
    pub kind: PlacedObjectKind,
    pub tag_path: String,
    pub model_path: Option<String>,
    pub antr_path: Option<String>,
    pub name_index: i16,
    pub variant_number: i16,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub bounding_radius: f32,
    pub not_placed_auto: bool,
    pub on_bsp_flags: u16,
    pub position_transition_secs: f32,
    pub door_open_secs: f32,
    pub machine_type: u16,
    pub device_flags: u32,
    pub machine_flags: u32,
    pub power_group: i8,
    pub pos_group: i8,
    /// True for `scnr.bipeds` entries flagged dead (`flags & 1 != 0`, e.g. a30 crashsite Marines).
    pub is_dead_corpse: bool,
}

/// Extract exact rev2 gameplay constants from `globals\globals`, `cyborg.bipd`/`.coll`,
/// `weap`, and `jpt!` tags.
pub fn extract_gameplay_globals(map: &HaloMap) -> ExtractedGameplayGlobals {
    let mut g = ExtractedGameplayGlobals {
        run_forward: 2.25,
        run_backward: 2.0,
        run_sideways: 2.0,
        crouch_speed: 0.9,
        max_health: 75.0,
        max_shield: 75.0,
        shield_stun_secs: 6.0,
        shield_recharge_secs: 4.0,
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
            ExtractedWeaponGlobals { name: "Assault Rifle".into(), damage: 10.0, rps: 15.0, mag_max: 60, reserve_max: 600, reload_ticks: 87 },
            ExtractedWeaponGlobals { name: "Pistol".into(), damage: 25.0, rps: 3.5, mag_max: 12, reserve_max: 120, reload_ticks: 65 },
            ExtractedWeaponGlobals { name: "Plasma Rifle".into(), damage: 11.0, rps: 8.5, mag_max: 100, reserve_max: 0, reload_ticks: 58 },
            ExtractedWeaponGlobals { name: "Plasma Pistol".into(), damage: 13.0, rps: 5.0, mag_max: 100, reserve_max: 0, reload_ticks: 34 },
        ],
    };

    // 1. globals\globals (`matg`)
    if let Some(matg) = map.tags.iter().find(|t| t.class == *b"gtam") {
        if matg.data_va >= map.magic_delta {
            let mo = (matg.data_va - map.magic_delta) as usize;
            if let (Some(cnt), Some(va)) = (r_u32(&map.data, mo + 0x11C), r_u32(&map.data, mo + 0x120)) {
                if cnt > 0 && va >= map.magic_delta {
                    let bo = (va - map.magic_delta) as usize;
                    for i in 0..4 {
                        if let Some(v) = r_f32(&map.data, bo + i * 4) {
                            if v > 0.1 && v < 10.0 { g.diff_enemy_damage[i] = v; }
                        }
                        if let Some(v) = r_f32(&map.data, bo + 16 + i * 4) {
                            if v > 0.1 && v < 10.0 { g.diff_enemy_vitality[i] = v; }
                        }
                        if let Some(v) = r_f32(&map.data, bo + 32 + i * 4) {
                            if v > 0.1 && v < 10.0 { g.diff_enemy_shield[i] = v; }
                        }
                    }
                }
            }
            if let (Some(cnt), Some(va)) = (r_u32(&map.data, mo + 0x170), r_u32(&map.data, mo + 0x174)) {
                if cnt > 0 && va >= map.magic_delta {
                    let bo = (va - map.magic_delta) as usize;
                    if let Some(v) = r_f32(&map.data, bo + 52) { if v > 0.5 && v < 10.0 { g.run_forward = v; } }
                    if let Some(v) = r_f32(&map.data, bo + 56) { if v > 0.5 && v < 10.0 { g.run_backward = v; } }
                    if let Some(v) = r_f32(&map.data, bo + 60) { if v > 0.5 && v < 10.0 { g.run_sideways = v; } }
                    if let Some(v) = r_f32(&map.data, bo + 68) { if v > 0.2 && v < 5.0 { g.crouch_speed = v; } }
                }
            }
        }
    }

    // 2. characters\cyborg\cyborg (`bipd` + `coll`)
    if let Some(cyb) = map.tags.iter().find(|t| t.class == *b"dpib" && t.path.eq_ignore_ascii_case("characters\\cyborg\\cyborg")) {
        if cyb.data_va >= map.magic_delta {
            let co = (cyb.data_va - map.magic_delta) as usize;
            if let Some(v) = r_f32(&map.data, co + 0x400) { if v > 0.2 && v < 2.0 { g.standing_eye_h = v; } }
            if let Some(v) = r_f32(&map.data, co + 0x404) { if v > 0.1 && v < 2.0 { g.crouch_eye_h = v; } }
            if let Some(v) = r_f32(&map.data, co + 0x42C) { if v > 0.05 && v < 1.0 { g.collision_radius = v; } }
            if let Some(col_tid) = read_tag_ref_id(map, co + 0x70) {
                if let Some(coll) = map.tags.iter().find(|t| t.id == col_tid) {
                    if coll.data_va >= map.magic_delta {
                        let clo = (coll.data_va - map.magic_delta) as usize;
                        if let Some(v) = r_f32(&map.data, clo + 0xCC) { if v >= 10.0 && v <= 500.0 { g.max_health = v; g.max_shield = v; } }
                        if let Some(v) = r_f32(&map.data, clo + 0x10C) { if v >= 1.0 && v <= 20.0 { g.shield_stun_secs = v; } }
                        if let Some(v) = r_f32(&map.data, clo + 0x110) { if v >= 0.5 && v <= 20.0 { g.shield_recharge_secs = v; } }
                    }
                }
            }
        }
    }

    // 3. Weapon tags (`weap`) + damage effects (`jpt!`)
    let wpaths: [(usize, &str, &str); 4] = [
        (0, "weapons\\assault rifle\\assault rifle", "weapons\\assault rifle\\bullet"),
        (1, "weapons\\pistol\\pistol", "weapons\\pistol\\bullet"),
        (2, "weapons\\plasma rifle\\plasma rifle", "weapons\\plasma rifle\\bolt"),
        (3, "weapons\\plasma pistol\\plasma pistol", "weapons\\plasma pistol\\bolt"),
    ];
    for (wi, wpath, jpath) in wpaths {
        if let Some(wt) = map.tags.iter().find(|t| t.class == *b"paew" && t.path.eq_ignore_ascii_case(wpath)) {
            if wt.data_va >= map.magic_delta {
                let wo = (wt.data_va - map.magic_delta) as usize;
                if let (Some(mc), Some(mva)) = (r_u32(&map.data, wo + 0x4F0), r_u32(&map.data, wo + 0x4F4)) {
                    if mc > 0 && mva >= map.magic_delta {
                        let mgo = (mva - map.magic_delta) as usize;
                        let rtm = r_i16(&map.data, mgo + 8).unwrap_or(0);
                        let rlm = r_i16(&map.data, mgo + 10).unwrap_or(0);
                        if rlm > 0 { g.weapons[wi].mag_max = rlm as u16; }
                        if rtm > 0 { g.weapons[wi].reserve_max = rtm as u16; }
                    }
                }
                if let (Some(tc), Some(tva)) = (r_u32(&map.data, wo + 0x4FC), r_u32(&map.data, wo + 0x500)) {
                    if tc > 0 && tva >= map.magic_delta {
                        let tgo = (tva - map.magic_delta) as usize;
                        let rps0 = r_f32(&map.data, tgo + 4).unwrap_or(0.0);
                        let rps1 = r_f32(&map.data, tgo + 8).unwrap_or(rps0);
                        let rps = 0.5 * (rps0 + rps1);
                        if rps > 0.5 && rps <= 60.0 {
                            g.weapons[wi].rps = rps;
                        }
                    }
                }
            }
        }
        if let Some(jt) = map.tags.iter().find(|t| t.class == *b"!tpj" && t.path.eq_ignore_ascii_case(jpath)) {
            if jt.data_va >= map.magic_delta {
                let jo = (jt.data_va - map.magic_delta) as usize;
                let du0 = r_f32(&map.data, jo + 0x1D0).unwrap_or(0.0);
                let du1 = r_f32(&map.data, jo + 0x1D4).unwrap_or(du0);
                let dmg = 0.5 * (du0 + du1);
                if dmg > 1.0 && dmg < 1000.0 {
                    g.weapons[wi].damage = dmg;
                }
            }
        }
    }

    if let Some(jt) = map.tags.iter().find(|t| t.class == *b"!tpj" && t.path.eq_ignore_ascii_case("weapons\\frag grenade\\explosion")) {
        if jt.data_va >= map.magic_delta {
            let jo = (jt.data_va - map.magic_delta) as usize;
            let r1 = r_f32(&map.data, jo + 4).unwrap_or(2.5);
            let du0 = r_f32(&map.data, jo + 0x1D0).unwrap_or(80.0);
            let du1 = r_f32(&map.data, jo + 0x1D4).unwrap_or(120.0);
            if r1 > 0.5 && r1 < 15.0 { g.frag_radius = r1; }
            if du1 > 10.0 { g.frag_damage = 0.5 * (du0 + du1); }
        }
    }
    if let Some(jt) = map.tags.iter().find(|t| t.class == *b"!tpj" && t.path.eq_ignore_ascii_case("weapons\\assault rifle\\melee")) {
        if jt.data_va >= map.magic_delta {
            let jo = (jt.data_va - map.magic_delta) as usize;
            let du0 = r_f32(&map.data, jo + 0x1D0).unwrap_or(40.0);
            let du1 = r_f32(&map.data, jo + 0x1D4).unwrap_or(50.0);
            if du1 > 5.0 { g.melee_damage = 0.5 * (du0 + du1); }
        }
    }

    g
}

/// Extract `scnr.player_starting_profiles` (`+0x348`, 104 B/entry).
pub fn extract_starting_profiles(map: &HaloMap) -> Vec<ExtractedStartingProfile> {
    let Some(scnr) = map.tags.iter().find(|t| t.class == *b"rncs") else {
        return Vec::new();
    };
    if scnr.data_va < map.magic_delta {
        return Vec::new();
    }
    let so = (scnr.data_va - map.magic_delta) as usize;
    let Some(cnt) = r_u32(&map.data, so + 0x348) else { return Vec::new() };
    let Some(va) = r_u32(&map.data, so + 0x34C) else { return Vec::new() };
    if cnt == 0 || va < map.magic_delta {
        return Vec::new();
    }
    let base = (va - map.magic_delta) as usize;
    let mut out = Vec::with_capacity(cnt as usize);
    for i in 0..(cnt as usize) {
        let eo = base + i * 104;
        if eo + 104 > map.data.len() {
            break;
        }
        let name = read_cstr(&map.data, eo, 32);
        let health_mod = r_f32(&map.data, eo + 32).unwrap_or(1.0);
        let shield_mod = r_f32(&map.data, eo + 36).unwrap_or(1.0);
        let primary_weapon = read_tag_ref_path(map, eo + 40);
        let primary_loaded = r_i16(&map.data, eo + 56).unwrap_or(0);
        let primary_total = r_i16(&map.data, eo + 58).unwrap_or(0);
        let secondary_weapon = read_tag_ref_path(map, eo + 60);
        let secondary_loaded = r_i16(&map.data, eo + 76).unwrap_or(0);
        let secondary_total = r_i16(&map.data, eo + 78).unwrap_or(0);
        let frag_grenades = *map.data.get(eo + 80).unwrap_or(&0);
        let plasma_grenades = *map.data.get(eo + 81).unwrap_or(&0);
        out.push(ExtractedStartingProfile {
            name,
            primary_weapon,
            primary_loaded,
            primary_total,
            secondary_weapon,
            secondary_loaded,
            secondary_total,
            frag_grenades,
            plasma_grenades,
            health_mod,
            shield_mod,
        });
    }
    out
}

/// Extract `scnr.object_names` (`+0x204`, 36 B/entry).
pub fn extract_object_names(map: &HaloMap) -> Vec<String> {
    let Some(scnr) = map.tags.iter().find(|t| t.class == *b"rncs") else {
        return Vec::new();
    };
    if scnr.data_va < map.magic_delta {
        return Vec::new();
    }
    let so = (scnr.data_va - map.magic_delta) as usize;
    let Some(cnt) = r_u32(&map.data, so + 0x204) else { return Vec::new() };
    let Some(va) = r_u32(&map.data, so + 0x208) else { return Vec::new() };
    if cnt == 0 || va < map.magic_delta {
        return Vec::new();
    }
    let base = (va - map.magic_delta) as usize;
    let mut out = Vec::with_capacity(cnt as usize);
    for i in 0..(cnt as usize) {
        let eo = base + i * 36;
        if eo + 36 > map.data.len() {
            break;
        }
        out.push(read_cstr(&map.data, eo, 32));
    }
    out
}

/// Extract all placed `scenery`, `machines`, `weapons`, and `equipment` from `scnr`.
pub fn extract_placed_objects(map: &HaloMap) -> Vec<ExtractedPlacedObject> {
    let Some(scnr) = map.tags.iter().find(|t| t.class == *b"rncs") else {
        return Vec::new();
    };
    if scnr.data_va < map.magic_delta {
        return Vec::new();
    }
    let so = (scnr.data_va - map.magic_delta) as usize;

    struct PaletteInfo {
        tag_path: String,
        model_path: Option<String>,
        antr_path: Option<String>,
        bounding_radius: f32,
        position_transition_secs: f32,
        door_open_secs: f32,
        machine_type: u16,
    }

    let read_palette = |pal_off: usize, is_machine: bool| -> Vec<PaletteInfo> {
        let Some(cnt) = r_u32(&map.data, so + pal_off) else { return Vec::new() };
        let Some(va) = r_u32(&map.data, so + pal_off + 4) else { return Vec::new() };
        if cnt == 0 || va < map.magic_delta {
            return Vec::new();
        }
        let base = (va - map.magic_delta) as usize;
        let mut out = Vec::with_capacity(cnt as usize);
        for i in 0..(cnt as usize) {
            let eo = base + i * 48;
            let tag_path = read_tag_ref_path(map, eo).unwrap_or_default();
            let tid = read_tag_ref_id(map, eo);
            let mut model_path = None;
            let mut antr_path = None;
            let mut bounding_radius = 0.6f32;
            let mut position_transition_secs = 1.5f32;
            let mut door_open_secs = 2.0f32;
            let mut machine_type = 0u16;
            if let Some(tid) = tid {
                if let Some(tag) = map.tags.iter().find(|t| t.id == tid) {
                    if tag.data_va >= map.magic_delta {
                        let to = (tag.data_va - map.magic_delta) as usize;
                        if let Some(r) = r_f32(&map.data, to + 0x04) {
                            if r > 0.05 && r < 2000.0 {
                                bounding_radius = r;
                            }
                        }
                        model_path = read_tag_ref_path(map, to + 0x28);
                        antr_path = read_tag_ref_path(map, to + 0x38);
                        if is_machine {
                            if let Some(pt) = r_f32(&map.data, to + 0x180) {
                                if pt > 0.0 && pt < 30.0 {
                                    position_transition_secs = pt;
                                }
                            }
                            machine_type = r_u16(&map.data, to + 0x290).unwrap_or(0);
                            if let Some(dt) = r_f32(&map.data, to + 0x294) {
                                if dt >= 0.0 && dt < 30.0 {
                                    door_open_secs = dt;
                                }
                            }
                        }
                    }
                }
            }
            out.push(PaletteInfo {
                tag_path,
                model_path,
                antr_path,
                bounding_radius,
                position_transition_secs,
                door_open_secs,
                machine_type,
            });
        }
        out
    };

    let mut out = Vec::new();
    let specs: [(PlacedObjectKind, usize, usize, usize); 4] = [
        (PlacedObjectKind::Scenery,   0x210, 0x21C, 72),
        (PlacedObjectKind::Machine,   0x294, 0x2A0, 64),
        (PlacedObjectKind::Weapon,    0x270, 0x27C, 92),
        (PlacedObjectKind::Equipment, 0x258, 0x264, 40),
    ];

    for (kind, place_off, pal_off, stride) in specs {
        let is_mach = kind == PlacedObjectKind::Machine;
        let pal = read_palette(pal_off, is_mach);
        let Some(cnt) = r_u32(&map.data, so + place_off) else { continue };
        let Some(va) = r_u32(&map.data, so + place_off + 4) else { continue };
        if cnt == 0 || va < map.magic_delta {
            continue;
        }
        let base = (va - map.magic_delta) as usize;
        for i in 0..(cnt as usize) {
            let po = base + i * stride;
            if po + 32 > map.data.len() {
                break;
            }
            let type_idx = r_i16(&map.data, po).unwrap_or(-1);
            let name_idx = r_i16(&map.data, po + 2).unwrap_or(-1);
            let not_placed_flags = r_u16(&map.data, po + 4).unwrap_or(0);
            let variant_number = r_i16(&map.data, po + 6).unwrap_or(0);
            if type_idx < 0 || (type_idx as usize) >= pal.len() {
                continue;
            }
            let pi = &pal[type_idx as usize];
            let pos = [
                r_f32(&map.data, po + 8).unwrap_or(0.0),
                r_f32(&map.data, po + 12).unwrap_or(0.0),
                r_f32(&map.data, po + 16).unwrap_or(0.0),
            ];
            let rot = [
                r_f32(&map.data, po + 20).unwrap_or(0.0),
                r_f32(&map.data, po + 24).unwrap_or(0.0),
                r_f32(&map.data, po + 28).unwrap_or(0.0),
            ];
            let (device_flags, machine_flags, power_group, pos_group) = if is_mach && po + 48 <= map.data.len() {
                (
                    r_u32(&map.data, po + 36).unwrap_or(0),
                    r_u32(&map.data, po + 40).unwrap_or(0),
                    r_i16(&map.data, po + 44).unwrap_or(-1).clamp(-1, 127) as i8,
                    r_i16(&map.data, po + 46).unwrap_or(-1).clamp(-1, 127) as i8,
                )
            } else {
                (0, 0, -1, -1)
            };
            out.push(ExtractedPlacedObject {
                netgame_period: None,
                kind,
                tag_path: pi.tag_path.clone(),
                model_path: pi.model_path.clone(),
                antr_path: pi.antr_path.clone(),
                name_index: name_idx,
                variant_number,
                pos,
                rot,
                bounding_radius: pi.bounding_radius,
                not_placed_auto: (not_placed_flags & 1) != 0,
                on_bsp_flags: if kind == PlacedObjectKind::Scenery && po + 34 <= map.data.len() { r_u16(&map.data, po + 32).unwrap_or(0) } else { 0 },
                position_transition_secs: pi.position_transition_secs,
                door_open_secs: pi.door_open_secs,
                machine_type: pi.machine_type,
                device_flags,
                machine_flags,
                power_group,
                pos_group,
                is_dead_corpse: false,
            });
        }
    }

    // Also extract script-spawned cinematic centerpiece vehicles (e.g. `glory_halo`, `x20_halo`,
    // `scenery_bomber`, `x10_pelican_1/2`) from `scnr.vehicles` (`0x240`, palette `0x24C`, stride `120`)
    // as `not_placed_auto` Scenery so retail HaloScript `(object_create_anew ...)` spawns them!
    // Never bake static vehicle props in Multiplayer maps (`map_type == 1`), where `world.vehicles`
    // owns all drivable MP vehicles (`Warthog`, `Ghost`, `Scorpion`, `Banshee`).
    if map.header.map_type != 1 {
        let vpal = read_palette(0x24C, false);
        if let (Some(vcnt), Some(vva)) = (r_u32(&map.data, so + 0x240), r_u32(&map.data, so + 0x244)) {
            if vcnt > 0 && vva >= map.magic_delta {
                let vbase = (vva - map.magic_delta) as usize;
                for i in 0..(vcnt as usize) {
                    let po = vbase + i * 120;
                    if po + 32 > map.data.len() {
                        break;
                    }
                    let type_idx = r_i16(&map.data, po).unwrap_or(-1);
                    let name_idx = r_i16(&map.data, po + 2).unwrap_or(-1);
                    let not_placed_flags = r_u16(&map.data, po + 4).unwrap_or(0);
                    let variant_number = r_i16(&map.data, po + 6).unwrap_or(0);
                    if type_idx < 0 || (type_idx as usize) >= vpal.len() {
                        continue;
                    }
                    let pi = &vpal[type_idx as usize];
                    if pi.model_path.is_none() {
                        continue;
                    }
                    let pos = [
                        r_f32(&map.data, po + 8).unwrap_or(0.0),
                        r_f32(&map.data, po + 12).unwrap_or(0.0),
                        r_f32(&map.data, po + 16).unwrap_or(0.0),
                    ];
                    let rot = [
                        r_f32(&map.data, po + 20).unwrap_or(0.0),
                        r_f32(&map.data, po + 24).unwrap_or(0.0),
                        r_f32(&map.data, po + 28).unwrap_or(0.0),
                    ];
                    out.push(ExtractedPlacedObject {
                        netgame_period: None,
                        kind: PlacedObjectKind::Scenery,
                        tag_path: pi.tag_path.clone(),
                        model_path: pi.model_path.clone(),
                        antr_path: pi.antr_path.clone(),
                        name_index: name_idx,
                        variant_number,
                        pos,
                        rot,
                        bounding_radius: pi.bounding_radius.max(4.0),
                        not_placed_auto: (not_placed_flags & 1) != 0,
                        on_bsp_flags: 0,
                        position_transition_secs: 1.5,
                        door_open_secs: 2.0,
                        machine_type: 0,
                        device_flags: 0,
                        machine_flags: 0,
                        power_group: -1,
                        pos_group: -1,
                        is_dead_corpse: false,
                    });
                }
            }
        }
    }

    // Also extract script-named cutscene character models AND placed dead corpses from `scnr.bipeds`
    // (`0x228`, palette `0x234`, stride `120`):
    // - Script-named characters (Captain Keyes, Cortana, Bridge Crew, Sgt. Johnson, Chief, Echo 419 Pilot)
    // - Auto-placed dead corpses (`flags bit 0 = dead`, `not_placed_auto == false`, e.g. a30 Bumblebee crashsite Marines!)
    {
        let bpal = read_palette(0x234, false);
        if let (Some(bcnt), Some(bva)) = (r_u32(&map.data, so + 0x228), r_u32(&map.data, so + 0x22C)) {
            if bcnt > 0 && bva >= map.magic_delta {
                let bbase = (bva - map.magic_delta) as usize;
                for i in 0..(bcnt as usize) {
                    let po = bbase + i * 120;
                    if po + 0x50 > map.data.len() {
                        break;
                    }
                    let type_idx = r_i16(&map.data, po).unwrap_or(-1);
                    let name_idx = r_i16(&map.data, po + 2).unwrap_or(-1);
                    let not_placed_flags = r_u16(&map.data, po + 4).unwrap_or(0);
                    let variant_number = r_i16(&map.data, po + 6).unwrap_or(0);
                    let biped_flags = r_u32(&map.data, po + 0x4C).unwrap_or(0);
                    let is_dead = (biped_flags & 1) != 0;
                    let not_auto = (not_placed_flags & 1) != 0;
                    if type_idx < 0 || (type_idx as usize) >= bpal.len() {
                        continue;
                    }
                    if name_idx < 0 && !(is_dead && !not_auto) {
                        continue;
                    }
                    let pi = &bpal[type_idx as usize];
                    if pi.model_path.is_none() {
                        continue;
                    }
                    let pos = [
                        r_f32(&map.data, po + 8).unwrap_or(0.0),
                        r_f32(&map.data, po + 12).unwrap_or(0.0),
                        r_f32(&map.data, po + 16).unwrap_or(0.0),
                    ];
                    let rot = [
                        r_f32(&map.data, po + 20).unwrap_or(0.0),
                        r_f32(&map.data, po + 24).unwrap_or(0.0),
                        r_f32(&map.data, po + 28).unwrap_or(0.0),
                    ];
                    out.push(ExtractedPlacedObject {
                        netgame_period: None,
                        kind: PlacedObjectKind::Scenery,
                        tag_path: pi.tag_path.clone(),
                        model_path: pi.model_path.clone(),
                        antr_path: pi.antr_path.clone(),
                        name_index: name_idx,
                        variant_number,
                        pos,
                        rot,
                        bounding_radius: pi.bounding_radius.max(0.8),
                        not_placed_auto: not_auto,
                        on_bsp_flags: 0,
                        position_transition_secs: 1.5,
                        door_open_secs: 2.0,
                        machine_type: 0,
                        device_flags: 0,
                        machine_flags: 0,
                        power_group: -1,
                        pos_group: -1,
                        is_dead_corpse: is_dead,
                    });
                }
            }
        }
    }

    // Extract multiplayer weapon & powerup spawns from `scnr.netgame_equipment` (`0x384`, stride `0x90` = 144 B):
    // Blood Gulch & Battle Creek place Sniper Rifles, Plasma Rifles, Pistols, Overshields, Health Packs & Ammo here!
    if let (Some(ncnt), Some(nva)) = (r_u32(&map.data, so + 0x384), r_u32(&map.data, so + 0x388)) {
        if ncnt > 0 && nva >= map.magic_delta {
            let nbase = (nva - map.magic_delta) as usize;
            let mut seen_ng: Vec<(String, i32, i32, i32)> = Vec::new();
            for i in 0..(ncnt as usize) {
                let eo = nbase + i * 0x90;
                if eo + 0x60 > map.data.len() {
                    break;
                }
                // Check game_type[0..4] (+0x04..+0x0C): include Slayer(2), All(7), AllExceptCtf(8), AllExceptRaceCtf(9), or None(all 0)
                let mut gt_ok = false;
                let mut any_gt = false;
                for g in 0..4 {
                    let gv = r_i16(&map.data, eo + 4 + g * 2).unwrap_or(0);
                    if gv != 0 { any_gt = true; }
                    if matches!(gv, 2 | 7 | 8 | 9 | 12 | 13 | 14) { gt_ok = true; }
                }
                if any_gt && !gt_ok {
                    continue;
                }
                let pos = [
                    r_f32(&map.data, eo + 0x40).unwrap_or(0.0),
                    r_f32(&map.data, eo + 0x44).unwrap_or(0.0),
                    r_f32(&map.data, eo + 0x48).unwrap_or(0.0),
                ];
                let facing = r_f32(&map.data, eo + 0x4C).unwrap_or(0.0);
                // item_collection tag_reference at +0x50 (tag_id at +0x5C)
                let Some(itmc_tid) = r_u32(&map.data, eo + 0x5C) else { continue };
                let Some(itmc_tag) = map.tags.iter().find(|t| t.id == itmc_tid) else { continue };
                if itmc_tag.data_va < map.magic_delta { continue; }
                let io = (itmc_tag.data_va - map.magic_delta) as usize;
                // itmc.permutations tag_block at +0x00 (count @ +0, va @ +4), stride 84 (0x54), item tag_ref @ +0x24
                let pcnt = r_u32(&map.data, io).unwrap_or(0);
                let pva = r_u32(&map.data, io + 4).unwrap_or(0);
                if pcnt == 0 || pva < map.magic_delta { continue; }
                let pbase = (pva - map.magic_delta) as usize;
                if pbase + 0x34 > map.data.len() { continue; }
                let Some(item_tid) = r_u32(&map.data, pbase + 0x30) else { continue };
                let Some(item_tag) = map.tags.iter().find(|t| t.id == item_tid) else { continue };
                let kind = if item_tag.class == *b"paew" {
                    PlacedObjectKind::Weapon
                } else if item_tag.class == *b"piqe" {
                    PlacedObjectKind::Equipment
                } else {
                    continue;
                };
                // Deduplicate overlapping identical netgame spawns (within 0.5 wu)
                let dkey = (
                    item_tag.path.to_ascii_lowercase(),
                    (pos[0] * 2.0).round() as i32,
                    (pos[1] * 2.0).round() as i32,
                    (pos[2] * 2.0).round() as i32,
                );
                if seen_ng.contains(&dkey) {
                    continue;
                }
                seen_ng.push(dkey);
                if item_tag.data_va < map.magic_delta { continue; }
                let ito = (item_tag.data_va - map.magic_delta) as usize;
                // obje.bounding_radius @ +0x04, obje.model tag_ref @ +0x28 (tag_id @ +0x34)
                let brad = r_f32(&map.data, ito + 0x04).unwrap_or(0.5).clamp(0.25, 2.0);
                let mpath = read_tag_ref_path(map, ito + 0x28);
                if mpath.is_none() {
                    continue;
                }
                // game_engine_update_item_spawn uses the round clock, independent
                // of when a player actually collected the previous instance.
                let seconds = [eo + 0x0e, io + 0x0c].into_iter()
                    .filter_map(|offset| r_i16(&map.data, offset))
                    .find(|&value| value > 0).unwrap_or(30) as u16;
                out.push(ExtractedPlacedObject {
                    netgame_period: Some(seconds.saturating_mul(30)),
                    kind,
                    tag_path: item_tag.path.clone(),
                    model_path: mpath,
                    antr_path: None,
                    name_index: -1,
                    variant_number: 0,
                    pos,
                    rot: [facing, 0.0, 0.0],
                    bounding_radius: brad,
                    not_placed_auto: false,
                    on_bsp_flags: 0,
                    position_transition_secs: 0.0,
                    door_open_secs: 0.0,
                    machine_type: 0,
                    device_flags: 0,
                    machine_flags: 0,
                    power_group: -1,
                    pos_group: -1,
                    is_dead_corpse: false,
                });
            }
        }
    }

    out
}

/// Extract sky model (`mode`) tag paths referenced by `scnr.skies` (`scnr + 0x030`).
pub fn extract_scenario_skies(map: &HaloMap) -> Vec<String> {
    let mut out = Vec::new();
    let Some(scnr) = map.tags.iter().find(|t| t.class_str() == "scnr") else {
        return out;
    };
    let so = scnr.data_va.wrapping_sub(map.magic_delta) as usize;
    let Some(cnt) = r_u32(&map.data, so + 0x030) else { return out };
    let Some(va) = r_u32(&map.data, so + 0x034) else { return out };
    if cnt == 0 || va < map.magic_delta {
        return out;
    }
    let base = (va - map.magic_delta) as usize;
    for i in 0..(cnt as usize) {
        let eo = base + i * 16;
        let Some(sky_tid) = r_u32(&map.data, eo + 12) else { continue };
        let Some(sky_tag) = map.tags.iter().find(|t| t.id == sky_tid) else { continue };
        let sky_off = sky_tag.data_va.wrapping_sub(map.magic_delta) as usize;
        // sky tag offset 0x00 is `model` tag_ref (tag_id at +0x0C)
        let Some(mod_tid) = r_u32(&map.data, sky_off + 0x0C) else { continue };
        if let Some(mod_tag) = map.tags.iter().find(|t| t.id == mod_tid) {
            out.push(mod_tag.path.clone());
        }
    }
    out
}

/// ChupathingyCE units/vehicles.c, vehicle_definition.vehicle_type.
/// Recorded view pitch alone does not tell us whether a vehicle can fly.
pub fn vehicle_type(map: &HaloMap, path: &str) -> Option<u16> {
    let tag = map.tags.iter().find(|t| t.class == *b"ihev" && t.path.eq_ignore_ascii_case(path))?;
    let off = tag.data_va.checked_sub(map.magic_delta)? as usize;
    r_u16(&map.data, off + 0x2f4)
}
