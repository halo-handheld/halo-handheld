//! Zero-allocation `#![no_std]` runtime state for placed map objects (`mach`, `weap`, `eqip`),
//! animated doors with dynamic collision, Health Packs, Overshield, 2-weapon hold-Use swapping,
//! and enemy weapon drops (Phase 10D).

use pack_format::prop_pack::{
    PROP_FLAG_LOCKED_CLOSED, PROP_FLAG_SOLID_DOOR, PROP_FLAG_STARTS_OPEN,
};

pub const MAX_MACHINES: usize = 256;
pub const MAX_PICKUPS: usize = 128;

#[derive(Clone, Copy, Debug)]
pub struct SimMachine {
    pub active: bool,
    pub placement_idx: u16,
    pub model_index: u16,
    pub name_index: i16,
    pub bsp_mask: u16,
    pub subtype: u8,
    pub flags: u16,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub radius: f32,
    /// Current normalized door/device animation position (`0.0 = closed`, `1.0 = open`).
    pub open_pos: f32,
    pub target_pos: f32,
    pub power: f32,
    pub transition_ticks: u16,
    pub open_hold_ticks: u16,
    pub hold_timer: u16,
    pub power_group: i8,
    pub pos_group: i8,
    pub auto_operate: bool,
}

impl SimMachine {
    pub const EMPTY: Self = Self {
        active: false,
        placement_idx: 0,
        model_index: u16::MAX,
        name_index: -1,
        bsp_mask: 0xFFFF,
        subtype: 0,
        flags: 0,
        pos: [0.0; 3],
        rot: [0.0; 3],
        radius: 0.9,
        open_pos: 0.0,
        target_pos: 0.0,
        power: 1.0,
        transition_ticks: 45,
        open_hold_ticks: 60,
        hold_timer: 0,
        power_group: -1,
        pos_group: -1,
        auto_operate: true,
    };

    #[inline]
    pub fn is_blocking(&self) -> bool {
        self.active && (self.flags & PROP_FLAG_SOLID_DOOR) != 0 && self.open_pos < 0.60
    }

    #[inline]
    pub fn is_locked(&self) -> bool {
        (self.flags & PROP_FLAG_LOCKED_CLOSED) != 0 || self.power <= 0.01
    }

    #[inline]
    pub fn starts_open(&self) -> bool {
        (self.flags & PROP_FLAG_STARTS_OPEN) != 0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SimPickup {
    pub active: bool,
    pub is_weapon: bool,
    pub subtype: u8,
    pub model_index: u16,
    pub bsp_mask: u16,
    pub pos: [f32; 3],
    pub spawn_pos: [f32; 3],
    pub yaw: f32,
    pub ammo_loaded: u16,
    pub ammo_reserve: u16,
    pub is_dynamic_drop: bool,
    /// MP timed pickup respawn countdown (ticks at 30 Hz; `0` = not waiting to respawn).
    pub respawn_ticks: u16,
    /// True once snapped cleanly onto the BSP floor directly below `pos` (prevents mid-air floating).
    pub grounded: bool,
}

impl SimPickup {
    pub const EMPTY: Self = Self {
        active: false,
        is_weapon: false,
        subtype: 0,
        model_index: u16::MAX,
        bsp_mask: 0xFFFF,
        pos: [0.0; 3],
        spawn_pos: [0.0; 3],
        yaw: 0.0,
        ammo_loaded: 0,
        ammo_reserve: 0,
        is_dynamic_drop: false,
        respawn_ticks: 0,
        grounded: false,
    };
}

/// HUD interaction prompt & brief pickup notification state.
#[derive(Clone, Copy, Debug)]
pub struct PickupHudState {
    pub prompt_active: bool,
    pub prompt_weapon_sub: u8,
    pub prompt_pickup_idx: u16,
    /// `0=none, 1=HealthPack, 2=Overshield, 3=Ammo, 4=FragGrenade, 5=WeaponSwap, 6=PlasmaGrenade, 7=ActiveCamo`
    pub flash_kind: u8,
    pub flash_weapon_sub: u8,
    pub flash_equip_sub: u8,
    pub flash_ticks: u8,
    /// Exact round / item count added for authentic Halo CE `"Picked up %d rounds for ..."` HUD messages.
    pub flash_amount: u16,
}

impl PickupHudState {
    pub const EMPTY: Self = Self {
        prompt_active: false,
        prompt_weapon_sub: 0,
        prompt_pickup_idx: 0,
        flash_kind: 0,
        flash_weapon_sub: 0,
        flash_equip_sub: 0,
        flash_ticks: 0,
        flash_amount: 0,
    };
}

pub(crate) fn initial_quantity(gameplay: &pack_format::prop_pack::PackGameplayGlobals,
                              is_weapon: bool, subtype: u8) -> (u16, u16) {
    use pack_format::prop_pack::*;
    if is_weapon {
        if subtype == WEAP_SUB_SNIPER {
            (4, 16)
        } else if subtype == WEAP_SUB_NEEDLER {
            (20, 60)
        } else if subtype == WEAP_SUB_ROCKET {
            (2, 4)
        } else if subtype == WEAP_SUB_SHOTGUN {
            (12, 36)
        } else {
            let wi = (subtype as usize).min(3);
            let wg = gameplay.weapons[wi];
            (wg.mag_max, wg.mag_max.saturating_mul(2).min(wg.reserve_max))
        }
    } else {
        match subtype {
            EQIP_SUB_AR_AMMO => (0, 60),
            EQIP_SUB_PISTOL_AMMO => (0, 24),
            EQIP_SUB_SNIPER_AMMO => (0, 8),
            EQIP_SUB_NEEDLER_AMMO => (0, 20),
            EQIP_SUB_ROCKET_AMMO => (0, 2),
            EQIP_SUB_SHOTGUN_AMMO => (0, 12),
            EQIP_SUB_FRAG_GRENADE | EQIP_SUB_PLASMA_GRENADE => (0, 1),
            _ => (0, 0),
        }
    }
}

pub(crate) fn can_swap(player: &crate::Biped, item: &SimPickup) -> bool {
    item.is_weapon && item.subtype <= pack_format::prop_pack::WEAP_SUB_SHOTGUN
        && !player.weapons.iter().any(|w| w.kind as u8 == item.subtype)
}

pub(crate) fn pickup_sound(queue: &mut crate::audio::AudioQueue, kind: u8) {
    use pack_format::SoundId;
    match kind {
        1 => queue.push_2d(SoundId::HealthPackPickup, 0.85),
        2 => queue.push_2d(SoundId::OvershieldPickup, 0.98),
        4 | 6 => queue.push_2d(SoundId::FragThrow, 0.4),
        7 => queue.push_2d(SoundId::ActiveCamoPickup, 0.95),
        _ => {}
    }
}

/// Common automatic transfers for offline play and both duel seats. The
/// caller owns proximity checks, arbitration, HUD routing and respawn time.
pub(crate) fn take_supply(gameplay: &pack_format::prop_pack::PackGameplayGlobals,
                         p: &mut crate::Biped, item: &mut SimPickup) -> Option<(u8, u8, u8, u16)> {
    use crate::WeaponKind;
    use pack_format::prop_pack::*;
    let sub = item.subtype;
    if !item.is_weapon {
        let (kind, ticks) = match sub {
            EQIP_SUB_HEALTH_PACK if p.health < p.max_health - 0.1 => {
                p.health = p.max_health;
                (1, 65)
            }
            EQIP_SUB_OVERSHIELD if p.shield < p.max_shield * 3.0 - 1.0 => {
                p.shield = p.max_shield * 3.0;
                p.overshield_charge_ticks = 45;
                p.shield_delay_ticks = 0;
                (2, 90)
            }
            EQIP_SUB_ACTIVE_CAMO if p.active_camo_ticks < 1320 => {
                p.active_camo_ticks = 1350; // 45s authentic Halo CE Active Camouflage
                (7, 90)
            }
            EQIP_SUB_FRAG_GRENADE if p.grenades < 4 => {
                p.grenades += 1;
                (4, 55)
            }
            EQIP_SUB_PLASMA_GRENADE if p.plasma_grenades < 4 => {
                p.plasma_grenades += 1;
                (6, 55)
            }
            EQIP_SUB_AR_AMMO..=EQIP_SUB_ROCKET_AMMO | EQIP_SUB_SHOTGUN_AMMO => (3, 55),
            _ => return None,
        };
        if kind != 3 {
            item.active = false;
            return Some((kind, sub, ticks, 1));
        }
    }
    let kind = if item.is_weapon {
        if sub > WEAP_SUB_SHOTGUN { return None; }
        crate::weapon_kind_from_sub(sub)
    } else {
        match sub {
            EQIP_SUB_AR_AMMO => WeaponKind::AssaultRifle,
            EQIP_SUB_PISTOL_AMMO => WeaponKind::Pistol,
            EQIP_SUB_SNIPER_AMMO => WeaponKind::SniperRifle,
            EQIP_SUB_NEEDLER_AMMO => WeaponKind::Needler,
            EQIP_SUB_ROCKET_AMMO => WeaponKind::RocketLauncher,
            EQIP_SUB_SHOTGUN_AMMO => WeaponKind::Shotgun,
            _ => return None,
        }
    };
    let (capacity, notice) = match kind {
        WeaponKind::SniperRifle => (24, EQIP_SUB_SNIPER_AMMO),
        WeaponKind::Needler => (80, EQIP_SUB_NEEDLER_AMMO),
        WeaponKind::RocketLauncher => (8, EQIP_SUB_ROCKET_AMMO),
        WeaponKind::Shotgun => (60, EQIP_SUB_SHOTGUN_AMMO),
        _ => (gameplay.weapons[kind as usize].reserve_max,
              if kind == WeaponKind::Pistol { EQIP_SUB_PISTOL_AMMO } else { EQIP_SUB_AR_AMMO }),
    };
    let w = p.weapons.iter_mut().find(|w| w.kind == kind && w.reserve_ammo < capacity)?;
    let gained = if item.is_weapon {
        let available = item.ammo_loaded.saturating_add(item.ammo_reserve);
        let take = (capacity - w.reserve_ammo).min(available);
        if take == 0 { return None; }
        w.reserve_ammo += take;
        let left = available - take;
        item.active = left > 0;
        if item.active {
            item.ammo_loaded = left.min(item.ammo_loaded);
            item.ammo_reserve = left - item.ammo_loaded;
        }
        take
    } else {
        let add = item.ammo_reserve.max(if kind == WeaponKind::RocketLauncher { 2 } else { 24 });
        let before = w.reserve_ammo;
        w.reserve_ammo = w.reserve_ammo.saturating_add(add).min(capacity);
        item.active = false;
        w.reserve_ammo.saturating_sub(before)
    };
    Some((3, notice, 55, gained))
}
