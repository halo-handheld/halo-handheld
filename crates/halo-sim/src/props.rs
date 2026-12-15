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
    /// `0=none, 1=HealthPack, 2=Overshield, 3=Ammo, 4=FragGrenade, 5=WeaponSwap, 6=PlasmaGrenade`
    pub flash_kind: u8,
    pub flash_weapon_sub: u8,
    pub flash_equip_sub: u8,
    pub flash_ticks: u8,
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
    };
}
